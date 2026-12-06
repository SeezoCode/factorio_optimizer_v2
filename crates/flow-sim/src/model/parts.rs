//! The parts the in-game check builds into its test copy at a help level (mods/factorio-optimizer-verify/control.lua
//! `start`: flow combinators, deciders, exits, voids, helper poles, reserve gates, their wires and the circuit settings
//! of the machines, inserters and belts they work through), as blueprint entities: the help-level blueprints the emit
//! phase writes (fo-run phases/emit.rs), so that nobody merges a check's export into a blueprint by hand again.
//!
//! The parts are the flow model's ([super::control], [super::voids]): built from the layout where the check builds
//! them, and turned here into the blueprint's terms, as the game writes them when it makes a blueprint of the built
//! copy (Factorio 2.1, measured on the check's `--export-built` copies of five layouts at L1 and L1c):
//!
//! - positions in the blueprint's own frame (the check's bp_pos), directions in 16ths, new entities numbered after
//!   the blueprint's own in position order (x, then y), as the game lists a blueprint's entities;
//! - a machine's, inserter's or belt's settings as `circuit_enabled` and `circuit_condition` (a signal's type left
//!   out for an item, the constant and comparator written), a machine's `read_contents`, `include_in_crafting` (only
//!   when off), `read_working` / `working_signal`, `read_recipe_finished` / `recipe_finished_signal`, an inserter's
//!   `circuit_set_filters` (with `use_filters`) and `circuit_read_hand_contents` / `circuit_hand_read_mode` (the
//!   mode only when not 0, "hold"), a belt's
//!   `circuit_read_hand_contents` and `circuit_contents_read_mode` (only when it is enabled, reads or is wired: the
//!   game leaves out a control behaviour with nothing set on an entity on no circuit network, even one the check
//!   asked for);
//! - a decider's `decider_conditions` as the game writes them: a condition's constant left out when 0, its
//!   comparator when "<", its compare type when "or", its networks when both; an output's networks when both and
//!   its constant when 1; `else_outputs` empty;
//! - a flow combinator's `arithmetic_conditions` (no signals, constants 0, "+") and its program as the entity tag
//!   `flow_combinator` (the flow-combinator mod reads it when the cell is built; the game's own export of a built copy
//!   has no such tag, a blueprint made by script raising no setup event, so its cells come without a program);
//! - circuit wires as `[entity, connector, entity, connector]` (1 red, 2 green, a combinator's output 3 red and 4
//!   green), copper wires of helper poles as connector 5 (a helper pole takes the poles in reach as the game
//!   connects a pole: the nearest first, none already wired to one it took).
//!
//! Left out, as no blueprint holds them: the check's power (an energy interface and a pole beside it, off to the
//! side), the cells' hidden output combinators (the mod makes them when a cell is built), and everything the check
//! does by script while it runs ([left_out]).

use super::check::{control_from_blueprint, Builder};
use super::protos::{list, Protos};
use super::{blueprint_json, Options};
use anyhow::{bail, Result};
use fo_core::data::data_model::RootData;
use indexmap::IndexMap;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A help level's blueprint: the blueprint the check builds from, with what the check builds into it from real
/// entities.
#[derive(Clone, Debug)]
pub struct LevelBlueprint {
    /// `{"blueprint": {...}}`: the input's entities (less those the check took away), the parts after them in
    /// position order, the circuit settings and wires.
    pub blueprint: Value,
    /// The parts' entity numbers (in [Self::blueprint]).
    pub parts: BTreeSet<i64>,
    /// The entity numbers of the input's entities the check gave circuit settings.
    pub settings: BTreeSet<i64>,
    /// The input's entities the check took away, by name: an output port's infinity pipe where a real void or a
    /// plain pipe end stands now.
    pub removed: IndexMap<String, usize>,
    /// The parts by name.
    pub added: IndexMap<String, usize>,
    /// The wires added (circuit wires, and copper wires to helper poles).
    pub wires: usize,
    /// The model builder's warnings (a part it does not build, a machine with no room for its cell, ...).
    pub warnings: Vec<String>,
}

