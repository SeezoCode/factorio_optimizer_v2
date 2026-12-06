//! Port of tools/factory-flow/tag.py: tags a factorio_optimizer blueprint for the factory-flow mod and the flow
//! combinators (level L1c): each machine gets its planned intake per second (items, fuel and fluids) and whether it
//! makes a target, and each overflow port's belt the item it lets out. And merges into a blueprint what the in-game
//! check built into its test copy from real parts (--built): overflow exits, fluid voids, their wires.
//!
//! Maps tag.py filled from sets are in name order here (Python leaves a set's order to string hashes).

use crate::params::{back, merged_demand};
use crate::py::{base, dumps_tight, float_value, round_py, truthy, PyNum};
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;
use std::path::Path;

/// Recipe -> the names of its products (from the game data the job used).
pub type Recipes = IndexMap<String, Vec<String>>;

const BELTS: [&str; 3] = ["transport-belt", "underground-belt", "splitter"];

/// A blueprint string as JSON.
pub fn decode(text: &str) -> Result<Value> {
    let json = fo_core::emit::decode_to_json(text)?;
    serde_json::from_str(&json).context("the blueprint's JSON")
}

/// JSON as a blueprint string: tag.py's encode (compact JSON as Python writes it, zlib at level 9, base64).
pub fn encode(obj: &Value) -> String {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(9));
    z.write_all(dumps_tight(obj).as_bytes()).expect("compress to memory");
    format!("0{}", STANDARD.encode(z.finish().expect("compress to memory")))
}

fn arr(v: Option<&Value>) -> &[Value] {
    v.and_then(|v| v.as_array()).map_or(&[], |a| a.as_slice())
}

fn entries(v: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    v.and_then(|v| v.as_object()).into_iter().flat_map(|o| o.iter())
}

fn sget<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn num(v: &Value) -> f64 {
    PyNum::of(v).f()
}

/// Recipe -> item or fluid -> planned intake per second of one machine (the mean over the plan's machines).
pub fn planned_intake(plan: &Value) -> IndexMap<String, IndexMap<String, f64>> {
    let mut tot: IndexMap<String, IndexMap<String, f64>> = IndexMap::new();
    let mut n: IndexMap<String, usize> = IndexMap::new();
    for m in arr(plan.get("machines")) {
        let r = base(sget(m, "recipe")).to_string();
        *n.entry(r.clone()).or_insert(0) += 1;
        let t = tot.entry(r).or_default();
        for (k, v) in merged_demand(m) {
            *t.entry(base(&k).to_string()).or_insert(0.0) += num(&v);
        }
    }
    n.iter().map(|(r, c)| (r.clone(), tot[r].iter().map(|(k, v)| (k.clone(), v / *c as f64)).collect())).collect()
}

/// Recipe -> (the products its machines were planned for, planned crafts per second of one machine): the main
/// product, or every product the plan uses when the main one leaves as a by-product (plan.json's '#byproduct').
/// (The mean over its machines, as planned_intake's take: the largest, as it was, told the slower machines of a
/// rebalanced plan the fastest one's rate; chem's two fish breeders (0.0042 and 0.0293 crafts/s) were both told
/// 0.0293, 175% of their real total, stood behind all along and had their fish food filled at 159% of plan, which ran
/// the fish renderer at its cap for skin and bones and drained the fish loop at L1c.)
pub fn purposes(plan: &Value) -> (IndexMap<String, BTreeSet<String>>, IndexMap<String, f64>) {
    let mut purpose: IndexMap<String, BTreeSet<String>> = IndexMap::new();
    let mut tot: IndexMap<String, f64> = IndexMap::new();
    let mut n: IndexMap<String, usize> = IndexMap::new();
    for m in arr(plan.get("machines")) {
        let r = base(sget(m, "recipe")).to_string();
        let used: BTreeSet<String> = entries(m.get("products"))
            .map(|(k, _)| k)
            .filter(|k| !k.ends_with("#byproduct"))
            .map(|k| base(k).to_string())
            .collect();
        let main = base(sget(m, "product")).to_string();
        let p = purpose.entry(r.clone()).or_default();
        if used.contains(&main) {
            p.insert(main);
        } else {
            p.extend(used);
        }
        *tot.entry(r.clone()).or_insert(0.0) += m.get("crafts").map_or(0.0, num);
        *n.entry(r).or_insert(0) += 1;
    }
    let crafts = n.iter().map(|(r, c)| (r.clone(), tot[r] / *c as f64)).collect();
    (purpose, crafts)
}

