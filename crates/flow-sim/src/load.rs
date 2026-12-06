//! Builds the World from the check's export (mods/factorio-optimizer-verify/control.lua, flow_sim_export).

use crate::belts::*;
use crate::sim::*;
use crate::world::*;
use serde_json::Value;

fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}
fn fo(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}
fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}
fn b(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}
/// A Lua table exported as JSON: an array, or {} when empty.
pub fn arr(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Object(o)) => {
            // (a sparse array comes out as an object keyed "1", "2", ...)
            let mut kv: Vec<(usize, Value)> =
                o.iter().filter_map(|(k, x)| k.parse::<usize>().ok().map(|i| (i, x.clone()))).collect();
            kv.sort_by_key(|p| p.0);
            kv.into_iter().map(|p| p.1).collect()
        }
        _ => vec![],
    }
}
fn pos(v: &Value) -> (f64, f64) {
    let a = arr(v.get("pos"));
    (a.first().and_then(|x| x.as_f64()).unwrap_or(0.0), a.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0))
}
fn pair(v: Option<&Value>) -> (f64, f64) {
    let a = arr(v);
    (a.first().and_then(|x| x.as_f64()).unwrap_or(0.0), a.get(1).and_then(|x| x.as_f64()).unwrap_or(0.0))
}

fn sig_key(v: &Value) -> Option<String> {
    let n = v.get("name")?.as_str()?;
    let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("item");
    Some(format!("{}/{}", t, n))
}

fn sigref(sg: &mut Signals, v: Option<&Value>) -> Option<SigRef> {
    let v = v?;
    let k = sig_key(v)?;
    Some(match k.as_str() {
        "virtual/signal-anything" => SigRef::Anything,
        "virtual/signal-everything" => SigRef::Everything,
        "virtual/signal-each" => SigRef::Each,
        _ => SigRef::One(sg.id(&k)),
    })
}

fn cond(sg: &mut Signals, v: Option<&Value>) -> Option<Cond> {
    let v = v?;
    Some(Cond {
        first: sigref(sg, v.get("first")),
        second: sigref(sg, v.get("second")),
        constant: f(v, "constant") as i64,
        cmp: Cmp::parse(s(v, "comparator")),
    })
}

fn inv(sg: &mut Signals, v: Option<&Value>) -> Inv {
    let mut out = Inv::default();
    if let Some(Value::Object(o)) = v {
        for (k, n) in o {
            let id = sg.item(k);
            inv_add(&mut out, id, n.as_f64().unwrap_or(0.0) as i64);
        }
    }
    out
}

/// The World of the model file at [path] (plain or gzipped JSON).
pub fn load(path: &str) -> World {
    let m = crate::json::read_file(std::path::Path::new(path)).expect("read the model");
    load_value(&m)
}