/// The blueprint of [bp] (a blueprint string or its JSON) as the check leaves its test copy after its build under
/// [params]: [data] (raw, see [super::raw_root_data]), [protos], [opts] as for [super::model_from_blueprint]
/// (with [Options::reserve_gates] the reserve gates the check sets ten seconds into its run are in).
pub fn level_blueprint(
    bp: &Value,
    data: &RootData,
    protos: &Protos,
    params: &Value,
    opts: &Options,
) -> Result<LevelBlueprint> {
    let bpj = blueprint_json(bp)?;
    let mut b = Builder::new(protos, data, params.clone(), opts.clone());
    b.start(&bpj)?;
    Ok(convert(&b, &bpj))
}

/// A number as the game writes it in a blueprint: whole numbers without a fraction.
fn num(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() < 9.0e15 {
        json!(v as i64)
    } else {
        json!(v)
    }
}

/// A cell's program with its numbers as the game writes them (whole numbers without a fraction), as the mod gives it
/// back for a blueprint.
fn tidy(v: &Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => n.as_f64().map_or(v.clone(), num),
        Value::Array(a) => Value::Array(a.iter().map(tidy).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), tidy(x))).collect()),
        _ => v.clone(),
    }
}

fn numv(v: Option<&Value>, default: f64) -> f64 {
    v.and_then(|x| x.as_f64()).unwrap_or(default)
}

/// A signal (the model's `{"type", "name"}`) as a blueprint has it: no type for an item.
fn signal(v: &Value) -> Value {
    let mut m = Map::new();
    let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("item");
    if t != "item" {
        m.insert("type".into(), json!(t));
    }
    m.insert("name".into(), v.get("name").cloned().unwrap_or(Value::Null));
    Value::Object(m)
}

/// An enable condition (the model's `{"first", "second", "constant", "comparator"}`): `circuit_condition`.
fn circuit_condition(c: &Value) -> Value {
    let mut m = Map::new();
    if let Some(s) = c.get("first") {
        m.insert("first_signal".into(), signal(s));
    }
    if let Some(s) = c.get("second") {
        m.insert("second_signal".into(), signal(s));
    }
    m.insert("constant".into(), num(numv(c.get("constant"), 0.0)));
    m.insert("comparator".into(), c.get("comparator").cloned().unwrap_or(json!("<")));
    Value::Object(m)
}

fn both(v: Option<&Value>) -> bool {
    v.is_none_or(|n| n.get("red") != Some(&json!(false)) && n.get("green") != Some(&json!(false)))
}

/// A decider's parameters (the model's, as the export reads them back) as `decider_conditions`.
fn decider_conditions(p: &Value) -> Value {
    let conds: Vec<Value> = list(p.get("conditions"))
        .iter()
        .map(|c| {
            let mut m = Map::new();
            if let Some(s) = c.get("first") {
                m.insert("first_signal".into(), signal(s));
            }
            if let Some(s) = c.get("second") {
                m.insert("second_signal".into(), signal(s));
            }
            let k = numv(c.get("constant"), 0.0);
            if k != 0.0 && c.get("second").is_none() {
                m.insert("constant".into(), num(k));
            }
            let cmp = c.get("comparator").and_then(|x| x.as_str()).unwrap_or("<");
            if cmp != "<" {
                m.insert("comparator".into(), json!(cmp));
            }
            let ct = c.get("compare_type").and_then(|x| x.as_str()).unwrap_or("or");
            if ct != "or" {
                m.insert("compare_type".into(), json!(ct));
            }
            if !both(c.get("first_nets")) {
                m.insert("first_signal_networks".into(), c["first_nets"].clone());
            }
            if !both(c.get("second_nets")) {
                m.insert("second_signal_networks".into(), c["second_nets"].clone());
            }
            Value::Object(m)
        })
        .collect();
    let outs: Vec<Value> = list(p.get("outputs"))
        .iter()
        .map(|o| {
            let mut m = Map::new();
            if let Some(s) = o.get("signal") {
                m.insert("signal".into(), signal(s));
            }
            m.insert("copy_count_from_input".into(), json!(o.get("copy").and_then(|x| x.as_bool()).unwrap_or(true)));
            if !both(o.get("nets")) {
                m.insert("networks".into(), o["nets"].clone());
            }
            let k = numv(o.get("constant"), 1.0);
            if k != 1.0 {
                m.insert("constant".into(), num(k));
            }
            Value::Object(m)
        })
        .collect();
    json!({"conditions": conds, "outputs": outs, "else_outputs": []})
}