/// Items a production loop passes round one for one (plan.json seedCarriers, and every item of their rings): what a
/// new loop needs put in by hand once (barrels, cages, bricks).
pub fn carriers(plan: &Value) -> BTreeSet<String> {
    let ms = arr(plan.get("machines"));
    let cs: Vec<String> =
        arr(plan.get("seedCarriers")).iter().map(|c| c.as_str().unwrap_or_default().to_string()).collect();
    crate::params::ring_items(ms, &cs).iter().map(|n| base(n).to_string()).collect()
}

/// Item -> the recipes using it, in or outside its loop.
pub type LoopSides = BTreeMap<String, BTreeSet<String>>;

/// (inside, outside): item -> the recipes using it that are in the item's own production loop, and those that are
/// not, for every item with users of both kinds. A user is in the loop when what it makes comes back to a maker of the
/// item within three recipes (0: it makes the item itself, a catalyst's farm). Py logistic science is one loop of 53
/// recipes by way of ash, biomass and barrels, so "in a loop at all" says nothing: the users within three steps are
/// the item's own loop, the rest take what that leaves (the mod's loop-first rule).
pub fn loops(plan: &Value, ports: &Value, deep: Option<i64>, targets: &BTreeSet<String>) -> (LoopSides, LoopSides) {
    let machines = arr(plan.get("machines"));
    let mut recs: IndexMap<String, (BTreeSet<String>, BTreeSet<String>)> = IndexMap::new();
    for m in machines {
        let r = recs.entry(base(sget(m, "recipe")).to_string()).or_default();
        r.0.extend(entries(m.get("demand")).map(|(k, _)| base(k).to_string()));
        r.1.extend(entries(m.get("products")).map(|(k, _)| base(k).to_string()));
    }
    let mut makers: IndexMap<String, IndexSet<String>> = IndexMap::new();
    for (n, r) in &recs {
        for o in &r.1 {
            makers.entry(o.clone()).or_default().insert(n.clone());
        }
    }
    let mut adj: HashMap<String, BTreeSet<String>> = recs.keys().map(|n| (n.clone(), BTreeSet::new())).collect();
    for (n, r) in &recs {
        for i in &r.0 {
            for mk in makers.get(i).into_iter().flatten() {
                adj.get_mut(mk).expect("a recipe").insert(n.clone());
            }
        }
    }
    let mut use_: HashMap<String, IndexMap<String, f64>> = HashMap::new();
    for m in machines {
        for (k, v) in entries(m.get("demand")) {
            *use_.entry(base(k).to_string()).or_default().entry(base(sget(m, "recipe")).to_string()).or_insert(0.0) +=
                num(v);
        }
    }
    let mut inside: LoopSides = BTreeMap::new();
    let mut outside: LoopSides = BTreeMap::new();
    for (item, mks) in &makers {
        let ds: Vec<(&String, Option<i64>)> =
            recs.iter().filter(|(_, r)| r.0.contains(item)).map(|(n, _)| (n, back(&adj, mks, n))).collect();
        // (deep D, as the check's --loop-deep: an item none of whose users is within three steps, but one is within
        // D, has as its loop the users at the nearest distance, where those take at least half of the plan's use of it
        // and no maker of a target is among the others. Logistic science's mukmoux loop (bones, bonemeal, sap trees,
        // saps, mukmoux food, calves, mukmoux, the renderer) is four to six steps round.)
        let mut lim = 3;
        if let Some(deep) = deep.filter(|d| *d != 0) {
            if !ds.iter().any(|(_, d)| d.is_some_and(|d| d <= 3)) {
                if let Some(dd) = ds.iter().filter_map(|(_, d)| d.filter(|d| *d <= deep)).min() {
                    let ins_: Vec<&String> =
                        ds.iter().filter(|(_, d)| d.is_some_and(|d| d <= dd)).map(|(n, _)| *n).collect();
                    let u = use_.get(item);
                    let tot = crate::py::fsum(u.into_iter().flat_map(|u| u.values().copied()));
                    let tot = if tot == 0.0 { 1.0 } else { tot };
                    let part = crate::py::fsum(ins_.iter().map(|n| u.and_then(|u| u.get(*n)).copied().unwrap_or(0.0)));
                    let target_out = ds
                        .iter()
                        .filter(|(n, _)| !ins_.contains(n))
                        .any(|(n, _)| recs[*n].1.iter().any(|o| targets.contains(o)));
                    if part / tot >= 0.5 && !target_out {
                        lim = dd;
                    }
                }
            }
        }
        for (n, d) in &ds {
            let side = if d.is_some_and(|d| d <= lim) { &mut inside } else { &mut outside };
            side.entry(item.clone()).or_default().insert((*n).clone());
        }
    }
    // (Fluid loops too, found over the graph with fluid inputs counted as well; items keep the classification above.
    // The mod uses them under its loop-fluids setting. Not a fluid that an input pipe brings: it does not run out. The
    // margin layout's syngas goes round by way of refined syngas and oleochemicals, and the plastic maker and four
    // other users outside took it from the shared pipes until the loop stood.)
    let mut fin: IndexMap<String, BTreeSet<String>> = IndexMap::new();
    for m in machines {
        fin.entry(base(sget(m, "recipe")).to_string())
            .or_default()
            .extend(entries(m.get("fluidDemand")).map(|(k, _)| base(k).to_string()));
    }
    for (n, fs) in &fin {
        for fl in fs {
            for mk in makers.get(fl).into_iter().flatten() {
                adj.entry(mk.clone()).or_default().insert(n.clone());
            }
        }
    }
    let raw_f: HashSet<&str> = arr(ports.get("inputs"))
        .iter()
        .filter(|i| i.get("fluid").is_some_and(truthy))
        .map(|i| base(sget(i, "item")))
        .collect();
    let all_f: BTreeSet<&String> = fin.values().flatten().collect();
    for fl in all_f {
        let Some(mks) = makers.get(fl).filter(|m| !m.is_empty()) else { continue };
        if raw_f.contains(fl.as_str()) {
            continue;
        }
        let (mut ins_, mut outs_) = (BTreeSet::new(), BTreeSet::new());
        for (n, fs) in &fin {
            if fs.contains(fl) {
                let side = if back(&adj, mks, n).is_some_and(|d| d <= 3) { &mut ins_ } else { &mut outs_ };
                side.insert(n.clone());
            }
        }
        if !ins_.is_empty() && !outs_.is_empty() {
            inside.insert(fl.clone(), ins_);
            outside.insert(fl.clone(), outs_);
        }
    }
    let both: BTreeSet<String> = inside.keys().filter(|i| outside.contains_key(*i)).cloned().collect();
    inside.retain(|k, _| both.contains(k));
    outside.retain(|k, _| both.contains(k));
    (inside, outside)
}

