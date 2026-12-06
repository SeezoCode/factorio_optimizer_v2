//! Port of the check's flow_sim_export (mods/factorio-optimizer-verify/control.lua): the model document from the built
//! surface and the check's records, as the game writes it right after the build.

use super::check::{Builder, CRAFTERS};
use super::protos::list;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

fn contents(c: &BTreeMap<String, f64>, need: &mut BTreeSet<String>) -> Value {
    let mut m = Map::new();
    for (k, v) in c {
        if *v > 0.0 {
            m.insert(k.clone(), json!(v));
            need.insert(k.clone());
        }
    }
    Value::Object(m)
}

/// A Lua list as the game writes it: {} when empty.
fn lua_list(v: Vec<Value>) -> Value {
    if v.is_empty() {
        Value::Object(Map::new())
    } else {
        Value::Array(v)
    }
}

fn num(v: f64) -> Value {
    json!(v)
}

/// The machine's speed and productivity: its own, its modules' and the beacons' reaching it.
pub(super) fn effects(b: &Builder, i: usize) -> (f64, f64, f64) {
    let e = &b.s.ents[i];
    let p = &b.protos.entities[&e.name];
    let mut speed = p.base_effect.get("speed").copied().unwrap_or(0.0);
    let mut prod = p.base_effect.get("productivity").copied().unwrap_or(0.0);
    let mut cons = p.base_effect.get("consumption").copied().unwrap_or(0.0);
    let mut add = |m: &BTreeMap<String, f64>, k: f64| {
        for (name, n) in m {
            if let Some(it) = b.protos.items.get(name) {
                speed += it.module.get("speed").copied().unwrap_or(0.0) * n * k;
                prod += it.module.get("productivity").copied().unwrap_or(0.0) * n * k;
                cons += it.module.get("consumption").copied().unwrap_or(0.0) * n * k;
            }
        }
    };
    add(&e.modules, 1.0);
    // Beacons whose supply area reaches the machine's box.
    let beacons: Vec<usize> = (0..b.s.ents.len())
        .filter(|&k| {
            let x = &b.s.ents[k];
            if !x.valid || x.kind != "beacon" {
                return false;
            }
            let d = b.protos.entities[&x.name].supply_area;
            let area = [x.bbox[0].floor() - d, x.bbox[1].floor() - d, x.bbox[2].ceil() + d, x.bbox[3].ceil() + d];
            super::geom::overlaps(&area, &e.bbox)
        })
        .collect();
    let n = beacons.len();
    for k in beacons {
        let x = &b.s.ents[k];
        let bp = b.protos.entities[&x.name].beacon.clone().unwrap_or_default();
        let prof = bp.profile.get(n.saturating_sub(1)).or(bp.profile.last()).copied().unwrap_or(1.0);
        add(&x.modules.clone(), bp.effectivity * prof);
    }
    (speed.max(-0.8), prod, cons.max(-0.8))
}