/// An arithmetic combinator's parameters (a flow combinator's: none) as `arithmetic_conditions`.
fn arithmetic_conditions(p: &Value) -> Value {
    let mut m = Map::new();
    if let Some(s) = p.get("first_signal") {
        m.insert("first_signal".into(), signal(s));
    } else {
        m.insert("first_constant".into(), num(numv(p.get("first_constant"), 0.0)));
    }
    if let Some(s) = p.get("second_signal") {
        m.insert("second_signal".into(), signal(s));
    } else {
        m.insert("second_constant".into(), num(numv(p.get("second_constant"), 0.0)));
    }
    m.insert("operation".into(), p.get("operation").cloned().unwrap_or(json!("*")));
    if let Some(s) = p.get("output_signal") {
        m.insert("output_signal".into(), signal(s));
    }
    if !both(p.get("first_nets")) {
        m.insert("first_signal_networks".into(), p["first_nets"].clone());
    }
    if !both(p.get("second_nets")) {
        m.insert("second_signal_networks".into(), p["second_nets"].clone());
    }
    Value::Object(m)
}

/// An entity's circuit settings (the model's control, as the export reads them back) as the blueprint's
/// `control_behavior` keys, for an entity of prototype type [kind], [wired] to a circuit network or not.
pub fn control_behavior(kind: &str, c: &Map<String, Value>, wired: bool) -> Map<String, Value> {
    let mut cb = Map::new();
    let flag = |k: &str| c.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    if flag("enable") {
        cb.insert("circuit_enabled".into(), json!(true));
        if let Some(cond) = c.get("condition") {
            cb.insert("circuit_condition".into(), circuit_condition(cond));
        }
    }
    match kind {
        // (Measured: a belt neither enabled by circuit nor reading has none, unless it is wired: the game leaves out a
        // control behaviour with nothing set on an entity on no circuit network.)
        "transport-belt" | "underground-belt" | "splitter" if flag("enable") || flag("read_contents") || wired => {
            cb.insert("circuit_read_hand_contents".into(), json!(flag("read_contents")));
            cb.insert("circuit_contents_read_mode".into(), num(numv(c.get("read_mode"), 0.0)));
        }
        "assembling-machine" | "furnace" | "rocket-silo" => {
            if flag("read_contents") {
                cb.insert("read_contents".into(), json!(true));
            }
            if c.get("in_crafting") == Some(&json!(false)) {
                cb.insert("include_in_crafting".into(), json!(false));
            }
            if flag("read_finished") {
                cb.insert("read_recipe_finished".into(), json!(true));
                if let Some(s) = c.get("finished_signal") {
                    cb.insert("recipe_finished_signal".into(), signal(s));
                }
            }
            if flag("read_working") {
                cb.insert("read_working".into(), json!(true));
                if let Some(s) = c.get("working_signal") {
                    cb.insert("working_signal".into(), signal(s));
                }
            }
        }
        "inserter" => {
            if flag("set_filters") {
                cb.insert("circuit_set_filters".into(), json!(true));
            }
            if flag("read_hand") {
                cb.insert("circuit_read_hand_contents".into(), json!(true));
                // (Measured: the game leaves out the mode when it is 0, "hold".)
                let mode = numv(c.get("hand_mode"), 0.0);
                if mode != 0.0 {
                    cb.insert("circuit_hand_read_mode".into(), num(mode));
                }
            }
        }
        "decider-combinator" => {
            if let Some(p) = c.get("parameters") {
                cb.insert("decider_conditions".into(), decider_conditions(p));
            }
        }
        "arithmetic-combinator" => {
            if let Some(p) = c.get("parameters") {
                cb.insert("arithmetic_conditions".into(), arithmetic_conditions(p));
            }
        }
        _ => {}
    }
    cb
}