/// Item outputs that only take what is left over: 0/s by-products, and items the factory itself also uses.
pub fn overflow_ports<'a>(plan: &Value, ports: &'a Value, targets: &BTreeSet<String>) -> Vec<&'a Value> {
    let used: HashSet<&str> = arr(plan.get("terminals"))
        .iter()
        .filter(|t| sget(t, "role") == "CONSUMER")
        .map(|t| base(sget(t, "item")))
        .collect();
    arr(ports.get("outputs"))
        .iter()
        .filter(|o| {
            let b = base(sget(o, "item"));
            !o.get("fluid").is_some_and(truthy)
                && !targets.contains(b)
                && (o.get("rate").map_or(0.0, num) <= 1e-12 || used.contains(b))
        })
        .collect()
}

/// A JSON number as a tile coordinate, when it is a whole number (ports.json's x and y).
fn whole(v: Option<&Value>) -> Option<i64> {
    let x = v.map(num)?;
    (x.fract() == 0.0).then_some(x as i64)
}

/// The "tags" object of entity [e], made if missing (Python's setdefault).
fn tags_of(e: &mut Value) -> &mut Map<String, Value> {
    let o = e.as_object_mut().expect("an entity");
    if !o.contains_key("tags") {
        o.insert("tags".into(), Value::Object(Map::new()));
    }
    o.get_mut("tags").and_then(|t| t.as_object_mut()).expect("tags")
}