/// A connector by one name: a combinator's inputs are the game's circuit connectors 1 and 2.
fn canonical(c: &'static str) -> &'static str {
    match c {
        "combinator_input_red" => "circuit_red",
        "combinator_input_green" => "circuit_green",
        _ => c,
    }
}

/// The circuit networks: each entity's wired connectors with their network's number (connectors joined by wires
/// are one network, numbered from 1 in the order the entities were built).
fn circuit_networks(b: &Builder) -> BTreeMap<usize, BTreeMap<&'static str, u64>> {
    let mut nodes: BTreeMap<(usize, &'static str), usize> = BTreeMap::new();
    let mut parent: Vec<usize> = vec![];
    let node = |nodes: &mut BTreeMap<(usize, &'static str), usize>,
                parent: &mut Vec<usize>,
                k: (usize, &'static str)|
     -> usize {
        *nodes.entry(k).or_insert_with(|| {
            parent.push(parent.len());
            parent.len() - 1
        })
    };
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    for (i, e) in b.s.ents.iter().enumerate() {
        if !e.valid {
            continue;
        }
        for (c, (j, d)) in &e.wires {
            let a = node(&mut nodes, &mut parent, (i, canonical(c)));
            let o = node(&mut nodes, &mut parent, (*j, canonical(d)));
            let (ra, ro) = (find(&mut parent, a), find(&mut parent, o));
            if ra != ro {
                parent[ra.max(ro)] = ra.min(ro);
            }
        }
    }
    let mut ids: BTreeMap<usize, u64> = BTreeMap::new();
    let mut out: BTreeMap<usize, BTreeMap<&'static str, u64>> = BTreeMap::new();
    for (&(i, c), &n) in nodes.iter() {
        let r = find(&mut parent, n);
        let next = ids.len() as u64 + 1;
        let id = *ids.entry(r).or_insert(next);
        // (The game's connector ids 1 and 2 are both an entity's circuit connector and a combinator's input: the
        // export asks by both names and gets the network for each.)
        let names: &[&'static str] = match c {
            "circuit_red" | "combinator_input_red" => &["circuit_red", "combinator_input_red"],
            "circuit_green" | "combinator_input_green" => &["circuit_green", "combinator_input_green"],
            _ => std::slice::from_ref(&c),
        };
        for &name in names {
            out.entry(i).or_default().insert(name, id);
        }
    }
    out
}

/// The model document.
pub fn export(b: &mut Builder) -> Value {
    let mut need_recipe: BTreeSet<String> = BTreeSet::new();
    let mut need_item: BTreeSet<String> = BTreeSet::new();
    let mut need_fluid: BTreeSet<String> = BTreeSet::new();
    let id = |i: usize| b.s.ents[i].id;
    let mrec: BTreeMap<usize, usize> = b.machines.iter().enumerate().map(|(k, m)| (m.e, k)).collect();
    let bonus = b.protos.bonus(b.params.get("inserter_capacity").and_then(|x| x.as_u64()).unwrap_or(0) as usize);

    let mut out = Map::new();
    out.insert("version".into(), json!(1));
    out.insert("tick".into(), json!(b.opts.tick));
    out.insert("t0".into(), json!(b.opts.tick));
    let pf = |k: &str| b.params.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0);
    // (Ticks, whole numbers as the game writes them: the simulator reads them as integers.)
    out.insert("warmup".into(), json!((pf("warmup_s") * 60.0).round() as u64));
    out.insert("measure".into(), json!((pf("measure_s") * 60.0).round() as u64));
    out.insert("phase".into(), json!("warmup"));

    let mut sources = vec![];
    for s in &b.sources {
        let keep: Vec<Value> = s
            .keep
            .iter()
            .map(|(n, c)| {
                need_item.insert(n.clone());
                json!({"name": n, "count": c})
            })
            .collect();
        sources.push(json!({"chest": id(s.chest), "loader": id(s.loader), "keep": lua_list(keep)}));
    }
    let mut sinks = vec![];
    for s in &b.sinks {
        let mut m = Map::new();
        m.insert("chest".into(), json!(id(s.chest)));
        m.insert("gate".into(), json!(id(s.gate)));
        if let Some(x) = s.belt {
            m.insert("belt".into(), json!(id(x)));
        }
        if let Some(x) = s.loader {
            m.insert("loader".into(), json!(id(x)));
        }
        for (k, v) in [("overflow", s.overflow), ("mixed", s.mixed), ("local", s.local), ("target", s.target)] {
            if v {
                m.insert(k.into(), json!(true));
            }
        }
        m.insert("pos".into(), json!({"x": s.pos.0, "y": s.pos.1}));
        sinks.push(Value::Object(m));
    }
    out.insert("sources".into(), lua_list(sources));
    out.insert("sinks".into(), lua_list(sinks));
    let primes: Vec<Value> = b.primes.iter().map(|p| json!({"machine": id(p.e), "pf0": 0, "topups": 0})).collect();
    out.insert("primes".into(), lua_list(primes));
    for k in ["rx_chests", "rx_done"] {
        out.insert(k.into(), b.extra.get(k).cloned().unwrap_or(json!({})));
    }
    for k in ["budget", "bootstrapped"] {
        if let Some(v) = b.extra.get(k) {
            out.insert(k.into(), v.clone());
        }
    }
    if !b.seeded.is_empty() {
        out.insert("seeded".into(), json!(b.seeded));
    }
    // The carrier kit's base carriers: every recipe with ingredients, none a carrier, that makes a carrier.
    let carriers: BTreeSet<String> = b.param_list("seed_carriers").into_iter().collect();
    let mut base: BTreeSet<String> = BTreeSet::new();
    if !carriers.is_empty() {
        for r in b.data.recipes.values() {
            if r.ingredients.is_empty() || r.ingredients.iter().any(|i| carriers.contains(&i.name)) {
                continue;
            }
            for p in &r.products {
                if p.type_ == "item" && carriers.contains(&p.name) {
                    base.insert(p.name.clone());
                }
            }
        }
    }
    out.insert("carrier_base".into(), lua_list(base.into_iter().map(Value::String).collect()));

    // Entities.
    // (In the game's order: find_entities_filtered lists them by its spatial index, and the simulator steps them so.)
    let order = b.game_order(|_| true);
    let nets = circuit_networks(b);
    let mut seg_filter: BTreeMap<usize, String> = BTreeMap::new();
    for (sid, members) in b.segs.members.iter().enumerate() {
        if let Some(f) = members.iter().find_map(|&(i, k)| b.s.ents[i].boxes[k].filter.clone()) {
            seg_filter.insert(sid, f);
        }
    }
    let mut ents = vec![];
    let links = b.links.clone();
    for &i in &order {
        let e = b.s.ents[i].clone();
        let p = &b.protos.entities[&e.name];
        let t = e.kind.as_str();
        let mut x = Map::new();
        x.insert("id".into(), json!(e.id));
        x.insert("name".into(), json!(e.name));
        x.insert("type".into(), json!(t));
        x.insert("pos".into(), json!([e.pos.0, e.pos.1]));
        x.insert("dir".into(), json!(e.dir));
        if let Some(n) = nets.get(&i) {
            x.insert("nets".into(), Value::Object(n.iter().map(|(k, v)| (k.to_string(), json!(v))).collect()));
        }
        x.insert("bbox".into(), json!(e.bbox));
        if let Some(c) = &e.control {
            x.insert("control".into(), Value::Object(c.clone()));
        }
        if e.disabled_by_script {
            x.insert("disabled_by_script".into(), json!(true));
        }
        let (active, status) = status_of(b, i);
        x.insert("active".into(), json!(active));
        if let Some(s) = status {
            x.insert("status".into(), json!(s));
        }
        if CRAFTERS.contains(&t) {
            let m = mrec.get(&i).map(|&k| &b.machines[k]);
            let rn = e.recipe.clone().or_else(|| m.and_then(|m| m.plan_recipe.clone()));
            if let Some(r) = &rn {
                x.insert("recipe".into(), json!(r));
                need_recipe.insert(r.clone());
            }
            if let Some(pr) = m.and_then(|m| m.plan_recipe.clone()) {
                x.insert("plan_recipe".into(), json!(pr));
            }
            let (sp, prod, cons) = effects(b, i);
            x.insert("speed".into(), num(p.crafting_speed.unwrap_or(1.0) * (1.0 + sp)));
            x.insert("productivity".into(), num(prod));
            x.insert("progress".into(), json!(0));
            x.insert("bonus_progress".into(), json!(0));
            x.insert("finished".into(), json!(0));
            x.insert("input".into(), contents(&e.input, &mut need_item));
            x.insert("output".into(), contents(&e.output, &mut need_item));
            x.insert("modules".into(), contents(&e.modules, &mut need_item));
            if let Some(v) = p.place_result {
                let f = (super::geom::fixed(v.0), super::geom::fixed(v.1));
                x.insert("place_result".into(), json!([v.0, v.1]));
                let r = super::protos::rotate(f, e.dir);
                x.insert("drop_position".into(), json!([e.pos.0 + r.0, e.pos.1 + r.1]));
            }
            if let Some(m) = m {
                if let Some(f) = &m.flow {
                    x.insert("flow".into(), f.clone());
                }
                if let Some(c) = m.cell {
                    x.insert("cell".into(), json!(b.s.ents[c].id));
                }
            }
            if let Some(bu) = &p.burner {
                x.insert(
                    "burner".into(),
                    json!({
                        "fuel": contents(&e.fuel, &mut need_item),
                        "burnt": contents(&e.burnt, &mut need_item),
                        "remaining": 0,
                        "effectivity": bu.effectivity,
                        "categories": lua_list(bu.categories.iter().map(|c| json!(c)).collect()),
                    }),
                );
                x.insert("energy_usage".into(), num(p.energy_usage));
                x.insert("consumption".into(), num(cons));
            }
        }
        if !e.boxes.is_empty() {
            let mut boxes = vec![];
            for (k, bs) in e.boxes.iter().enumerate() {
                let fl = b.segs.fluid_of(&b.s, i, k).filter(|f| f.amount > 0.0);
                let seg = b.segs.of.get(&(i, k)).copied();
                let mut ls = vec![];
                for l in links.get(&(i, k)).cloned().unwrap_or_default() {
                    let mut lm = Map::new();
                    lm.insert("entity".into(), json!(b.s.ents[l.entity].id));
                    lm.insert("box".into(), json!(l.box_index + 1));
                    if let Some(sg) = b.segs.of.get(&(l.entity, l.box_index)) {
                        lm.insert("segment".into(), json!(sg + 1));
                    }
                    lm.insert("flow".into(), json!(l.flow));
                    ls.push(Value::Object(lm));
                }
                let mut bm = Map::new();
                bm.insert("i".into(), json!(k + 1));
                bm.insert("links".into(), lua_list(ls));
                if let Some(sg) = seg {
                    bm.insert("segment".into(), json!(sg + 1));
                }
                bm.insert("capacity".into(), num(bs.capacity));
                bm.insert("kind".into(), json!(p.fluidboxes[bs.proto].production_type));
                // (a box of no filter of its own takes its segment's: the fluid in it, else the filter a machine's box
                // in it has from its recipe)
                let filter = bs
                    .filter
                    .clone()
                    .or_else(|| fl.as_ref().map(|f| f.name.clone()))
                    .or_else(|| seg.and_then(|sg| seg_filter.get(&sg).cloned()));
                if let Some(f) = filter {
                    bm.insert("filter".into(), json!(f));
                }
                if let Some(f) = &fl {
                    need_fluid.insert(f.name.clone());
                    bm.insert(
                        "fluid".into(),
                        json!({"name": f.name, "amount": f.amount, "temperature": f.temperature}),
                    );
                }
                boxes.push(Value::Object(bm));
            }
            x.insert("boxes".into(), Value::Array(boxes));
        }
        if t == "infinity-pipe" {
            if let Some(f) = &e.infinity_pipe {
                let mut m = Map::new();
                m.insert("name".into(), json!(f.name));
                m.insert("mode".into(), json!(f.mode));
                m.insert("percentage".into(), num(f.percentage));
                m.insert(
                    "temperature".into(),
                    num(f
                        .temperature
                        .unwrap_or_else(|| b.protos.fluids.get(&f.name).map(|x| x.default).unwrap_or(15.0))),
                );
                x.insert("infinity".into(), Value::Object(m));
            }
        }
        if t == "valve" {
            if let Some((th, mode)) = &p.valve {
                let mut m = Map::new();
                if let Some(th) = th {
                    m.insert("threshold".into(), num(*th));
                }
                if let Some(mode) = mode {
                    m.insert("mode".into(), json!(mode));
                }
                x.insert("valve".into(), Value::Object(m));
            }
        }
        if t == "inserter" {
            let pk = b.pickup_position(i);
            let dr = b.drop_position(i);
            x.insert("pickup_pos".into(), json!([pk.0, pk.1]));
            x.insert("drop_pos".into(), json!([dr.0, dr.1]));
            let at = |q: (f64, f64)| -> Option<u64> {
                b.s.around(q)
                    .into_iter()
                    .find(|&k| {
                        let y = &b.s.ents[k];
                        y.kind != "inserter" && y.kind != "electric-pole" && y.name != "flow-combinator-output"
                    })
                    .map(|k| b.s.ents[k].id)
            };
            if let Some(v) = at(pk) {
                x.insert("pickup".into(), json!(v));
            }
            if let Some(v) = at(dr) {
                x.insert("drop".into(), json!(v));
            }
            let ip = p.inserter.clone().unwrap_or_default();
            let force = if ip.bulk { bonus.bulk } else { bonus.inserter };
            let stack = 1.0 + ip.stack_size_bonus + if ip.uses_bonus { force } else { 0.0 };
            x.insert("stack".into(), num(stack));
            x.insert("rotation".into(), num(ip.rotation));
            x.insert("extension".into(), num(ip.extension));
            x.insert("use_filters".into(), json!(e.use_filters));
            x.insert("filter_mode".into(), json!(e.filter_mode.clone().unwrap_or_else(|| "whitelist".into())));
            x.insert("filters".into(), lua_list(e.filters.iter().map(|f| json!(f)).collect()));
        }
        if super::belts::BELT_TYPES.contains(&t) {
            let bl = b.belts.get(&i).cloned().unwrap_or_default();
            x.insert("belt_speed".into(), num(p.belt_speed.unwrap_or(0.0)));
            if t == "underground-belt" {
                x.insert("ug".into(), json!(e.io.clone().unwrap_or_else(|| "input".into())));
                if let Some(q) = bl.ug_pair {
                    x.insert("ug_pair".into(), json!(b.s.ents[q].id));
                }
            }
            x.insert("outputs".into(), lua_list(bl.outputs.iter().map(|&q| json!(b.s.ents[q].id)).collect()));
            x.insert("inputs".into(), lua_list(bl.inputs.iter().map(|&q| json!(b.s.ents[q].id)).collect()));
            x.insert(
                "lanes".into(),
                Value::Array(bl.lanes.iter().map(|&l| json!({"length": l, "items": {}})).collect()),
            );
            if t == "splitter" {
                let mut m = Map::new();
                m.insert("input".into(), json!(e.splitter.0.clone().unwrap_or_else(|| "none".into())));
                m.insert("output".into(), json!(e.splitter.1.clone().unwrap_or_else(|| "none".into())));
                if let Some(f) = &e.splitter.2 {
                    m.insert("filter".into(), json!(f));
                }
                x.insert("splitter".into(), Value::Object(m));
            }
            if t == "loader" || t == "loader-1x1" {
                x.insert("loader_type".into(), json!(e.io.clone().unwrap_or_else(|| "input".into())));
            }
        }
        if t == "container" || t == "infinity-container" || t == "logistic-container" {
            x.insert("contents".into(), contents(&e.chest, &mut need_item));
            x.insert("slots".into(), json!(p.chest_slots.unwrap_or(0)));
        }
        for (k, v) in &e.extra {
            x.insert(k.clone(), v.clone());
        }
        if t == "electric-pole" {
            x.insert("pole".into(), json!(true));
        }
        ents.push(Value::Object(x));
    }
    out.insert("entities".into(), Value::Array(ents));

    // Recipes and items referenced.
    let mut recipes = Map::new();
    for rn in &need_recipe {
        let Some(r) = b.data.recipes.get(rn) else { continue };
        let mut ings = vec![];
        for i in &r.ingredients {
            let mut m = Map::new();
            m.insert("type".into(), json!(i.type_));
            m.insert("name".into(), json!(i.name));
            m.insert("amount".into(), num(i.amount));
            if let Some(t) = i.minimum_temperature {
                m.insert("min_temp".into(), num(t));
            }
            if let Some(t) = i.maximum_temperature {
                m.insert("max_temp".into(), num(t));
            }
            if i.type_ == "item" {
                need_item.insert(i.name.clone());
            } else {
                need_fluid.insert(i.name.clone());
            }
            ings.push(Value::Object(m));
        }
        let mut prods = vec![];
        for p in &r.products {
            let mut m = Map::new();
            m.insert("type".into(), json!(p.type_));
            m.insert("name".into(), json!(p.name));
            if p.amount_min.is_some() && p.amount_max.is_some() {
                m.insert("amount_min".into(), num(p.amount_min.unwrap_or(0.0)));
                m.insert("amount_max".into(), num(p.amount_max.unwrap_or(0.0)));
            } else {
                m.insert("amount".into(), num(p.amount));
            }
            m.insert("probability".into(), num(p.chance()));
            if let Some(x) = p.extra_count_fraction.filter(|&x| x != 0.0) {
                m.insert("extra_fraction".into(), num(x));
            }
            if let Some(t) = p.temperature {
                m.insert("temperature".into(), num(t));
            }
            if let Some(x) = p.ignored_by_productivity.filter(|&x| x != 0.0) {
                m.insert("ignored_by_productivity".into(), num(x));
            }
            if p.type_ == "item" {
                need_item.insert(p.name.clone());
            } else {
                need_fluid.insert(p.name.clone());
            }
            prods.push(Value::Object(m));
        }
        let mut m = Map::new();
        m.insert("energy".into(), num(r.energy));
        m.insert("ingredients".into(), lua_list(ings));
        m.insert("products".into(), lua_list(prods));
        m.insert("max_productivity".into(), num(r.maximum_productivity as f64));
        recipes.insert(rn.clone(), Value::Object(m));
    }
    out.insert("recipes".into(), Value::Object(recipes));
    // (the loader's lanes and sources name items too; and every source's keep)
    let mut items = Map::new();
    for n in &need_item {
        let Some(it) = b.protos.items.get(n) else { continue };
        let mut m = Map::new();
        m.insert("stack".into(), json!(it.stack));
        m.insert("fuel".into(), num(it.fuel));
        if let Some(x) = &it.burnt {
            m.insert("burnt".into(), json!(x));
        }
        m.insert("fuel_categories".into(), lua_list(it.fuel_categories.iter().map(|c| json!(c)).collect()));
        items.insert(n.clone(), Value::Object(m));
    }
    out.insert("items".into(), Value::Object(items));
    let mut fluids = Map::new();
    for n in &need_fluid {
        if let Some(f) = b.protos.fluids.get(n) {
            fluids.insert(n.clone(), json!({"default": f.default, "max": f.max}));
        }
    }
    out.insert("fluids".into(), Value::Object(fluids));
    // The run's params, without long strings (the blueprint).
    let mut params = Map::new();
    if let Value::Object(o) = &b.params {
        for (k, v) in o {
            if v.as_str().is_none_or(|s| s.len() < 2000) {
                params.insert(k.clone(), v.clone());
            }
        }
    }
    out.insert("params".into(), Value::Object(params));
    let _ = list;
    Value::Object(out)
}

/// An entity's active flag and status right after the build (as the game reads them then: nothing has run yet).
fn status_of(b: &Builder, i: usize) -> (bool, Option<u64>) {
    let e = &b.s.ents[i];
    let p = &b.protos.entities[&e.name];
    match e.kind.as_str() {
        "assembling-machine" | "furnace" => {
            if e.kind == "furnace" && e.recipe.is_none() {
                return (true, Some(18));
            }
            if p.electric {
                return (true, Some(60));
            }
            if p.burner.is_none() {
                // (a fluid-burning machine: no fuel yet)
                return (true, Some(29));
            }
            if e.fuel.values().all(|&n| n <= 0.0) {
                return (true, Some(29));
            }
            // A burner with fuel: working when it holds a craft's worth of each ingredient.
            let r = e.recipe.as_deref().and_then(|r| b.data.recipes.get(r));
            let ready = r.is_some_and(|r| {
                r.ingredients.iter().all(|ing| {
                    if ing.type_ == "item" {
                        e.input.get(&ing.name).copied().unwrap_or(0.0) >= ing.amount
                    } else {
                        (0..e.boxes.len()).any(|k| {
                            e.boxes[k].filter.as_deref() == Some(&ing.name)
                                && b.segs.fluid_of(&b.s, i, k).is_some_and(|f| f.amount >= ing.amount)
                        })
                    }
                })
            });
            (true, Some(if ready { 1 } else { 31 }))
        }
        "inserter" => {
            (true, Some(if e.control.as_ref().is_some_and(|c| c.contains_key("set_filters")) { 70 } else { 60 }))
        }
        "beacon" => (true, Some(60)),
        "infinity-pipe" | "electric-energy-interface" => (true, Some(1)),
        "infinity-container" => (true, Some(2)),
        "container" | "logistic-container" => (false, Some(2)),
        "loader" | "loader-1x1" => {
            if e.disabled_by_script {
                (false, Some(66))
            } else {
                (true, Some(1))
            }
        }
        "transport-belt" | "splitter" | "pipe" | "pipe-to-ground" | "constant-combinator" | "storage-tank" => {
            (false, Some(1))
        }
        "arithmetic-combinator" | "decider-combinator" => (false, Some(60)),
        "valve" => (true, None),
        _ => (false, None),
    }
}