/// The World of a model document. Its objects must be in sorted key order ([crate::json::canonical]): the order in
/// which keys are met numbers the signals and fills the maps.
pub fn load_value(m: &Value) -> World {
    let mut w = World::default();
    w.tick0 = f(m, "tick") as u64;
    w.tick = w.tick0;
    w.params = m.get("params").cloned().unwrap_or(Value::Null);
    let sg = &mut w.sig;

    // Items and recipes.
    if let Some(Value::Object(items)) = m.get("items") {
        for (n, it) in items {
            let id = sg.item(n);
            w.stack.insert(id, f(it, "stack").max(1.0) as i64);
            let fv = f(it, "fuel");
            if fv > 0.0 {
                w.fuel_value.insert(id, fv);
            }
            if let Some(Value::Array(cs)) = it.get("fuel_categories") {
                let cs: Vec<String> = cs.iter().filter_map(|c| c.as_str().map(|x| x.to_string())).collect();
                if !cs.is_empty() {
                    w.fuel_cats.insert(id, cs);
                }
            }
            if let Some(bn) = it.get("burnt").and_then(|x| x.as_str()) {
                let bid = sg.item(bn);
                w.burnt_result.insert(id, bid);
            }
        }
    }
    let mut recipe_ix: HashMap<String, usize> = HashMap::default();
    if let Some(Value::Object(rs)) = m.get("recipes") {
        let mut names: Vec<&String> = rs.keys().collect();
        names.sort();
        for n in names {
            let r = &rs[n];
            let mut ings = vec![];
            for i in arr(r.get("ingredients")) {
                let fluid = s(&i, "type") == "fluid";
                let id = if fluid { sg.fluid(s(&i, "name")) } else { sg.item(s(&i, "name")) };
                ings.push(Ingredient {
                    sig: id,
                    fluid,
                    amount: f(&i, "amount"),
                    min_temp: fo(&i, "min_temp"),
                    max_temp: fo(&i, "max_temp"),
                });
            }
            let mut prods = vec![];
            for p in arr(r.get("products")) {
                let fluid = s(&p, "type") == "fluid";
                let id = if fluid { sg.fluid(s(&p, "name")) } else { sg.item(s(&p, "name")) };
                prods.push(Product {
                    sig: id,
                    fluid,
                    amount: f(&p, "amount"),
                    amount_min: f(&p, "amount_min"),
                    amount_max: f(&p, "amount_max"),
                    probability: fo(&p, "probability").unwrap_or(1.0),
                    extra_fraction: f(&p, "extra_fraction"),
                    temperature: fo(&p, "temperature"),
                    ignored_by_productivity: f(&p, "ignored_by_productivity"),
                });
            }
            recipe_ix.insert(n.clone(), w.recipes.len());
            w.recipes.push(Recipe {
                name: n.clone(),
                energy: f(r, "energy").max(1e-6),
                ingredients: ings,
                products: prods,
            });
        }
    }

    let ents = arr(m.get("entities"));
    // Circuit networks.
    let mut net_ix: HashMap<i64, usize> = HashMap::default();
    for e in ents.iter() {
        if let Some(Value::Object(n)) = e.get("nets") {
            for (_, id) in n {
                let id = id.as_i64().unwrap_or(-1);
                if !net_ix.contains_key(&id) {
                    net_ix.insert(id, net_ix.len());
                }
            }
        }
    }
    w.nets = vec![Net::default(); net_ix.len()];
    let conn_of = |e: &Value| -> Conn {
        let mut c = Conn::default();
        if let Some(Value::Object(n)) = e.get("nets") {
            let g = |k: &str| n.get(k).and_then(|x| x.as_i64()).and_then(|id| net_ix.get(&id).cloned());
            c.red = g("circuit_red");
            c.green = g("circuit_green");
            c.in_red = g("combinator_input_red");
            c.in_green = g("combinator_input_green");
            c.out_red = g("combinator_output_red");
            c.out_green = g("combinator_output_green");
        }
        c
    };

    // Entities by kind.
    let mut machine_of: HashMap<u64, usize> = HashMap::default();
    let mut belt_of: HashMap<u64, usize> = HashMap::default();
    let mut cont_of: HashMap<u64, usize> = HashMap::default();
    let mut splitter_of: HashMap<u64, usize> = HashMap::default();
    let mut loader_of: HashMap<u64, usize> = HashMap::default();
    let mut by_id: HashMap<u64, &Value> = HashMap::default();
    for e in ents.iter() {
        let id = e.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        by_id.insert(id, e);
    }
    let mut seg_cap: HashMap<i64, f64> = HashMap::default();
    let mut seg_amount: HashMap<i64, (Option<Sig>, f64, f64)> = HashMap::default();

    for e in ents.iter() {
        let id = e.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
        let t = s(e, "type");
        let name = s(e, "name");
        let ctl = e.get("control");
        let conn = conn_of(e);
        // fluid boxes of every entity: segment capacity and contents
        for bx in arr(e.get("boxes")) {
            if let Some(seg) = bx.get("segment").and_then(|x| x.as_i64()) {
                *seg_cap.entry(seg).or_insert(0.0) += f(&bx, "capacity");
                // (a machine box with a segment of its own id is part of that segment: its fluid is the segment's)
                {
                    if let Some(fl) = bx.get("fluid") {
                        let fid = sg.fluid(s(fl, "name"));
                        let ent = seg_amount.entry(seg).or_insert((None, 0.0, 15.0));
                        ent.0 = Some(fid);
                        ent.1 += f(fl, "amount");
                        ent.2 = fo(fl, "temperature").unwrap_or(15.0);
                    }
                }
            }
        }
        match t {
            "assembling-machine" | "furnace" | "rocket-silo" => {
                let rn = e.get("recipe").and_then(|x| x.as_str()).map(|x| x.to_string());
                let recipe = rn.as_ref().and_then(|n| recipe_ix.get(n).cloned());
                let c = ctl.cloned().unwrap_or(Value::Null);
                let mut boxes = vec![];
                for bx in arr(e.get("boxes")) {
                    let kind = match s(&bx, "kind") {
                        "input" => BoxKind::Input,
                        "output" => BoxKind::Output,
                        "input-output" => BoxKind::InputOutput,
                        _ => BoxKind::None,
                    };
                    let (fl, am, tp) = match bx.get("fluid") {
                        Some(x) if x.is_object() => {
                            (Some(sg.fluid(s(x, "name"))), f(x, "amount"), fo(x, "temperature").unwrap_or(15.0))
                        }
                        _ => (None, 0.0, 15.0),
                    };
                    let filter = bx.get("filter").and_then(|x| x.as_str()).map(|n| sg.fluid(n));
                    boxes.push((
                        FBox {
                            kind,
                            cap: f(&bx, "capacity"),
                            filter,
                            fluid: fl,
                            amount: am,
                            temp: tp,
                            links: vec![],
                            member: None,
                            synced: am,
                        },
                        arr(bx.get("links")),
                        bx.get("segment").and_then(|x| x.as_i64()),
                    ));
                }
                let burner = e.get("burner").map(|bu| Burner {
                    fuel: inv(sg, bu.get("fuel")),
                    burnt: inv(sg, bu.get("burnt")),
                    remaining: f(bu, "remaining"),
                    burning: bu.get("burning").and_then(|x| x.as_str()).map(|n| sg.item(n)),
                    effectivity: fo(bu, "effectivity").unwrap_or(1.0),
                    usage: fo(e, "energy_usage").unwrap_or(0.0) * (1.0 + f(e, "consumption")).max(0.2),
                    slots: 1,
                    cats: bu
                        .get("categories")
                        .and_then(|x| x.as_array())
                        .map(|a| a.iter().filter_map(|c| c.as_str().map(|x| x.to_string())).collect())
                        .unwrap_or_default(),
                });
                let mut in_craft = vec![];
                let progress = f(e, "progress");
                let mut input = inv(sg, e.get("input"));
                let _ = &mut input;
                if progress > 0.0 {
                    if let Some(ri) = recipe {
                        for ing in w.recipes[ri].ingredients.iter() {
                            in_craft.push((ing.sig, if ing.fluid { ing.amount.round() } else { ing.amount } as i64));
                        }
                    }
                }
                let flow = e.get("flow");
                let mi = w.machines.len();
                machine_of.insert(id, mi);
                let mut target = false;
                if let Some(fl) = flow {
                    target = b(fl, "target");
                }
                w.machines.push(Machine {
                    id,
                    name: name.to_string(),
                    recipe,
                    speed: fo(e, "speed").unwrap_or(1.0),
                    prod: f(e, "productivity"),
                    input,
                    output: inv(sg, e.get("output")),
                    boxes: boxes.iter().map(|x| x.0.clone()).collect(),
                    burner,
                    progress,
                    crafting: progress > 0.0,
                    in_craft,
                    bonus: f(e, "bonus_progress"),
                    finished: f(e, "finished") as u64,
                    last_craft: 0,
                    pulses: 0,
                    enable: if b(&c, "enable") { cond(sg, c.get("condition")) } else { None },
                    disabled_by_script: b(e, "disabled_by_script"),
                    disabled_cb: false,
                    conn,
                    read_contents: b(&c, "read_contents"),
                    include_in_crafting: b(&c, "in_crafting"),
                    working_sig: if b(&c, "read_working") {
                        c.get("working_signal").and_then(sig_key).map(|k| sg.id(&k))
                    } else {
                        None
                    },
                    finished_sig: if b(&c, "read_finished") {
                        c.get("finished_signal").and_then(sig_key).map(|k| sg.id(&k))
                    } else {
                        None
                    },
                    // (the game's status at the export: right after the build nothing works yet, "no power" for most;
                    // a machine read as working at its cell's first run is no machine short of anything, and the
                    // cell, finding no reason to run it, switched it off for good: logistic's chains of primed
                    // machines slept 15 s and more where the game's started at once)
                    status: match e.get("status").and_then(|x| x.as_u64()) {
                        Some(1) => Status::Working,
                        Some(61) => Status::Disabled,
                        _ => Status::NoIngredients,
                    },
                    status_ticks: [0.0; 8],
                    is_furnace: t == "furnace",
                    bbox: {
                        let a = arr(e.get("bbox"));
                        let g = |i: usize| a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0);
                        [g(0), g(1), g(2), g(3)]
                    },
                    pos: pos(e),
                    measured_crafts: 0,
                    plan_crafts: flow.and_then(|x| fo(x, "crafts")),
                    target,
                    place_result: {
                        let v = arr(e.get("place_result"));
                        v.iter().any(|x| x.as_f64().map(|y| y != 0.0).unwrap_or(false))
                    },
                });
                w.machine_box_links.push(boxes.into_iter().map(|x| (x.1, x.2)).collect());
                w.plan_recipe.push(e.get("plan_recipe").and_then(|x| x.as_str()).map(|x| x.to_string()));
            }
            "inserter" => {
                let c = ctl.cloned().unwrap_or(Value::Null);
                let rot = fo(e, "rotation").unwrap_or(0.02).max(1e-4);
                let filters: Vec<Sig> =
                    arr(e.get("filters")).iter().filter_map(|x| x.as_str()).map(|n| sg.item(n)).collect();
                let hand = e.get("hand").and_then(|h| {
                    let n = h.get("name")?.as_str()?;
                    Some((sg.item(n), f(h, "count") as i64))
                });
                w.inserters.push(Inserter {
                    id,
                    pickup: Target::None,
                    drop: Target::None,
                    stack: fo(e, "stack").unwrap_or(1.0).max(1.0) as i64,
                    half: 0.5 / rot,
                    filters,
                    use_filters: b(e, "use_filters"),
                    blacklist: s(e, "filter_mode") == "blacklist",
                    enable: if b(&c, "enable") { cond(sg, c.get("condition")) } else { None },
                    disabled_by_script: b(e, "disabled_by_script"),
                    disabled_cb: false,
                    set_filters: b(&c, "set_filters"),
                    conn,
                    read_hand: b(&c, "read_hand"),
                    hand_pulse: c.get("hand_mode").and_then(whole).unwrap_or(0) == 0,
                    phase: if hand.is_some() { InsPhase::Drop } else { InsPhase::Ready },
                    hand,
                    pos: pos(e),
                    drop_pos: pair(e.get("drop_pos")),
                    pickup_pos: pair(e.get("pickup_pos")),
                    drop_lane: 0,
                    picked: 0,
                    pulse_now: None,
                    bulk: name.contains("bulk") || name.contains("stack-inserter"),
                    drop_credit: 0.0,
                    t_ready: 0.0,
                    t_swing: 0.0,
                    t_drop: 0.0,
                    t_off: 0.0,
                });
                w.ins_targets.push((e.get("pickup").and_then(|x| x.as_u64()), e.get("drop").and_then(|x| x.as_u64())));
            }
            "transport-belt" | "underground-belt" | "linked-belt" => {
                let c = ctl.cloned().unwrap_or(Value::Null);
                belt_of.insert(id, w.belts.ents.len());
                w.belts.ents.push(BeltEnt {
                    id,
                    kind: t.to_string(),
                    pos: pos(e),
                    dir: e.get("dir").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                    speed: fo(e, "belt_speed").unwrap_or(0.03125) as f32,
                    lanes: [None, None],
                    enable: if b(&c, "enable") { cond(sg, c.get("condition")) } else { None },
                    conn,
                    stopped: false,
                    read: if b(&c, "read_contents") {
                        // (A model built from a layout writes 2.0: the game's export writes 2.)
                        c.get("read_mode").and_then(whole).map(|x| x as u32)
                    } else {
                        None
                    },
                    line: 0,
                    disabled_by_script: b(e, "disabled_by_script"),
                    net: 0,
                    up: None,
                });
            }
            "splitter" => {
                splitter_of.insert(id, w.belts.splitters.len());
                let sp = e.get("splitter").cloned().unwrap_or(Value::Null);
                let side = |k: &str| -> Option<usize> {
                    match s(&sp, k) {
                        "left" => Some(0),
                        "right" => Some(1),
                        _ => None,
                    }
                };
                let filter = sp.get("filter").and_then(|x| x.as_str()).map(|n| sg.item(n));
                w.belts.splitters.push(Splitter {
                    id,
                    outs: [[None; 2]; 2],
                    toggle: [0, 0],
                    out_priority: side("output"),
                    filter,
                });
            }
            "loader" | "loader-1x1" => {
                loader_of.insert(id, w.belts.loaders.len());
                w.belts.loaders.push(Loader {
                    id,
                    input: s(e, "loader_type") == "input",
                    container: None,
                    out_paths: [None, None],
                    disabled_by_script: b(e, "disabled_by_script"),
                    speed: fo(e, "belt_speed").unwrap_or(0.0625) as f32,
                    credit: 0.0,
                    belt: 0,
                });
            }
            "container" | "infinity-container" | "logistic-container" => {
                cont_of.insert(id, w.containers.len());
                w.containers.push(Container {
                    id,
                    name: name.to_string(),
                    inv: inv(sg, e.get("contents")),
                    slots: f(e, "slots").max(1.0) as usize,
                    infinite: t == "infinity-container",
                    conn,
                    pos: pos(e),
                });
            }
            "constant-combinator" | "decider-combinator" | "arithmetic-combinator" => {
                let c = ctl.cloned().unwrap_or(Value::Null);
                let kind = if name == "flow-combinator" {
                    CombKind::Flow
                } else if name == "flow-combinator-output" {
                    CombKind::FlowOutput
                } else if t == "constant-combinator" {
                    let mut v = vec![];
                    for x in arr(c.get("signals")) {
                        if let Some(k) = x.get("signal").and_then(sig_key) {
                            v.push((sg.id(&k), f(&x, "count") as i64));
                        }
                    }
                    CombKind::Constant(v)
                } else if t == "decider-combinator" {
                    let p = c.get("parameters").cloned().unwrap_or(Value::Null);
                    let mut conds = vec![];
                    for (i, q) in arr(p.get("conditions")).iter().enumerate() {
                        let nets = |k: &str| -> (bool, bool) {
                            match q.get(k) {
                                Some(n) if n.is_object() => (b(n, "red"), b(n, "green")),
                                _ => (true, true),
                            }
                        };
                        let (fr, fg) = nets("first_nets");
                        let (sr, sgn) = nets("second_nets");
                        conds.push(DCond {
                            first: sigref(sg, q.get("first")),
                            second: sigref(sg, q.get("second")),
                            constant: f(q, "constant") as i64,
                            cmp: Cmp::parse(s(q, "comparator")),
                            and: i > 0 && s(q, "compare_type") == "and",
                            first_red: fr,
                            first_green: fg,
                            second_red: sr,
                            second_green: sgn,
                        });
                    }
                    let mut outs = vec![];
                    for o in arr(p.get("outputs")) {
                        let (r, g) = match o.get("nets") {
                            Some(n) if n.is_object() => (b(n, "red"), b(n, "green")),
                            _ => (true, true),
                        };
                        outs.push(DOut {
                            sig: sigref(sg, o.get("signal")),
                            copy: b(&o, "copy"),
                            constant: fo(&o, "constant").unwrap_or(1.0) as i64,
                            red: r,
                            green: g,
                        });
                    }
                    CombKind::Decider { conds, outputs: outs }
                } else {
                    CombKind::Arithmetic
                };
                let ci = w.combinators.len();
                if let CombKind::Flow = kind {
                    w.cells.push(Cell {
                        comb: ci,
                        unit: id,
                        cfg: e.get("flow_cfg").cloned().unwrap_or(Value::Null),
                        mem: e.get("flow_mem").cloned().unwrap_or(Value::Null),
                        count: e.get("flow_count").cloned().unwrap_or(Value::Null),
                        last: e.get("flow_out").cloned().unwrap_or(Value::Null),
                    });
                }
                w.combinators.push(Combinator {
                    id,
                    kind,
                    conn,
                    out_red: HashMap::default(),
                    out_green: HashMap::default(),
                    pos: pos(e),
                });
            }
            "valve" => {
                // (its box is in its input segment; it links on to what it overflows into)
                let bx = arr(e.get("boxes"));
                if let Some(b0) = bx.first() {
                    let own = b0.get("segment").and_then(|x| x.as_i64());
                    let mut to: Option<(u64, usize, Option<i64>)> = None;
                    for l in arr(b0.get("links")) {
                        if s(&l, "flow") == "output" {
                            to = Some((
                                l.get("entity").and_then(|x| x.as_u64()).unwrap_or(0),
                                f(&l, "box").max(1.0) as usize - 1,
                                l.get("segment").and_then(|x| x.as_i64()),
                            ));
                        }
                    }
                    let thr = e.get("valve").map(|v| f(v, "threshold")).unwrap_or(0.8);
                    w.valve_raw.push((own, to, thr));
                }
            }
            "infinity-pipe" => {
                let bx = arr(e.get("boxes"));
                if let (Some(b0), Some(inf)) = (bx.first(), e.get("infinity")) {
                    if let Some(seg) = b0.get("segment").and_then(|x| x.as_i64()) {
                        let mode = s(inf, "mode");
                        let fid = sg.fluid(s(inf, "name"));
                        let pct = fo(inf, "percentage").unwrap_or(1.0);
                        if mode == "at-least" || (mode == "exactly" && pct > 0.0) {
                            w.seg_sources.push((seg, fid, pct, fo(inf, "temperature").unwrap_or(15.0)));
                        } else if mode == "at-most" && pct > 0.0 {
                            w.seg_at_most.push((seg, pct));
                        } else {
                            w.seg_drains.push(seg);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Fluid segments.
    let mut seg_ix: HashMap<i64, usize> = HashMap::default();
    let mut segs: Vec<i64> = seg_cap.keys().cloned().collect();
    segs.sort();
    for sid in segs {
        seg_ix.insert(sid, w.segments.len());
        let (fl, am, tp) = seg_amount.get(&sid).cloned().unwrap_or((None, 0.0, 15.0));
        w.segments.push(Segment {
            id: sid,
            fluid: fl,
            amount: am,
            cap: seg_cap[&sid],
            temp: tp,
            source: None,
            at_most: None,
        });
    }
    for (seg, fid, pct, tp) in w.seg_sources.clone() {
        if let Some(&i) = seg_ix.get(&seg) {
            w.segments[i].source = Some((fid, pct, tp));
        }
    }
    for (seg, pct) in w.seg_at_most.clone() {
        if let Some(&i) = seg_ix.get(&seg) {
            w.segments[i].at_most = Some(pct);
        }
    }
    let drains: Vec<usize> = w.seg_drains.iter().filter_map(|s| seg_ix.get(s).cloned()).collect();
    w.drain_segments = drains;
    // Machine boxes' links.
    let links = std::mem::take(&mut w.machine_box_links);
    for (mi, boxes) in links.iter().enumerate() {
        for (bi, (ls, own)) in boxes.iter().enumerate() {
            let mut out = vec![];
            let mut member = None;
            if let Some(o) = own {
                if let Some(&si) = seg_ix.get(o) {
                    member = Some(si);
                }
            }
            for l in ls {
                // (a box connected through a valve or a pump gets what the valve passes, not the segment behind it:
                // Py's vents behind overflow valves drained their segments whole)
                let via = l
                    .get("entity")
                    .and_then(|x| x.as_u64())
                    .and_then(|eid| by_id.get(&eid))
                    .map(|e| s(e, "type").to_string())
                    .unwrap_or_default();
                if via == "valve" || via == "pump" {
                    continue;
                }
                if let Some(sid) = l.get("segment").and_then(|x| x.as_i64()) {
                    if let Some(&si) = seg_ix.get(&sid) {
                        if member != Some(si) && !out.iter().any(|x| matches!(x, FLink::Segment(y) if *y == si)) {
                            out.push(FLink::Segment(si));
                        }
                    }
                } else if let Some(eid) = l.get("entity").and_then(|x| x.as_u64()) {
                    if let Some(&tm) = machine_of.get(&eid) {
                        out.push(FLink::Box(tm, f(l, "box").max(1.0) as usize - 1));
                    }
                }
            }
            w.machines[mi].boxes[bi].links = out;
            w.machines[mi].boxes[bi].member = member;
        }
    }
    for (own, to, thr) in w.valve_raw.clone() {
        let from = own.and_then(|o| seg_ix.get(&o).cloned()).map(FLink::Segment);
        let to = to.and_then(|(eid, bi, sid)| {
            if let Some(si) = sid.and_then(|x| seg_ix.get(&x).cloned()) {
                return Some(FLink::Segment(si));
            }
            machine_of.get(&eid).map(|&m| FLink::Box(m, bi))
        });
        if let (Some(a), Some(z)) = (from, to) {
            w.valves.push(Valve { from: a, to: z, threshold: thr });
        }
    }
    // Machines that void what they take (Py's sinkhole, exhaust): a furnace with no recipe and one input box.
    for (mi, m) in w.machines.iter().enumerate() {
        if m.recipe.is_none() && (m.name.contains("sinkhole") || m.name.contains("vent") || m.name.contains("exhaust"))
        {
            w.voids.push(mi);
        }
    }

    // Belts: lanes, joined into paths.
    build_belts(&mut w, &ents, &by_id, &belt_of, &splitter_of, &loader_of, &cont_of);

    // Inserters' targets and drop lanes.
    let tg = std::mem::take(&mut w.ins_targets);
    for (ii, (pk, dr)) in tg.iter().enumerate() {
        // (An inserter at a splitter: the model's splitter has no tile of its own, so its half under the inserter's
        // hand is the belt that feeds that half (a pickup: items wait there for the splitter) or the belt it feeds
        // (a drop). Chemical science's stainless smelter took fecr alloy from a splitter at a belt's end and in the
        // model never got any.)
        let at_splitter = |sid: u64, hand: (f64, f64), pickup: bool| -> Target {
            let e = match by_id.get(&sid) {
                Some(e) => e,
                None => return Target::None,
            };
            let d = dir_vec(e.get("dir").and_then(|x| x.as_u64()).unwrap_or(0) as u32);
            let c = pos(e);
            let side_of = |p: (f64, f64)| (d.0 * (p.1 - c.1) - d.1 * (p.0 - c.0)) < 0.0;
            let want = side_of(hand);
            let firsts = if pickup { ["inputs", "outputs"] } else { ["outputs", "inputs"] };
            let mut any = None;
            for key in firsts.iter() {
                for o in arr(e.get(*key)).iter().filter_map(|x| x.as_u64()) {
                    if let Some(&ob) = belt_of.get(&o) {
                        if side_of(w.belts.ents[ob].pos) == want {
                            return Target::Belt(ob);
                        }
                        any.get_or_insert(ob);
                    }
                }
                if let Some(ob) = any {
                    return Target::Belt(ob);
                }
            }
            Target::None
        };
        let (pp, dp) = (w.inserters[ii].pickup_pos, w.inserters[ii].drop_pos);
        let res = |id: Option<u64>, hand: (f64, f64), pickup: bool| -> Target {
            match id {
                Some(i) if machine_of.contains_key(&i) => Target::Machine(machine_of[&i]),
                Some(i) if belt_of.contains_key(&i) => Target::Belt(belt_of[&i]),
                Some(i) if cont_of.contains_key(&i) => Target::Container(cont_of[&i]),
                Some(i) if splitter_of.contains_key(&i) => at_splitter(i, hand, pickup),
                _ => Target::None,
            }
        };
        w.inserters[ii].pickup = res(*pk, pp, true);
        w.inserters[ii].drop = res(*dr, dp, false);
        for (k, t, tid) in [("pickup", &w.inserters[ii].pickup, pk), ("drop", &w.inserters[ii].drop, dr)] {
            if *t == Target::None {
                let what = tid
                    .and_then(|i| by_id.get(&i))
                    .map(|e| format!("{} {}", s(e, "type"), s(e, "name")))
                    .unwrap_or_else(|| "nothing there".into());
                let iid = w.inserters[ii].id;
                w.unresolved.push((iid, format!("inserter {}: {}", k, what)));
            }
        }
        if let Target::Belt(bi) = w.inserters[ii].drop {
            let be = &w.belts.ents[bi];
            let d = dir_vec(be.dir);
            let r = (w.inserters[ii].pos.0 - be.pos.0, w.inserters[ii].pos.1 - be.pos.1);
            let cross = d.0 * r.1 - d.1 * r.0;
            // (an inserter drops onto the far lane: on the belt's left side, the right lane)
            w.inserters[ii].drop_lane = if cross < 0.0 { 1 } else { 0 };
        }
    }
    // Sources and sinks the check keeps (infinity chests at the ports).
    for sv in arr(m.get("sources")) {
        if let Some(c) = sv.get("chest").and_then(|x| x.as_u64()).and_then(|i| cont_of.get(&i).cloned()) {
            let mut keep = vec![];
            for k in arr(sv.get("keep")) {
                keep.push((sg_item(&mut w.sig, s(&k, "name")), f(&k, "count") as i64));
            }
            // (the check clears the infinity chest's filters and tops it up to 50 of each kept item every tick: a
            // plain chest refilled by the script, which is what counts what it gave)
            w.containers[c].infinite = false;
            w.sources.push(Source { chest: c, keep, rate: fo(&sv, "rate") });
        }
    }
    for sv in arr(m.get("sinks")) {
        if let Some(c) = sv.get("chest").and_then(|x| x.as_u64()).and_then(|i| cont_of.get(&i).cloned()) {
            let gate = sv.get("gate").and_then(|x| x.as_u64());
            w.sinks.push(SinkRec {
                chest: c,
                loader: gate.and_then(|g| loader_of.get(&g).cloned()),
                gate_inserter: gate.and_then(|g| w.inserters.iter().position(|i| i.id == g)),
                overflow: b(&sv, "overflow"),
                mixed: b(&sv, "mixed"),
                local: b(&sv, "local"),
                target: b(&sv, "target"),
                taken: Inv::default(),
                taken_measure: Inv::default(),
                belt: sv.get("belt").and_then(|x| x.as_u64()).and_then(|i| belt_of.get(&i).cloned()),
            });
        }
    }
    // The check's belt networks: belts joined through their outputs, undergrounds and splitters.
    {
        let mut parent: HashMap<u64, u64> = HashMap::default();
        fn find(p: &mut HashMap<u64, u64>, x: u64) -> u64 {
            let mut r = x;
            while let Some(&q) = p.get(&r) {
                if q == r {
                    break;
                }
                r = q;
            }
            let mut y = x;
            while let Some(&q) = p.get(&y) {
                if q == r {
                    break;
                }
                p.insert(y, r);
                y = q;
            }
            r
        }
        for e in ents.iter() {
            let t = s(e, "type");
            if matches!(t, "transport-belt" | "underground-belt" | "splitter" | "loader" | "loader-1x1" | "linked-belt")
            {
                let id = e.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
                parent.entry(id).or_insert(id);
            }
        }
        for e in ents.iter() {
            let id = e.get("id").and_then(|x| x.as_u64()).unwrap_or(0);
            if !parent.contains_key(&id) {
                continue;
            }
            let mut others: Vec<u64> = arr(e.get("outputs")).iter().filter_map(|x| x.as_u64()).collect();
            if let Some(p) = e.get("ug_pair").and_then(|x| x.as_u64()) {
                others.push(p);
            }
            for o in others {
                if parent.contains_key(&o) {
                    let a = find(&mut parent, id);
                    let z = find(&mut parent, o);
                    if a != z {
                        parent.insert(a, z);
                    }
                }
            }
        }
        for bi in 0..w.belts.ents.len() {
            let id = w.belts.ents[bi].id;
            w.belts.ents[bi].net = find(&mut parent, id) as usize;
            // the belt feeding it: its first input, or an underground exit's entrance
            let e = by_id[&id];
            let up =
                arr(e.get("inputs")).iter().filter_map(|x| x.as_u64()).find_map(|i| belt_of.get(&i).cloned()).or_else(
                    || {
                        if s(e, "ug") == "output" {
                            e.get("ug_pair").and_then(|x| x.as_u64()).and_then(|p| belt_of.get(&p).cloned())
                        } else {
                            None
                        }
                    },
                );
            w.belts.ents[bi].up = up;
        }
    }
    // The sinks' last belts (a loader's input belt, a local sink's pickup belt).
    for k in 0..w.sinks.len() {
        if w.sinks[k].belt.is_none() {
            if let Some(l) = w.sinks[k].loader {
                let lid = w.belts.loaders[l].id;
                let e = by_id[&lid];
                w.sinks[k].belt =
                    arr(e.get("inputs")).iter().filter_map(|x| x.as_u64()).find_map(|i| belt_of.get(&i).cloned());
            } else if let Some(i) = w.sinks[k].gate_inserter {
                if let Target::Belt(b) = w.inserters[i].pickup {
                    w.sinks[k].belt = Some(b);
                }
            }
        }
    }
    // The check's overflow items, target rates and budget.
    for x in arr(w.params.get("overflow")) {
        if let Some(n) = x.as_str() {
            let id = w.sig.item(n);
            w.overflow.push(id);
        }
    }
    if let Some(Value::Object(o)) = w.params.get("sink_rates").cloned() {
        for (k, v) in o.iter() {
            let id = w.sig.item(k);
            w.sink_rates.insert(id, v.as_f64().unwrap_or(0.0));
        }
    }
    if let Some(Value::Object(o)) = m.get("budget") {
        for (k, v) in o.iter() {
            let id = w.sig.item(k);
            w.budget.insert(id, v.as_f64().unwrap_or(0.0));
        }
    }
    // The belt networks each machine's inserters drop onto.
    for ii in 0..w.inserters.len() {
        if let (Target::Machine(mi), Target::Belt(bi)) = (w.inserters[ii].pickup.clone(), w.inserters[ii].drop.clone())
        {
            let net = w.belts.ents[bi].net;
            let v = w.drops.entry(mi).or_default();
            if !v.contains(&net) {
                v.push(net);
            }
        }
    }
    // Relief: the exits' chests, the machines whose items their exits take, what the script leaves alone.
    for x in arr(m.get("rx_chests")) {
        if let Some(c) = x.as_u64().and_then(|i| cont_of.get(&i).cloned()) {
            w.rx_chests.push(c);
        }
    }
    for x in arr(m.get("rx_done")) {
        if let Some(mi) = x.as_u64().and_then(|i| machine_of.get(&i).cloned()) {
            w.rx_done.insert(mi);
        }
    }
    if let Some(Value::Object(o)) = w.params.get("void_except").cloned() {
        for (k, _) in o.iter() {
            let id = w.sig.item(k);
            w.void_except.push(id);
        }
    }
    for x in arr(w.params.get("void_except")) {
        if let Some(n) = x.as_str() {
            let id = w.sig.item(n);
            w.void_except.push(id);
        }
    }
    // Loop starters and the carrier kit.
    for x in arr(m.get("primes")) {
        if let Some(mi) = x.get("machine").and_then(|v| v.as_u64()).and_then(|i| machine_of.get(&i).cloned()) {
            let given = inv(&mut w.sig, x.get("given"));
            w.primes.push(Prime { machine: mi, pf0: f(&x, "pf0") as u64, topups: f(&x, "topups") as u32, given });
        }
    }
    for x in arr(w.params.get("seeds")) {
        if let Some(n) = x.as_str() {
            let id = w.sig.item(n);
            let fid = w.sig.fluid(n);
            w.seeds.push(id);
            w.seeds.push(fid);
        }
    }
    for x in arr(w.params.get("seed_carriers")) {
        if let Some(n) = x.as_str() {
            let id = w.sig.item(n);
            w.seed_carriers.push(id);
        }
    }
    if let Some(Value::Object(o)) = w.params.get("seed_rates").cloned() {
        for (rn, items) in o.iter() {
            if let Value::Object(it) = items {
                for (k, v) in it.iter() {
                    let id = w.sig.item(k);
                    w.seed_rates.insert((rn.clone(), id), v.as_f64().unwrap_or(0.0));
                }
            }
        }
    }
    if let Some(Value::Object(o)) = w.params.get("seed_temps").cloned() {
        for (k, v) in o.iter() {
            let id = w.sig.fluid(k);
            // (a list: "steam#150" and "steam#250" in the plan give [150, 250])
            let ts: Vec<f64> = match v {
                Value::Array(a) => a.iter().filter_map(|x| x.as_f64()).collect(),
                x => x.as_f64().into_iter().collect(),
            };
            w.seed_temps.insert(id, ts);
        }
    }
    for x in arr(m.get("carrier_base")) {
        if let Some(n) = x.as_str() {
            let id = w.sig.item(n);
            w.carrier_base.push(id);
        }
    }
    if let Some(Value::Object(o)) = w.params.get("demand_of").cloned() {
        for (rn, items) in o.iter() {
            if let Value::Object(it) = items {
                for (k, v) in it.iter() {
                    let id = w.sig.item(k);
                    w.demand_of.insert((rn.clone(), id), v.as_f64().unwrap_or(0.0));
                }
            }
        }
    }
    if let Some(Value::Object(o)) = m.get("fluids") {
        for (k, v) in o.iter() {
            if let Some(t) = v.get("default").and_then(|x| x.as_f64()) {
                let id = w.sig.fluid(k);
                w.fluid_default.insert(id, t);
            }
        }
    }
    w.t0 = f(m, "t0") as u64;
    w.warm_end = w.t0 + f(m, "warmup") as u64;
    w.seed_stop = (fo(&w.params, "seed_stop").unwrap_or(0.0) * 60.0) as u64;
    // (the check's seed_through: starters while measuring too; with no seed_stop, all along)
    if w.params.get("seed_through").and_then(|v| v.as_bool()) == Some(true) {
        w.seed_through = true;
        if fo(&w.params, "seed_stop").is_none() {
            w.seed_stop = u64::MAX / 4;
        }
    }
    let _ = HashSet::<u64>::default();
    w
}

fn sg_item(sg: &mut Signals, n: &str) -> Sig {
    sg.item(n)
}

/// Lanes per belt entity, joined into paths; splitters and loaders wired in; the processing order.
fn build_belts(
    w: &mut World,
    ents: &[Value],
    by_id: &HashMap<u64, &Value>,
    belt_of: &HashMap<u64, usize>,
    splitter_of: &HashMap<u64, usize>,
    loader_of: &HashMap<u64, usize>,
    cont_of: &HashMap<u64, usize>,
) {
    let n = w.belts.ents.len();
    // lane lengths, initial items
    let mut lane_len = vec![[1.0f32; 2]; n];
    let mut lane_items: Vec<[Vec<(Sig, f32)>; 2]> = vec![[vec![], vec![]]; n];
    for (bi, be) in w.belts.ents.clone().iter().enumerate() {
        let e = by_id[&be.id];
        let ls = arr(e.get("lanes"));
        let ll = |i: usize| -> f32 {
            ls.get(i).map(|l| f(l, "length") as f32).filter(|x| *x > 0.0).unwrap_or(if i < 2 { 1.0 } else { 0.0 })
        };
        let ug = e.get("ug").and_then(|x| x.as_str()).unwrap_or("");
        for lane in 0..2 {
            let mut len = ll(lane);
            let mut items = vec![];
            for it in arr(ls.get(lane).and_then(|l| l.get("items"))) {
                let a = arr(Some(&it));
                let name = a.first().and_then(|x| x.as_str()).unwrap_or("");
                let cnt = a.get(1).and_then(|x| x.as_f64()).unwrap_or(1.0) as i64;
                let p = a.get(2).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                let sid = w.sig.item(name);
                for _ in 0..cnt.max(1) {
                    items.push((sid, p));
                }
            }
            if be.kind == "underground-belt" {
                // (an entrance's hidden lines carry its tunnel; an exit's its own tile)
                let hidden = ll(lane + 2);
                if ug == "input" {
                    for it in arr(ls.get(lane + 2).and_then(|l| l.get("items"))) {
                        let a = arr(Some(&it));
                        let name = a.first().and_then(|x| x.as_str()).unwrap_or("");
                        let p = a.get(2).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32;
                        let sid = w.sig.item(name);
                        items.push((sid, len + p));
                    }
                    len += hidden;
                } else {
                    len = len.max(0.5) + 0.0;
                }
            }
            lane_len[bi][lane] = len.max(0.1);
            lane_items[bi][lane] = items;
        }
    }
    // successors: (belt, lane) -> Exit-like target
    #[derive(Clone, Debug)]
    enum Succ {
        None,
        Lane(usize, usize),  // continuation into (belt, lane)
        Side(usize, usize),  // side-load into (belt, lane) mid-tile
        Split(usize, usize), // splitter, lane
        Sink(usize),         // loader
    }
    let mut succ = vec![[Succ::None, Succ::None]; n];
    let mut preds = vec![[0usize; 2]; n];
    let dirs: Vec<u32> = w.belts.ents.iter().map(|b| b.dir).collect();
    for bi in 0..n {
        let be = w.belts.ents[bi].clone();
        let e = by_id[&be.id];
        let outs: Vec<u64> = arr(e.get("outputs")).iter().filter_map(|x| x.as_u64()).collect();
        let ug = e.get("ug").and_then(|x| x.as_str()).unwrap_or("");
        if be.kind == "underground-belt" && ug == "input" {
            if let Some(p) = e.get("ug_pair").and_then(|x| x.as_u64()).and_then(|p| belt_of.get(&p).cloned()) {
                for lane in 0..2 {
                    succ[bi][lane] = Succ::Lane(p, lane);
                }
                continue;
            }
        }
        for o in outs {
            if let Some(&ob) = belt_of.get(&o) {
                let od = dirs[ob];
                let oe = by_id[&w.belts.ents[ob].id];
                let o_inputs: Vec<u64> = arr(oe.get("inputs")).iter().filter_map(|x| x.as_u64()).collect();
                let straight_feed =
                    o_inputs.iter().any(|i| *i != be.id && belt_of.get(i).map(|&x| dirs[x] == od).unwrap_or(false));
                let perpendicular = od != be.dir && (od as i64 - be.dir as i64).abs() != 8;
                // A belt fed from the side is a curve only when that is its one feeder: fed from both sides (and
                // from nowhere behind) it stays straight and both side-load, each onto the lane on its side. (Taken
                // as two curves, both fed the same two lanes, and a smelting column's ore, full on both lanes, kept
                // its coal out: tests/belts.rs.)
                let other_side = o_inputs.iter().any(|i| {
                    *i != be.id
                        && belt_of.get(i).is_some_and(|&x| dirs[x] != od && (dirs[x] as i64 - od as i64).abs() != 8)
                });
                if perpendicular && (straight_feed || other_side || w.belts.ents[ob].kind != "transport-belt") {
                    // side-load: both lanes onto the target's near lane
                    let d = dir_vec(od);
                    let tp = w.belts.ents[ob].pos;
                    let r = (be.pos.0 - tp.0, be.pos.1 - tp.1);
                    let cross = d.0 * r.1 - d.1 * r.0;
                    let near = if cross < 0.0 { 0 } else { 1 };
                    for lane in 0..2 {
                        succ[bi][lane] = Succ::Side(ob, near);
                    }
                } else {
                    for lane in 0..2 {
                        succ[bi][lane] = Succ::Lane(ob, lane);
                    }
                }
            } else if let Some(&si) = splitter_of.get(&o) {
                for lane in 0..2 {
                    succ[bi][lane] = Succ::Split(si, lane);
                }
            } else if let Some(&li) = loader_of.get(&o) {
                if w.belts.loaders[li].input {
                    for lane in 0..2 {
                        succ[bi][lane] = Succ::Sink(li);
                    }
                }
            }
        }
        for lane in 0..2 {
            if let Succ::Lane(t, tl) = succ[bi][lane] {
                preds[t][tl] += 1;
            }
        }
    }
    let gate: Vec<bool> = w.belts.ents.iter().map(|b| b.enable.is_some()).collect();
    // paths
    let mut path_of = vec![[usize::MAX; 2]; n];
    let mut offset = vec![[0f32; 2]; n];
    let mut starts: Vec<(usize, usize)> = vec![];
    // (a lane starts a path unless exactly one lane leads into it; a gate starts a path, and so does what follows
    // a gate, below)
    for bi in 0..n {
        for lane in 0..2 {
            if preds[bi][lane] != 1 || gate[bi] {
                starts.push((bi, lane));
            }
        }
    }
    // predecessors that are gates make their successors starts too
    for bi in 0..n {
        if gate[bi] {
            for lane in 0..2 {
                if let Succ::Lane(t, tl) = succ[bi][lane] {
                    starts.push((t, tl));
                }
            }
        }
    }
    let mk_path = |w: &mut World, path_of: &mut Vec<[usize; 2]>, offset: &mut Vec<[f32; 2]>, bi: usize, lane: usize| {
        if path_of[bi][lane] != usize::MAX {
            return;
        }
        let pi = w.belts.paths.len();
        let mut len = 0f32;
        let mut cur = (bi, lane);
        let speed = w.belts.ents[bi].speed;
        let is_gate = gate[bi];
        let mut items: Vec<(Sig, f32)> = vec![];
        loop {
            path_of[cur.0][cur.1] = pi;
            offset[cur.0][cur.1] = len;
            for &(s, p) in lane_items[cur.0][cur.1].iter() {
                items.push((s, len + p));
            }
            len += lane_len[cur.0][cur.1];
            if is_gate {
                break;
            }
            match succ[cur.0][cur.1] {
                Succ::Lane(t, tl)
                    if preds[t][tl] == 1 && !gate[t] && path_of[t][tl] == usize::MAX && !(t == bi && tl == lane) =>
                {
                    cur = (t, tl);
                }
                _ => break,
            }
        }
        items.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
        w.belts.paths.push(Path {
            items: items.into_iter().collect(),
            len,
            speed,
            exit: Exit::None,
            gate: if is_gate { Some(bi) } else { None },
            moving: true,
        });
        w.belts.path_last.push(cur);
    };
    starts.sort();
    starts.dedup();
    for &(bi, lane) in starts.iter() {
        mk_path(w, &mut path_of, &mut offset, bi, lane);
    }
    for bi in 0..n {
        for lane in 0..2 {
            mk_path(w, &mut path_of, &mut offset, bi, lane);
        }
    }
    for bi in 0..n {
        for lane in 0..2 {
            let p = path_of[bi][lane];
            w.belts.ents[bi].lanes[lane] = Some((p, offset[bi][lane], lane_len[bi][lane]));
        }
    }
    // exits
    for pi in 0..w.belts.paths.len() {
        let (lb, ll) = w.belts.path_last[pi];
        w.belts.paths[pi].exit = match succ[lb][ll] {
            Succ::None => Exit::None,
            Succ::Lane(t, tl) => Exit::Path(path_of[t][tl], offset[t][tl]),
            Succ::Side(t, tl) => Exit::Path(path_of[t][tl], offset[t][tl] + lane_len[t][tl] * 0.5),
            Succ::Split(s, lane) => Exit::Split(s, lane),
            Succ::Sink(l) => Exit::Sink(l),
        };
        // (a continuation into the middle of a path is a side-load's entry; at 0 a plain one)
    }
    // splitters' outputs: the belts in front, by side
    for (si, sp) in w.belts.splitters.clone().iter().enumerate() {
        let e = by_id[&sp.id];
        let d = dir_vec(e.get("dir").and_then(|x| x.as_u64()).unwrap_or(0) as u32);
        let c = pos(e);
        for o in arr(e.get("outputs")).iter().filter_map(|x| x.as_u64()) {
            if let Some(&ob) = belt_of.get(&o) {
                let r = (w.belts.ents[ob].pos.0 - c.0, w.belts.ents[ob].pos.1 - c.1);
                let cross = d.0 * r.1 - d.1 * r.0;
                let side = if cross < 0.0 { 0 } else { 1 };
                for lane in 0..2 {
                    w.belts.splitters[si].outs[side][lane] = Some(path_of[ob][lane]);
                }
            } else if let Some(&nsi) = splitter_of.get(&o) {
                // (A splitter straight into another splitter: a path of one tile per lane, into the next one. Without
                // it that side had no output, everything went the other way, and when that side was full nothing
                // passed: py3's equipment chassis at the end of a tin plate line behind two such splitters, empty,
                // while 8,000 tin plates queued on the other branches.)
                let ne = by_id[&o];
                let r = (pos(ne).0 - c.0, pos(ne).1 - c.1);
                let cross = d.0 * r.1 - d.1 * r.0;
                let side = if cross < 0.0 { 0 } else { 1 };
                let speed = fo(e, "belt_speed").unwrap_or(0.0625) as f32;
                for lane in 0..2 {
                    w.belts.paths.push(crate::belts::Path {
                        items: std::collections::VecDeque::new(),
                        len: 1.0,
                        speed,
                        exit: Exit::Split(nsi, lane),
                        gate: None,
                        moving: false,
                    });
                    w.belts.splitters[si].outs[side][lane] = Some(w.belts.paths.len() - 1);
                }
            }
        }
    }
    // loaders: their chests and (output loaders) the paths they put onto
    for (li, ld) in w.belts.loaders.clone().iter().enumerate() {
        let e = by_id[&ld.id];
        w.belts.loaders[li].container =
            e.get("container").and_then(|x| x.as_u64()).and_then(|c| cont_of.get(&c).cloned());
        if w.belts.loaders[li].container.is_none() {
            // the chest at the loader's far end
            let p = pos(e);
            let mut best: Option<(usize, f64)> = None;
            for (ci, c) in w.containers.iter().enumerate() {
                let dd = (c.pos.0 - p.0).abs() + (c.pos.1 - p.1).abs();
                if dd < 1.6 && best.map(|b| dd < b.1).unwrap_or(true) {
                    best = Some((ci, dd));
                }
            }
            w.belts.loaders[li].container = best.map(|b| b.0);
        }
        if !ld.input {
            for o in arr(e.get("outputs")).iter().filter_map(|x| x.as_u64()) {
                if let Some(&ob) = belt_of.get(&o) {
                    for lane in 0..2 {
                        w.belts.loaders[li].out_paths[lane] = Some(path_of[ob][lane]);
                    }
                    w.belts.loaders[li].belt = ob;
                }
            }
        }
    }
    // order: downstream first (post-order along exits)
    let np = w.belts.paths.len();
    let mut seen = vec![false; np];
    let mut order = vec![];
    for start in 0..np {
        if seen[start] {
            continue;
        }
        let mut stack = vec![(start, false)];
        while let Some((p, done)) = stack.pop() {
            if done {
                order.push(p);
                continue;
            }
            if seen[p] {
                continue;
            }
            seen[p] = true;
            stack.push((p, true));
            let nexts: Vec<usize> = match &w.belts.paths[p].exit {
                Exit::Path(q, _) => vec![*q],
                Exit::Split(s, lane) => w.belts.splitters[*s].outs.iter().filter_map(|o| o[*lane]).collect(),
                _ => vec![],
            };
            for q in nexts {
                if !seen[q] {
                    stack.push((q, false));
                }
            }
        }
    }
    w.belts.order = order;
    // lines for "entire belt" reads: paths joined by plain continuations
    let mut parent: Vec<usize> = (0..np).collect();
    fn find(p: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while p[r] != r {
            r = p[r];
        }
        let mut y = x;
        while p[y] != r {
            let nx = p[y];
            p[y] = r;
            y = nx;
        }
        r
    }
    for pi in 0..np {
        if let Exit::Path(q, e) = w.belts.paths[pi].exit {
            if e == 0.0 {
                let a = find(&mut parent, pi);
                let b2 = find(&mut parent, q);
                parent[a] = b2;
            }
        }
    }
    for bi in 0..n {
        if let Some((p, _, _)) = w.belts.ents[bi].lanes[0] {
            w.belts.ents[bi].line = find(&mut parent, p);
        }
    }
    let _ = ents;
}

/// A whole number given as an integer or as a float ("2" or "2.0").
fn whole(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_f64().filter(|f| *f >= 0.0 && f.fract() == 0.0).map(|f| f as u64))
}