/// Adds the tags in place; returns (machines tagged, overflow belts tagged).
pub fn tag(
    bp_obj: &mut Value,
    plan: &Value,
    ports: &Value,
    targets: &BTreeSet<String>,
    recipes: &Recipes,
    deep: Option<i64>,
) -> (usize, usize) {
    let intake = planned_intake(plan);
    let (purpose, crafts) = purposes(plan);
    let lp = carriers(plan);
    let makes: HashMap<&str, HashSet<&str>> =
        recipes.iter().map(|(r, ps)| (r.as_str(), ps.iter().map(String::as_str).collect())).collect();
    let (inside, outside) = loops(plan, ports, deep, targets);
    // (The recipes the plan has for each kind of machine: a furnace whose blueprint names none is one of them.)
    let mut of_machine: HashMap<String, BTreeSet<String>> = HashMap::new();
    for m in arr(plan.get("machines")) {
        of_machine.entry(sget(m, "machine").to_string()).or_default().insert(base(sget(m, "recipe")).to_string());
    }
    let flow_of = |r: &str| -> Value {
        let mut flow = Map::new();
        flow.insert(
            "take".into(),
            Value::Object(intake[r].iter().map(|(k, v)| (k.clone(), float_value(round_py(*v, 9)))).collect()),
        );
        // (What it was planned for, and how fast: the side-product cap.)
        if let Some(p) = purpose.get(r).filter(|p| !p.is_empty()) {
            flow.insert("purpose".into(), json!(p));
            flow.insert("crafts".into(), float_value(round_py(crafts[r], 9)));
        }
        if makes.get(r).is_some_and(|ps| ps.iter().any(|p| targets.contains(*p))) {
            flow.insert("target".into(), json!(true));
        }
        // (The loop carriers it takes: the mod says when a loop starves for them.)
        let held: BTreeSet<&String> = intake[r].keys().filter(|k| lp.contains(*k)).collect();
        if !held.is_empty() {
            flow.insert("carriers".into(), json!(held));
        }
        // (Loop first: the items it takes as one of their loop's own users, and those it takes from outside.)
        let lin: Vec<&String> = inside.iter().filter(|(_, rs)| rs.contains(r)).map(|(i, _)| i).collect();
        let lout: Vec<&String> = outside.iter().filter(|(_, rs)| rs.contains(r)).map(|(i, _)| i).collect();
        if !lin.is_empty() {
            flow.insert("loop_in".into(), json!(lin));
        }
        if !lout.is_empty() {
            flow.insert("loop_out".into(), json!(lout));
        }
        Value::Object(flow)
    };
    let ents = bp_obj["blueprint"]["entities"].as_array_mut().expect("the blueprint's entities");
    let mut by_tile: HashMap<(i64, i64), usize> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        let p = &e["position"];
        by_tile.insert(((num(&p["x"])).floor() as i64, (num(&p["y"])).floor() as i64), i);
    }
    let mut machines = 0;
    for e in ents.iter_mut() {
        let r = e
            .get("recipe")
            .filter(|r| truthy(r))
            .or_else(|| e.get("tags").and_then(|t| t.get("recipe")).filter(|r| truthy(r)))
            .and_then(|r| r.as_str())
            .map(str::to_string);
        let name = sget(e, "name").to_string();
        if r.is_none() {
            if let Some(cands) = of_machine.get(&name).filter(|c| !c.is_empty()) {
                // A furnace with no recipe in the blueprint (an older layout's barrel fillers): the mod picks among the
                // plan's recipes for that machine once it sees what the furnace holds or crafts.
                let c: Map<String, Value> =
                    cands.iter().filter(|c| intake.contains_key(*c)).map(|c| (c.clone(), flow_of(c))).collect();
                tags_of(e).insert("flow".into(), json!({ "candidates": Value::Object(c) }));
                machines += 1;
                continue;
            }
        }
        let Some(r) = r.filter(|r| intake.contains_key(r)) else { continue };
        tags_of(e).insert("flow".into(), flow_of(&r));
        machines += 1;
    }
    let mut ends = 0;
    for o in overflow_ports(plan, ports, targets) {
        let (Some(x), Some(y)) = (whole(o.get("x")), whole(o.get("y"))) else { continue };
        if let Some(&i) = by_tile.get(&(x, y)) {
            if BELTS.iter().any(|b| sget(&ents[i], "name").ends_with(b)) {
                tags_of(&mut ents[i]).insert("flow".into(), json!({ "overflow": base(sget(o, "item")) }));
                ends += 1;
            }
        }
    }
    // By-product chests beside blocks (blocks.local_sinks, a 0/s output inside the factory): the inserter beside the
    // port tile that drops into the chest two tiles out carries the item, so the mod gates it.
    for o in arr(ports.get("outputs")) {
        if !o.get("local").is_some_and(truthy)
            || o.get("fluid").is_some_and(truthy)
            || o.get("rate").map_or(0.0, num) > 1e-12
        {
            continue;
        }
        let (Some(x), Some(y)) = (whole(o.get("x")), whole(o.get("y"))) else { continue };
        for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            let ins = by_tile.get(&(x + dx, y + dy)).copied();
            let chest = by_tile.get(&(x + 2 * dx, y + 2 * dy)).copied();
            if let (Some(i), Some(c)) = (ins, chest) {
                if sget(&ents[i], "name").contains("inserter") && sget(&ents[c], "name").contains("chest") {
                    tags_of(&mut ents[i]).insert("flow".into(), json!({ "sink": base(sget(o, "item")) }));
                    break;
                }
            }
        }
    }
    // Robot links (blocks.bot_links): their provider and requester chests carry the item, so the mod treats the belts
    // into and out of them as one (pull reaches the makers behind a provider).
    for role in ["providers", "requesters"] {
        for b in arr(ports.get("bots").and_then(|b| b.get(role))) {
            let (Some(x), Some(y)) = (whole(b.get("x")), whole(b.get("y"))) else { continue };
            if let Some(&i) = by_tile.get(&(x, y)) {
                tags_of(&mut ents[i]).insert("flow".into(), json!({ "bot": base(sget(b, "item")) }));
            }
        }
    }
    (machines, ends)
}