/// A wire connector's number in a blueprint.
fn connector(c: &str) -> i64 {
    match c {
        "circuit_red" | "combinator_input_red" => 1,
        "circuit_green" | "combinator_input_green" => 2,
        "combinator_output_red" => 3,
        "combinator_output_green" => 4,
        _ => 0,
    }
}

/// A wire's two ends, the lesser first (a wire has no direction).
type WireKey = ((i64, i64), (i64, i64));

fn wire_key(a: (i64, i64), b: (i64, i64)) -> WireKey {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

fn wire_of(w: &Value) -> Option<WireKey> {
    let a = w.as_array()?;
    let n = |i: usize| a.get(i).and_then(|x| x.as_i64());
    Some(wire_key((n(0)?, n(1)?), (n(2)?, n(3)?)))
}

/// The surface after the build as a blueprint (see [LevelBlueprint]).
fn convert(b: &Builder, bpj: &Value) -> LevelBlueprint {
    let input: Vec<Value> = list(bpj.get("entities")).into_iter().cloned().collect();
    let to_surface: BTreeMap<usize, usize> = b.from_bp.iter().map(|(&i, &k)| (k, i)).collect();
    let harness: BTreeSet<usize> = b.harness.iter().copied().collect();
    let number_of = |k: usize, e: &Value| e.get("entity_number").and_then(|n| n.as_i64()).unwrap_or(k as i64 + 1);
    let mut ents: Vec<Value> = vec![];
    let mut number: BTreeMap<usize, i64> = BTreeMap::new();
    let mut gone: BTreeSet<i64> = BTreeSet::new();
    let mut removed: IndexMap<String, usize> = IndexMap::new();
    let mut settings: BTreeSet<i64> = BTreeSet::new();
    for (k, e) in input.iter().enumerate() {
        let n = number_of(k, e);
        let Some(&i) = to_surface.get(&k) else {
            // (No prototype for it: the check could not build it either; it stays as it is.)
            ents.push(e.clone());
            continue;
        };
        let x = &b.s.ents[i];
        if !x.valid {
            *removed.entry(x.name.clone()).or_insert(0) += 1;
            gone.insert(n);
            continue;
        }
        number.insert(i, n);
        let before = e.get("control_behavior").and_then(|cb| control_from_blueprint(&x.kind, cb));
        let mut out = e.clone();
        if let Some(c) = x.control.as_ref().filter(|c| Some(*c) != before.as_ref()) {
            let set = control_behavior(&x.kind, c, !x.wires.is_empty());
            if !set.is_empty() {
                let mut cb = e.get("control_behavior").and_then(|v| v.as_object()).cloned().unwrap_or_default();
                cb.extend(set);
                out["control_behavior"] = Value::Object(cb);
                settings.insert(n);
            }
        }
        ents.push(out);
    }
    // The parts: what the check placed and kept, but its power and what no blueprint takes.
    let mut parts: Vec<(f64, f64, usize)> = (0..b.s.ents.len())
        .filter(|i| {
            let x = &b.s.ents[*i];
            x.valid
                && !b.from_bp.contains_key(i)
                && !harness.contains(i)
                && !b.protos.entities.get(&x.name).is_some_and(|p| p.flags.contains("not-blueprintable"))
        })
        .map(|i| {
            let p = b.bp_pos(b.s.ents[i].pos);
            (p.0, p.1, i)
        })
        .collect();
    parts.sort_by(|a, c| {
        a.0.total_cmp(&c.0).then(a.1.total_cmp(&c.1)).then(b.s.ents[a.2].name.cmp(&b.s.ents[c.2].name))
    });
    let first = input.iter().enumerate().map(|(k, e)| number_of(k, e)).max().unwrap_or(0) + 1;
    let mut part_numbers = BTreeSet::new();
    let mut added: IndexMap<String, usize> = IndexMap::new();
    for (next, (x, y, i)) in (first..).zip(parts) {
        let e = &b.s.ents[i];
        let mut m = Map::new();
        m.insert("entity_number".into(), json!(next));
        m.insert("name".into(), json!(e.name));
        m.insert("position".into(), json!({"x": num(x), "y": num(y)}));
        if e.dir != 0 {
            m.insert("direction".into(), json!(e.dir));
        }
        if let Some(c) = &e.control {
            let cb = control_behavior(&e.kind, c, !e.wires.is_empty());
            if !cb.is_empty() {
                m.insert("control_behavior".into(), Value::Object(cb));
            }
        }
        if e.use_filters {
            m.insert("use_filters".into(), json!(true));
        }
        if let Some(cfg) = e.extra.get("flow_cfg") {
            m.insert("tags".into(), json!({ "flow_combinator": tidy(cfg) }));
        }
        ents.push(Value::Object(m));
        number.insert(i, next);
        part_numbers.insert(next);
        *added.entry(e.name.clone()).or_insert(0) += 1;
    }
    // A part on another entity: the check's create_entity does not ask whether the place is free (a helper pole at a
    // spot find_non_colliding_position found free before the game put it on the tile's centre can stand on a pipe,
    // in the game as in the model); a blueprint holds both, but the game builds only one of them from it.
    let mut warnings = b.warnings.clone();
    let layers = |name: &str| b.protos.entities.get(name).map(|p| &p.collision_layers);
    for (&i, &n) in &number {
        if !part_numbers.contains(&n) {
            continue;
        }
        let e = &b.s.ents[i];
        for j in b.s.in_area(e.bbox) {
            let Some(&m) = number.get(&j).filter(|_| j != i && b.s.ents[j].valid) else { continue };
            // (Two parts on each other: said once.)
            if part_numbers.contains(&m) && m < n {
                continue;
            }
            let o = &b.s.ents[j];
            if let (Some(a), Some(c)) = (layers(&e.name), layers(&o.name)) {
                if !a.is_disjoint(c) {
                    let (x, y) = b.bp_pos(e.pos);
                    warnings.push(format!(
                        "the {} the check placed at ({x}, {y}) stands on a {}: the game builds only one of them from a blueprint",
                        e.name, o.name
                    ));
                }
            }
        }
    }
    // Wires: the input's own (less those to entities the check took away), then those the check made.
    let mut wires: Vec<Value> = vec![];
    let mut have: BTreeSet<WireKey> = BTreeSet::new();
    for w in list(bpj.get("wires")) {
        let Some(k) = wire_of(w) else { continue };
        if gone.contains(&k.0 .0) || gone.contains(&k.1 .0) {
            continue;
        }
        have.insert(k);
        wires.push(w.clone());
    }
    let mut new: BTreeSet<WireKey> = BTreeSet::new();
    for (&i, &ni) in &number {
        let e = &b.s.ents[i];
        for (c, (j, cj)) in &e.wires {
            if let Some(&nj) = number.get(j) {
                let k = wire_key((ni, connector(c)), (nj, connector(cj)));
                if !have.contains(&k) {
                    new.insert(k);
                }
            }
        }
        for j in &e.copper {
            if let Some(&nj) = number.get(j) {
                let k = wire_key((ni, 5), (nj, 5));
                if !have.contains(&k) {
                    new.insert(k);
                }
            }
        }
    }
    let n_new = new.len();
    wires.extend(new.into_iter().map(|((a, ca), (c, cc))| json!([a, ca, c, cc])));
    let mut out = bpj.clone();
    out["entities"] = Value::Array(ents);
    out["wires"] = Value::Array(wires);
    LevelBlueprint {
        blueprint: json!({ "blueprint": out }),
        parts: part_numbers,
        settings,
        removed,
        added,
        wires: n_new,
        warnings,
    }
}

/// What [onto_factory] carried over.
#[derive(Clone, Debug, Default)]
pub struct Carried {
    /// The parts by name.
    pub added: IndexMap<String, usize>,
    /// The factory's entities a part took the place of, by name: where the test copy has a feed (an output port's
    /// infinity pipe) the check put a part in its place (the pipe end before a real void).
    pub replaced: IndexMap<String, usize>,
    /// The factory's entities given circuit settings.
    pub settings: usize,
    /// The wires added.
    pub wires: usize,
    /// Wires of the level that end on an entity of the test copy only (its feeds), left out.
    pub wires_left: usize,
}

/// Is [name] one of the test copy's feeds (loaders and infinity chests at the item ports, infinity pipes)?
fn feed(name: &str) -> bool {
    name.contains("infinity") || name.contains("loader")
}

/// The player's blueprint at a level: [factory] (the factory blueprint, `{"blueprint": ...}` or a string, in the
/// test copy's frame: the test copy is the factory with feeds in place of its ports' last entities) with [level]'s
/// parts, the settings of the entities both have and the wires between them. A factory entity where the test copy
/// has a feed stays, unless the check put a part in the feed's place (the part takes it). With [tags], the tags the
/// level's blueprint gives the factory's entities too (the factory-flow mod's plan, levels L2 and L2s: at L1c the
/// cells carry their own plan, and the machines' tags would have the factory-flow mod, where a player has it too,
/// run its rules on top of the cells).
pub fn onto_factory(factory: &Value, level: &LevelBlueprint, tags: bool) -> Result<(Value, Carried)> {
    let mut fbp = blueprint_json(factory)?;
    let lbp = &level.blueprint["blueprint"];
    let place = |e: &Value| -> (u64, u64) {
        let p = &e["position"];
        let r = |v: &Value| (v.as_f64().unwrap_or(0.0) + 0.0).to_bits();
        (r(&p["x"]), r(&p["y"]))
    };
    let key = |e: &Value| -> (String, (u64, u64)) { (e["name"].as_str().unwrap_or("").to_string(), place(e)) };
    let num_of = |e: &Value| e.get("entity_number").and_then(|n| n.as_i64()).unwrap_or(0);
    let lents = list(lbp.get("entities"));
    let in_level: HashMap<(String, (u64, u64)), &Value> = lents.iter().map(|e| (key(e), *e)).collect();
    // What the level has at each place: a part, a feed.
    let mut part_at: HashSet<(u64, u64)> = HashSet::new();
    let mut feed_at: HashSet<(u64, u64)> = HashSet::new();
    for e in &lents {
        if level.parts.contains(&num_of(e)) {
            part_at.insert(place(e));
        }
        if feed(e["name"].as_str().unwrap_or("")) {
            feed_at.insert(place(e));
        }
    }
    let mut carried = Carried::default();
    let mut ents: Vec<Value> = vec![];
    let mut gone: HashSet<i64> = HashSet::new();
    let mut stray = 0;
    for e in list(fbp.get("entities")) {
        if !in_level.contains_key(&key(e)) {
            if part_at.contains(&place(e)) {
                *carried.replaced.entry(e["name"].as_str().unwrap_or("").to_string()).or_insert(0) += 1;
                gone.insert(num_of(e));
                continue;
            }
            if !feed_at.contains(&place(e)) {
                stray += 1;
            }
        }
        ents.push(e.clone());
    }
    if stray > 0 {
        bail!(
            "the factory blueprint is not the test copy's factory: {stray} of its {} entities are not in it",
            list(fbp.get("entities")).len()
        );
    }
    let at: HashMap<(String, (u64, u64)), usize> = ents.iter().enumerate().map(|(k, e)| (key(e), k)).collect();
    let mut numbers: HashMap<i64, i64> = HashMap::new();
    let mut next = ents.iter().map(num_of).max().unwrap_or(0).max(gone.iter().copied().max().unwrap_or(0)) + 1;
    let fents = ents.clone();
    for e in lents {
        let n = num_of(e);
        if let Some(&k) = at.get(&key(e)) {
            numbers.insert(n, num_of(&fents[k]));
            let f = ents[k].as_object_mut().expect("an entity");
            if level.settings.contains(&n) {
                if let Some(cb) = e.get("control_behavior") {
                    f.insert("control_behavior".into(), cb.clone());
                    carried.settings += 1;
                }
            }
            if tags {
                match e.get("tags") {
                    Some(t) => f.insert("tags".into(), t.clone()),
                    None => f.remove("tags"),
                };
            }
        } else if level.parts.contains(&n) {
            let mut p = e.clone();
            p["entity_number"] = json!(next);
            numbers.insert(n, next);
            next += 1;
            *carried.added.entry(e["name"].as_str().unwrap_or("").to_string()).or_insert(0) += 1;
            ents.push(p);
        }
    }
    // The factory's wires but those to an entity a part took the place of, then the level's between entities it has.
    let mut wires: Vec<Value> = list(fbp.get("wires"))
        .into_iter()
        .filter(|w| wire_of(w).is_some_and(|((a, _), (c, _))| !gone.contains(&a) && !gone.contains(&c)))
        .cloned()
        .collect();
    let mut have: BTreeSet<WireKey> = wires.iter().filter_map(wire_of).collect();
    for w in list(lbp.get("wires")) {
        let Some(((a, ca), (c, cc))) = wire_of(w) else { continue };
        match (numbers.get(&a), numbers.get(&c)) {
            (Some(&na), Some(&nc)) => {
                let k = wire_key((na, ca), (nc, cc));
                if have.insert(k) {
                    wires.push(json!([k.0 .0, k.0 .1, k.1 .0, k.1 .1]));
                    carried.wires += 1;
                }
            }
            _ => carried.wires_left += 1,
        }
    }
    fbp["entities"] = Value::Array(ents);
    fbp["wires"] = Value::Array(wires);
    Ok((json!({ "blueprint": fbp }), carried))
}

/// What the check does at [params] that no blueprint holds: it runs by script, or stands for the factory's
/// surroundings in the test copy. One line each.
pub fn left_out(params: &Value) -> Vec<String> {
    let on = |k: &str| params.get(k).is_some_and(|v| !v.is_null() && v != &json!(false));
    let mut out = vec![
        "the test copy's feeds: loaders and infinity chests at the item ports and infinity pipes at the fluid ports (with any pipes the test copy lays to reach them), which the check fills and empties by script (the test copy has them, the factory blueprint has none)".to_string(),
    ];
    if on("prime_all") {
        out.push("the warm start: the check fills each machine with its ingredients and fuel before it runs".into());
    }
    if on("seeds") || on("carrier_kit") || on("seed_through") {
        out.push(format!(
            "loop starters and carriers the check hands out by script ({})",
            if on("seed_through") { "all along" } else { "during the warm-up" }
        ));
    }
    if on("bootstrap") {
        out.push("bootstrap: a loop starved of its carrier for two minutes is given it by script".into());
    }
    if on("relief") {
        out.push(
            "the check's own relief by script, where it built no exit (no room beside the machine) and at fluid ports without a void"
                .into(),
        );
    }
    if on("relief_exits") {
        out.push(
            "emptying the exit chests: the check empties them by script; in a factory a steel chest fills (48 stacks) and its exit then stops"
                .into(),
        );
    }
    if on("circuit") {
        out.push("running the flow program: the flow-combinator mod (mods/flow-combinator) runs each cell's program from its tag and makes its two hidden output combinators when the cell is built".into());
    }
    if on("raise_built") || on("mod_settings") {
        let settings: Vec<String> = params
            .get("mod_settings")
            .and_then(|m| m.as_object())
            .map(|m| m.iter().map(|(k, v)| format!("{k}={v}")).collect())
            .unwrap_or_default();
        out.push(format!(
            "the factory-flow mod (mods/factory-flow) runs the rules from the machines' flow tags, with the map settings the check sets: {}",
            if settings.is_empty() { "its defaults".to_string() } else { settings.join(", ") }
        ));
    }
    for k in super::NOT_BUILT {
        if on(k) {
            out.push(format!("params.{k}: not built from the layout (the check's script)"));
        }
    }
    out
}