/// What the in-game check builds from real parts and a player needs too: an overflow exit at each machine that could
/// stop on a product nobody takes (an inserter set by circuit, its chest, a decider per product), and at each fluid
/// output Py's overflow valve with an exhaust pipe or sinkhole behind it (and the pipes between).
pub const EXTRAS: [&str; 6] =
    ["fast-inserter", "steel-chest", "decider-combinator", "py-overflow-valve", "py-gas-vent", "py-sinkhole"];

/// An entity's place for matching: name and position rounded to hundredths (shifted by dx, dy).
fn key(e: &Value, dx: f64, dy: f64) -> (String, u64, u64) {
    let p = &e["position"];
    let r = |v: &Value, d: f64| (round_py(num(v) - d, 2) + 0.0).to_bits();
    (sget(e, "name").to_string(), r(&p["x"], dx), r(&p["y"], dy))
}

/// Adds to the blueprint what the in-game check built into its test copy (verify.py --relief-exits --real-voids
/// --export-built): the entities of the kinds in EXTRAS and pipes that the blueprint does not have, with their circuit
/// wires, and the circuit settings of the machines they are wired to. Returns a count by name.
pub fn merge_built(bp_obj: &mut Value, built_obj: &Value, pipes: &BTreeSet<String>) -> Result<IndexMap<String, i64>> {
    let built = &built_obj["blueprint"];
    let bents = arr(built.get("entities"));
    let bp = &bp_obj["blueprint"];
    let ents = arr(bp.get("entities"));
    let orig: HashMap<(String, u64, u64), usize> =
        ents.iter().enumerate().map(|(i, e)| (key(e, 0.0, 0.0), i)).collect();
    // The game centres a blueprint where it likes: the shift under which most entities fall onto the blueprint's own.
    let Some(anchor) = ents.iter().find(|e| e.get("recipe").is_some_and(truthy)) else {
        bail!("the blueprint has no machine with a recipe to match the built copy by");
    };
    // (Every 29th of the entities both should have. tag.py sampled every 29th of all the built copy's entities, the
    // test copy's port loaders and infinity chests and the parts the check added among them, which the blueprint
    // does not have: in a small factory two of five samples could be such, and a built copy that matched was refused.)
    let shared = |e: &&Value| {
        let n = sget(e, "name");
        !n.contains("loader") && !n.contains("infinity") && !EXTRAS.contains(&n) && !pipes.contains(n)
    };
    let sample: Vec<&Value> = bents.iter().filter(shared).step_by(29).collect();
    let mut best: Option<(usize, PyNum, PyNum)> = None;
    let pos = |e: &Value, k: &str| PyNum::of(&e["position"][k]);
    for e in bents {
        if sget(e, "name") == sget(anchor, "name") && e.get("recipe") == anchor.get("recipe") {
            let dx = pos(e, "x") - pos(anchor, "x");
            let dy = pos(e, "y") - pos(anchor, "y");
            let n = sample.iter().filter(|x| orig.contains_key(&key(x, dx.f(), dy.f()))).count();
            if best.is_none_or(|(b, _, _)| n > b) {
                best = Some((n, dx, dy));
            }
        }
    }
    let Some((_, dx, dy)) = best.filter(|(n, _, _)| *n as f64 >= 0.8 * sample.len() as f64) else {
        bail!("the built copy does not match this blueprint");
    };
    let num_of = |e: &Value| e.get("entity_number").and_then(|n| n.as_i64()).unwrap_or(0);
    let last = ents.iter().map(num_of).max().unwrap_or(0);
    let mut nxt = last + 1;
    let mut numbers: HashMap<i64, i64> = HashMap::new();
    let mut extras: Vec<Value> = vec![];
    let mut counts: IndexMap<String, i64> = IndexMap::new();
    let mut matched: HashMap<i64, &Value> = HashMap::new();
    for e in bents {
        let k = key(e, dx.f(), dy.f());
        if let Some(&i) = orig.get(&k) {
            numbers.insert(num_of(e), num_of(&ents[i]));
            matched.insert(num_of(&ents[i]), e);
        } else if EXTRAS.contains(&sget(e, "name")) || pipes.contains(sget(e, "name")) {
            let mut c = e.clone();
            c["position"] = json!({"x": (pos(e, "x") - dx).to_value(), "y": (pos(e, "y") - dy).to_value()});
            c["entity_number"] = json!(nxt);
            numbers.insert(num_of(e), nxt);
            nxt += 1;
            extras.push(c);
            *counts.entry(sget(e, "name").to_string()).or_insert(0) += 1;
        }
    }
    // Every circuit wire the check built (also between entities the blueprint has: an exit or self-exit inserter wired
    // to its machine, the pull network's wire hopping over the poles), each once.
    let wire = |w: &Value| -> Option<(i64, Value, i64, Value)> {
        let a = w.as_array()?;
        Some((a.first()?.as_i64()?, a.get(1)?.clone(), a.get(2)?.as_i64()?, a.get(3)?.clone()))
    };
    let ws = |w: &(i64, Value, i64, Value)| (w.0, w.1.to_string(), w.2, w.3.to_string());
    let mut have: HashSet<(i64, String, i64, String)> = HashSet::new();
    for w in arr(bp.get("wires")).iter().filter_map(wire) {
        have.insert(ws(&w));
        have.insert(ws(&(w.2, w.3.clone(), w.0, w.1.clone())));
    }
    let mut wires: Vec<Value> = vec![];
    let mut wired: HashSet<i64> = HashSet::new();
    for (a, ca, b, cb) in arr(built.get("wires")).iter().filter_map(wire) {
        if let (Some(&na), Some(&nb)) = (numbers.get(&a), numbers.get(&b)) {
            let w = (na, ca.clone(), nb, cb.clone());
            if !have.contains(&ws(&w)) {
                wires.push(json!([na, ca, nb, cb]));
                have.insert(ws(&w));
                have.insert(ws(&(nb, cb, na, ca)));
                wired.insert(na);
                wired.insert(nb);
            }
        }
    }
    // (The circuit settings of wired entities the blueprint has: a machine's "read contents", a pull or self-exit
    // inserter's enable condition, a machine's enable condition, a gate belt's condition and a sensor's read mode.)
    let behaviours: Vec<(usize, Value)> = ents
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let n = num_of(e);
            let m = matched.get(&n)?;
            let cb = m.get("control_behavior").filter(|c| truthy(c))?;
            (wired.contains(&n) && e.get("control_behavior").is_none()).then(|| (i, cb.clone()))
        })
        .collect();
    let bp = bp_obj["blueprint"].as_object_mut().expect("a blueprint");
    let ents = bp.get_mut("entities").and_then(|e| e.as_array_mut()).expect("entities");
    for (i, cb) in behaviours {
        ents[i].as_object_mut().expect("an entity").insert("control_behavior".into(), cb);
    }
    ents.extend(extras);
    let mut all = arr(bp.get("wires")).to_vec();
    counts.insert("wires".into(), wires.len() as i64);
    all.extend(wires);
    bp.insert("wires".into(), Value::Array(all));
    Ok(counts)
}

/// What tag.py's main writes: the run's blueprint tagged (unless [merge_only]) and with the built copy's parts merged
/// in when [built] is given. Returns the blueprint string and the lines it prints.
pub struct Tagged {
    pub blueprint: String,
    pub machines: usize,
    pub ends: usize,
    pub added: IndexMap<String, i64>,
    pub lines: Vec<String>,
}

/// tag.py main as a library function: [blueprint] tagged with [plan] (the built plan), [ports], the job's [targets]
/// and the game data's [recipes]; [built] (a blueprint string the check exported) merged in.
#[allow(clippy::too_many_arguments)]
pub fn tag_blueprint(
    blueprint: &str,
    plan: &Value,
    ports: &Value,
    targets: &BTreeSet<String>,
    recipes: &Recipes,
    deep: Option<i64>,
    built: Option<&str>,
    merge_only: bool,
    path: &Path,
) -> Result<Tagged> {
    let mut bp = decode(blueprint)?;
    let (machines, ends) = if merge_only { (0, 0) } else { tag(&mut bp, plan, ports, targets, recipes, deep) };
    let mut added = IndexMap::new();
    if let Some(built) = built {
        // (Pipes: the kinds the blueprint itself uses; the check extends a port with the neighbouring pipe's own kind.)
        let mut pipes: BTreeSet<String> = arr(bp["blueprint"].get("entities"))
            .iter()
            .map(|e| sget(e, "name"))
            .filter(|n| n.contains("pipe") && !n.contains("infinity"))
            .map(str::to_string)
            .collect();
        pipes.insert("pipe".into());
        added = merge_built(&mut bp, &decode(built)?, &pipes)?;
    }
    let mut lines = vec![format!("{machines} machines and {ends} overflow belts tagged -> {}", path.display())];
    if !added.is_empty() {
        let mut sorted: Vec<(&String, &i64)> = added.iter().collect();
        sorted.sort();
        lines.push(format!(
            "added from the built copy: {}",
            sorted.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(Tagged { blueprint: encode(&bp), machines, ends, added, lines })
}

/// tag.py main's options (besides the run folder).
#[derive(Clone, Debug, Default)]
pub struct TagArgs {
    /// The job (for its targets and its data file).
    pub job: Value,
    /// The blueprint string file in the run folder (tag.py: best_output_string.txt; in emit/ of a Rust run folder).
    pub blueprint: Option<String>,
    /// The game data the job used, to find what makes the targets (tag.py: the job's own data file).
    pub recipes: Option<String>,
    /// The test copy as the in-game check built it (verify.py --relief-exits --real-voids --export-built FILE), as text.
    pub built: Option<String>,
    /// An item with no user within three recipe steps of a maker, but one within D, is a loop item too.
    pub loop_deep: Option<i64>,
    /// No flow-mod tags: only the parts from the built copy.
    pub merge_only: bool,
    /// Where the tagged string goes (tag.py: <out>/flow_blueprint.txt).
    pub output: Option<std::path::PathBuf>,
}

/// The recipes to tag with: [file], else the job's data file, else the built-in game data (recipes.json), opened as
/// given (relative to [cwd]), else built into the optimizer; none when it is not found. (tag.py looked for
/// `data/recipes.json`, which was not there then, so a base game job's makers of targets were never tagged as such.)
pub fn recipes_for(job: &Value, file: Option<&str>, cwd: &Path) -> Result<Recipes> {
    let data = file
        .map(str::to_string)
        .or_else(|| job.get("data").filter(|d| truthy(d)).and_then(|d| d.as_str()).map(str::to_string))
        .unwrap_or_else(|| "recipes.json".into());
    let p = cwd.join(&data);
    let text = if p.exists() {
        std::fs::read_to_string(&p).with_context(|| p.display().to_string())?
    } else {
        match fo_core::data::loader::built_in(&data) {
            Some(t) => t.to_string(),
            None => return Ok(Recipes::new()),
        }
    };
    crate::params::recipe_products(&text)
}

/// tag.py main on run folder [out] (either layout: the built plan, ports.json and the blueprint file are read from
/// it), with the recipes [recipes]. Returns what it writes, and where (nothing is written here).
pub fn tag_run(out: &Path, a: &TagArgs, recipes: &Recipes) -> Result<(Tagged, std::path::PathBuf)> {
    let (dir, plan_file) = if crate::inputs::is_rust_run(out) {
        let split = out.join("split/plan_rebalanced.json");
        (out.join("emit"), if split.exists() { split } else { out.join("plan/plan.json") })
    } else {
        // (The blocks' rebalanced plan when there is one: the rates the factory was built for, per machine.)
        let reb = out.join("plan_rebalanced.json");
        (out.to_path_buf(), if reb.exists() { reb } else { out.join("plan.json") })
    };
    let read = |p: &Path| -> Result<String> { std::fs::read_to_string(p).with_context(|| p.display().to_string()) };
    let plan: Value = serde_json::from_str(&read(&plan_file)?)?;
    let ports: Value = serde_json::from_str(&read(&dir.join("ports.json"))?)?;
    let bp = read(&dir.join(a.blueprint.as_deref().unwrap_or("best_output_string.txt")))?;
    let targets: BTreeSet<String> = a
        .job
        .get("targets")
        .and_then(|t| t.as_array())
        .map(|ts| ts.iter().filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect())
        .unwrap_or_default();
    let path = a.output.clone().unwrap_or_else(|| dir.join("flow_blueprint.txt"));
    let t = tag_blueprint(&bp, &plan, &ports, &targets, recipes, a.loop_deep, a.built.as_deref(), a.merge_only, &path)?;
    Ok((t, path))
}
