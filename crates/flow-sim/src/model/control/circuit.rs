//! params.circuit (level L1c, mods/factorio-optimizer-verify/control.lua `start`): a flow combinator
//! (mods/flow-combinator) beside each machine, running the "flow" program on what its wires carry. Red is the
//! machine's own network: the machine reads its contents with the craft in hand, its working signal and its
//! recipe-finished pulse onto it, and it and its inserters take their enable signals from it. Green is the bus over
//! the poles: a channel signal per (item, belt network), (fluid, pipe network) and (item, machine handing it over),
//! one per item, one per overflow port. The plan per machine comes from the blueprint's flow tags (fo-check's tag.rs,
//! once tools/factory-flow/tag.py).

use super::super::check::Builder;
use super::super::game::{LuaKey, LuaMap, LuaSet};
use super::{Rb, Sig, EAST, NORTH};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// The signals a machine's cell gives its inserters, one each, in the check's order (signal-F, R and W are the
/// machine's own).
const LOCAL: [&str; 45] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D", "E", "G", "H", "I", "J", "K", "L", "M", "N",
    "O", "P", "Q", "S", "T", "U", "V", "X", "Y", "Z", "red", "green", "blue", "yellow", "pink", "cyan", "white",
    "grey", "black", "check", "info", "dot",
];

/// A key of a table the check fills with unit numbers and other keys alike (the shares' makers: machines by unit
/// number, raw inputs as "source<k>").
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Key {
    U(u64),
    S(String),
}

impl LuaKey for Key {
    fn small(&self) -> Option<u64> {
        match self {
            Key::U(n) => n.small(),
            Key::S(_) => None,
        }
    }
}

/// An ingredient as pass 1 finds its channels (user_ch).
#[derive(Clone, Debug)]
struct UserIng {
    name: String,
    fluid: bool,
    amount: f64,
    fuel: bool,
    ch: Vec<String>,
}

/// One of a product's ways out (a cell's prods[].outs[]).
#[derive(Clone, Debug, Default)]
struct OutWay {
    ch: Option<String>,
    net: Option<u64>,
    ins: Vec<String>,
    only: Option<bool>,
    exit: Option<bool>,
    port: Option<String>,
    looped: bool,
    share: Option<f64>,
    cnt: Option<String>,
    /// The inserters putting it onto this way's belt (the check's out_ents).
    ents: Vec<usize>,
}

/// An ingredient of a cell's plan (params.ings[]).
#[derive(Clone, Debug)]
struct CellIng {
    k: String,
    amt: f64,
    take: Option<f64>,
    fuel: bool,
    ch: Vec<String>,
    agg: Option<String>,
    loop_in: bool,
    loop_out: bool,
    ins: Vec<String>,
    given: bool,
}

/// A product of a cell's plan (params.prods[]).
#[derive(Clone, Debug, Default)]
struct CellProd {
    k: String,
    amt: Option<f64>,
    limit: f64,
    used: bool,
    main: bool,
    back: Option<f64>,
    outs: Vec<OutWay>,
    hands: Vec<String>,
    agg: Option<String>,
    burnt: bool,
    catalyst: bool,
    listen: bool,
    hshare: Option<f64>,
    hamt: Option<f64>,
}

/// A Lua list as the game writes it: {} when empty.
fn lua_list(v: Vec<Value>) -> Value {
    if v.is_empty() {
        Value::Object(Map::new())
    } else {
        Value::Array(v)
    }
}

fn strings(v: &[String]) -> Value {
    lua_list(v.iter().map(|s| json!(s)).collect())
}

impl CellIng {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("k".into(), json!(self.k));
        m.insert("amt".into(), json!(self.amt));
        if let Some(t) = self.take {
            m.insert("take".into(), json!(t));
        }
        if self.fuel {
            m.insert("fuel".into(), json!(true));
        }
        m.insert("ch".into(), strings(&self.ch));
        if let Some(a) = &self.agg {
            m.insert("agg".into(), json!(a));
        }
        if self.loop_in {
            m.insert("loop_in".into(), json!(true));
        }
        if self.loop_out {
            m.insert("loop_out".into(), json!(true));
        }
        m.insert("ins".into(), strings(&self.ins));
        if self.given {
            m.insert("given".into(), json!(true));
        }
        Value::Object(m)
    }
}

impl OutWay {
    fn json(&self) -> Value {
        let mut m = Map::new();
        if let Some(c) = &self.ch {
            m.insert("ch".into(), json!(c));
        }
        if let Some(n) = self.net {
            m.insert("net".into(), json!(n));
        }
        m.insert("ins".into(), strings(&self.ins));
        if let Some(b) = self.only {
            m.insert("only".into(), json!(b));
        }
        if let Some(b) = self.exit {
            m.insert("exit".into(), json!(b));
        }
        if let Some(p) = &self.port {
            m.insert("port".into(), json!(p));
        }
        if self.looped {
            m.insert("loop".into(), json!(true));
        }
        if let Some(s) = self.share {
            m.insert("share".into(), json!(s));
        }
        if let Some(c) = &self.cnt {
            m.insert("cnt".into(), json!(c));
        }
        Value::Object(m)
    }
}

impl CellProd {
    fn json(&self) -> Value {
        let mut m = Map::new();
        m.insert("k".into(), json!(self.k));
        if let Some(a) = self.amt {
            m.insert("amt".into(), json!(a));
        }
        m.insert("limit".into(), json!(self.limit));
        m.insert("used".into(), json!(self.used));
        m.insert("main".into(), json!(self.main));
        if let Some(b) = self.back {
            m.insert("back".into(), json!(b));
        }
        m.insert("outs".into(), lua_list(self.outs.iter().map(|o| o.json()).collect()));
        m.insert("hands".into(), strings(&self.hands));
        if let Some(a) = &self.agg {
            m.insert("agg".into(), json!(a));
        }
        for (k, v) in [("burnt", self.burnt), ("catalyst", self.catalyst), ("listen", self.listen)] {
            if v {
                m.insert(k.into(), json!(true));
            }
        }
        if let Some(x) = self.hshare {
            m.insert("hshare".into(), json!(x));
        }
        if let Some(x) = self.hamt {
            m.insert("hamt".into(), json!(x));
        }
        Value::Object(m)
    }
}

/// The channel signals and the per-item aggregate signals, as the check hands them out from the signal pool.
#[derive(Default)]
struct Channels {
    chan: BTreeMap<String, String>,
    aggs: BTreeMap<String, String>,
}

impl Channels {
    /// The channel of [key] ("i:iron-plate:<net>"), made where there is none and [make].
    fn channel(&mut self, rb: &mut Rb, key: &str, make: bool) -> Option<String> {
        if !self.chan.contains_key(key) && make {
            if let Some(s) = rb.new_signal() {
                self.chan.insert(key.to_string(), s.key());
            }
        }
        self.chan.get(key).cloned()
    }

    /// The aggregate signal of an item or fluid (agg_of).
    fn agg(&mut self, rb: &mut Rb, name: &str) -> Option<String> {
        if !self.aggs.contains_key(name) {
            if let Some(s) = rb.new_signal() {
                self.aggs.insert(name.to_string(), s.key());
            }
        }
        self.aggs.get(name).cloned()
    }
}

fn names_of(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(),
        Some(Value::Object(o)) => o.values().filter_map(|x| x.as_str().map(|s| s.to_string())).collect(),
        _ => vec![],
    }
}

impl Builder<'_> {
    /// The plan tag of machine [k] (m.flow, or an empty one).
    fn flow_of(&self, k: usize) -> Value {
        self.machines[k].flow.clone().unwrap_or(Value::Object(Map::new()))
    }

    /// The plan's intake per item (flow.take), in the tag's order.
    fn take_of(&self, k: usize) -> Vec<(String, f64)> {
        let fl = self.flow_of(k);
        fl.get("take")
            .and_then(|t| t.as_object())
            .map(|o| o.iter().map(|(n, v)| (n.clone(), v.as_f64().unwrap_or(0.0))).collect())
            .unwrap_or_default()
    }

    /// What machine [k]'s fuel burns to (Py's ash): a product of it too (burnt_of).
    fn burnt_of(&self, k: usize) -> LuaSet<String> {
        let mut out = LuaSet::default();
        let Some(r) = self.recipe_of_machine(k) else { return out };
        let inr: BTreeSet<&str> = r.ingredients.iter().map(|g| g.name.as_str()).collect();
        for (name, _) in self.take_of(k) {
            if inr.contains(name.as_str()) {
                continue;
            }
            if let Some(b) = self.protos.items.get(&name).and_then(|it| it.burnt.clone()) {
                out.add(b);
            }
        }
        out
    }

    /// The items an inserter is filtered to (filter_items), or None for an unfiltered one.
    fn filter_items(&self, ie: usize) -> Option<LuaSet<String>> {
        let e = &self.s.ents[ie];
        if !e.use_filters || e.filters.is_empty() {
            return None;
        }
        let mut t = LuaSet::default();
        for f in &e.filters {
            t.add(f.clone());
        }
        Some(t)
    }

    /// The belt network a source's loader puts its items on.
    fn loader_net(&self, loader: usize) -> Option<u64> {
        let b = self.belts.get(&loader).and_then(|x| x.outputs.first().copied())?;
        self.rec.net_of.get(&self.unit(b)).copied()
    }

    /// An overflow port's gate (gate_for): the belt just past the last one an inserter takes from, walking up from
    /// the port, so that items queue in front of the users and not in the stretch past them.
    fn gate_for(&self, b: usize) -> usize {
        let mut seen = BTreeSet::from([b]);
        let mut queue: Vec<(usize, Option<usize>)> = vec![(b, None)];
        let mut toward: BTreeMap<usize, usize> = BTreeMap::new();
        let mut head = 0;
        let mut gate = None;
        while head < queue.len() && head + 1 < 3000 {
            let (cur, child) = queue[head];
            head += 1;
            if self.rec.pick_belts.contains(&self.unit(cur)) || (self.kind(cur) == "splitter" && child.is_some()) {
                gate = child;
                break;
            }
            let links = self.belts.get(&cur).cloned().unwrap_or_default();
            let mut ups = links.inputs.clone();
            if self.kind(cur) == "underground-belt" && self.s.ents[cur].io.as_deref() == Some("output") {
                if let Some(u) = links.ug_pair {
                    ups = vec![u];
                }
            }
            for u in ups {
                if self.s.ents[u].valid && seen.insert(u) {
                    toward.insert(u, cur);
                    queue.push((u, Some(cur)));
                }
            }
        }
        while let Some(g) = gate {
            if self.kind(g) == "transport-belt" {
                break;
            }
            gate = toward.get(&g).copied();
        }
        match gate {
            Some(g) if self.kind(g) == "transport-belt" => g,
            _ => b,
        }
    }

    /// A flow combinator beside machine [e] (place_cell): red in and out on the machine's wire, green in and out on
    /// the poles'.
    fn place_cell(&mut self, rb: &mut Rb, e: usize) -> Option<usize> {
        let bb = self.s.ents[e].bbox;
        for ring in 1..=12 {
            for (x, y) in Self::ring(&bb, ring) {
                for dir in [NORTH, EAST] {
                    let pos =
                        if dir == NORTH { (x as f64 + 0.5, y as f64 + 1.0) } else { (x as f64 + 1.0, y as f64 + 0.5) };
                    let Some(d) = self.try_place("flow-combinator", pos, dir) else { continue };
                    let ok = self.powered(d, &rb.areas)
                        && self.can_wire_reach(d, e)
                        && self.wire_to_pole(rb, d, "combinator_input_green", "circuit_green", false)
                        && self.wire_to_pole(rb, d, "combinator_output_green", "circuit_green", false);
                    if ok {
                        self.connect(d, "combinator_input_red", e, "circuit_red");
                        self.connect(d, "combinator_output_red", e, "circuit_red");
                        self.wire_to_pole(rb, d, "combinator_input_green", "circuit_green", true);
                        self.wire_to_pole(rb, d, "combinator_output_green", "circuit_green", true);
                        return Some(d);
                    }
                    self.s.destroy(d);
                }
            }
        }
        None
    }

    /// A share counter beside the inserters [ents] (place_share), reaching the machine [m]'s red wire and each of
    /// them by green.
    fn place_share(&mut self, rb: &Rb, m: usize, ents: &[usize]) -> Option<usize> {
        let p0 = self.s.ents[ents[0]].pos;
        for ring in 1i64..=6 {
            for dx in -ring..=ring {
                for dy in -ring..=ring {
                    if dx.abs() != ring && dy.abs() != ring {
                        continue;
                    }
                    for dir in [NORTH, EAST] {
                        let pos = (
                            p0.0.floor() + dx as f64 + if dir == EAST { 1.0 } else { 0.5 },
                            p0.1.floor() + dy as f64 + if dir == NORTH { 1.0 } else { 0.5 },
                        );
                        let Some(c) = self.try_place("flow-combinator", pos, dir) else { continue };
                        let ok = self.powered(c, &rb.areas)
                            && self.can_wire_reach(c, m)
                            && ents.iter().all(|&ie| self.can_wire_reach(c, ie));
                        if ok {
                            return Some(c);
                        }
                        self.s.destroy(c);
                    }
                }
            }
        }
        None
    }

    /// The flow-combinator mod's adopt: its two hidden outputs (constant combinators on its own position, red then
    /// green, wired to its outputs) and its program as the mod's `get` reads it back before it has run.
    fn adopt(&mut self, d: usize, cfg: Value) -> Result<()> {
        let p = self.protos.entity("flow-combinator-output")?;
        let pos = self.s.ents[d].pos;
        for (conn, out) in [("circuit_red", "combinator_output_red"), ("circuit_green", "combinator_output_green")] {
            // (placeable off the grid: where the cell stands)
            let o = self.s.add(p, pos, 0, false);
            self.s.ents[o].control = Some(Map::from_iter([("signals".to_string(), json!({}))]));
            self.connect(o, conn, d, out);
        }
        {
            let c = self.control(d);
            c.insert(
                "parameters".into(),
                json!({"first_constant": 0, "second_constant": 0, "operation": "+",
                    "first_nets": {"red": true, "green": true}, "second_nets": {"red": true, "green": true}}),
            );
        }
        let mut count = Map::new();
        for c in cfg.get("count").and_then(|c| c.as_array()).cloned().unwrap_or_default() {
            if let Some(s) = c.as_str() {
                count.insert(s.to_string(), json!(0));
            }
        }
        let x = &mut self.s.ents[d].extra;
        x.insert("flow_cfg".into(), cfg);
        x.insert("flow_mem".into(), json!({}));
        x.insert("flow_count".into(), Value::Object(count));
        x.insert("flow_out".into(), json!({"red": {}, "green": {}}));
        Ok(())
    }

    /// Gives inserter [ie] of machine [e] (cell [d]) the next local signal and its red wire (wire_ins): enabled while
    /// its signal is 0.
    fn wire_ins(&mut self, next_local: &mut usize, ie: usize, e: usize, d: usize) -> Option<String> {
        *next_local += 1;
        let Some(name) = LOCAL.get(*next_local - 1) else {
            self.warnings.push("circuit: a machine has more inserters than local signals".into());
            return None;
        };
        let sig = Sig::virt(&format!("signal-{}", name));
        let wired = (self.can_wire_reach(ie, e) && self.connect(ie, "circuit_red", e, "circuit_red"))
            || (self.can_wire_reach(ie, d) && self.connect(ie, "circuit_red", d, "combinator_output_red"));
        if !wired {
            self.warnings.push(format!(
                "circuit: inserter at {:?} reaches neither its machine nor its cell",
                self.s.ents[ie].pos
            ));
            return None;
        }
        self.set_condition(ie, &sig, "=", 0.0);
        Some(sig.key())
    }

    /// params.circuit: the cells and their wires, after the poles' wires and the signal pool (relief_pull_circuit).
    pub(super) fn circuit(&mut self, rb: &mut Rb, hands_to: &LuaMap<u64, LuaSet<u64>>) -> Result<()> {
        let settings: Map<String, Value> = self
            .params
            .get("circuit")
            .and_then(|c| c.get("settings"))
            .and_then(|s| s.as_object())
            .cloned()
            .unwrap_or_default();
        let setting = |k: &str| settings.get(k).filter(|v| !v.is_null() && v.as_bool() != Some(false));
        let mut ch = Channels::default();
        let targets: BTreeSet<String> = self.param_list("targets").into_iter().collect();
        // A furnace with no recipe in the blueprint: the plan's candidates; with one, that.
        for k in 0..self.machines.len() {
            if self.recipe_of_machine(k).is_some() {
                continue;
            }
            let Some(c) = self.machines[k].flow.as_ref().and_then(|f| f.get("candidates")).and_then(|c| c.as_object())
            else {
                continue;
            };
            if c.len() == 1 {
                let (only, plan) = c.iter().next().map(|(a, b)| (a.clone(), b.clone())).unwrap();
                if self.data.recipes.contains_key(&only) {
                    self.machines[k].plan_recipe = Some(only);
                    self.machines[k].flow = Some(plan);
                }
            }
        }
        let units: Vec<u64> = self.machines.iter().map(|m| self.unit(m.e)).collect();
        let by_unit: BTreeMap<u64, usize> = (0..self.machines.len())
            .filter(|&k| self.s.ents[self.machines[k].e].valid)
            .map(|k| (units[k], k))
            .collect();
        // What comes along each belt network: what makers drop onto it ("*": all a maker makes).
        let mut arrives: LuaMap<u64, LuaSet<String>> = LuaMap::default();
        for (unit, nets) in self.rec.onto.pairs() {
            for (net, its) in nets.pairs() {
                let a = arrives.at(*net);
                for (it, _) in its.pairs() {
                    a.add(it.clone());
                }
                if its.contains(&"*".to_string()) {
                    if let Some(r) = by_unit.get(unit).and_then(|&k| self.recipe_of_machine(k)) {
                        for p in &r.products {
                            a.add(p.name.clone());
                        }
                    }
                }
            }
        }
        // (And what a source's loader puts on its belt: a raw feed net carries its raw items only.)
        for s in &self.sources {
            if let Some(net) = self.loader_net(s.loader) {
                let a = arrives.at(net);
                for (n, _) in &s.keep {
                    a.add(n.clone());
                }
            }
        }
        for (unit, nets) in self.rec.onto.pairs() {
            let Some(&k) = by_unit.get(unit) else { continue };
            if self.recipe_of_machine(k).is_none() {
                continue;
            }
            for (b, _) in self.burnt_of(k).pairs() {
                for (net, its) in nets.pairs() {
                    if its.contains(&"*".to_string()) || its.contains(b) {
                        arrives.at(*net).add(b.clone());
                    }
                }
            }
        }
        let comes = |arrives: &LuaMap<u64, LuaSet<String>>, net: u64, name: &str| match arrives.get(&net) {
            None => true,
            Some(a) => a.is_empty() || a.contains(&name.to_string()),
        };
        // The belt networks a loop's own user takes each loop item from.
        let mut loop_net: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for k in 0..self.machines.len() {
            if !self.s.ents[self.machines[k].e].valid {
                continue;
            }
            for it in names_of(self.flow_of(k).get("loop_in")) {
                for net in self.rec.feeds.get(&units[k]).map(|f| f.keys()).unwrap_or_default() {
                    loop_net.entry(it.clone()).or_default().insert(net);
                }
            }
        }
        // Users' intake of each item by belt network (only the networks the item comes along).
        let mut feeds_of: BTreeMap<String, LuaMap<u64, (Vec<u64>, f64)>> = BTreeMap::new();
        let mut use_rate: BTreeMap<String, BTreeMap<u64, f64>> = BTreeMap::new();
        for k in 0..self.machines.len() {
            if !self.s.ents[self.machines[k].e].valid {
                continue;
            }
            for (name, rate) in self.take_of(k) {
                let nets: Vec<u64> = self
                    .rec
                    .feeds
                    .get(&units[k])
                    .map(|f| f.keys())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|&n| comes(&arrives, n, &name))
                    .collect();
                if !nets.is_empty() && rate > 0.0 {
                    let share = rate / nets.len() as f64;
                    for &net in &nets {
                        *use_rate.entry(name.clone()).or_default().entry(net).or_insert(0.0) += share;
                    }
                    feeds_of.entry(name.clone()).or_default().insert(units[k], (nets, rate));
                }
            }
        }
        // Plan shares across makers (params.share_flow, on unless false): what each maker of an item should put onto
        // each belt network it reaches, by iterative proportional fitting of the makers' planned output against the
        // users' planned intake.
        let mut share_flow: BTreeMap<Key, BTreeMap<String, BTreeMap<u64, f64>>> = BTreeMap::new();
        if self.params.get("share_flow").and_then(|v| v.as_bool()) != Some(false) {
            let mut supply: LuaMap<String, LuaMap<Key, f64>> = LuaMap::default();
            let mut reach: BTreeMap<String, BTreeMap<Key, BTreeSet<u64>>> = BTreeMap::new();
            for k in 0..self.machines.len() {
                let Some(r) = self.recipe_of_machine(k) else { continue };
                let fl = self.flow_of(k);
                let crafts = fl.get("crafts").and_then(|c| c.as_f64()).unwrap_or(0.0);
                if crafts <= 0.0 {
                    continue;
                }
                let u = units[k];
                for (net, its) in self.rec.onto.get(&u).map(|o| o.pairs()).unwrap_or_default() {
                    for pr in &r.products {
                        let on = its.contains(&pr.name) || its.contains(&"*".to_string());
                        if pr.type_ != "item" || !on || !use_rate.get(&pr.name).is_some_and(|x| x.contains_key(net)) {
                            continue;
                        }
                        let mut sup = crafts * pr.mean_amount() * pr.chance();
                        // (With share_hands: less what it hands straight to machines beside it.)
                        if setting("share_hands").is_some() {
                            for hu in self.rec.hands.get(&u).map(|h| h.keys()).unwrap_or_default() {
                                let take = by_unit
                                    .get(&hu)
                                    .and_then(|&hk| self.take_of(hk).into_iter().find(|(n, _)| *n == pr.name))
                                    .map(|x| x.1)
                                    .unwrap_or(0.0);
                                sup -= take;
                            }
                            sup = sup.max(0.0);
                        }
                        supply.at(pr.name.clone()).insert(Key::U(u), sup);
                        reach.entry(pr.name.clone()).or_default().entry(Key::U(u)).or_default().insert(*net);
                    }
                }
            }
            // (With share_sources: each raw input belt is a maker of its item at its planned rate.)
            if setting("share_sources").is_some() {
                let rates: Vec<(f64, f64, String, f64)> = self
                    .params
                    .get("source_rates")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|p| {
                                Some((
                                    p.get(0)?.as_f64()?,
                                    p.get(1)?.as_f64()?,
                                    p.get(2)?.as_str()?.to_string(),
                                    p.get(3)?.as_f64()?,
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                for (si, s) in self.sources.iter().enumerate() {
                    let Some(net) = self.loader_net(s.loader) else { continue };
                    for (x, y, item, rate) in &rates {
                        let fits = s.keep.iter().any(|(n, _)| n == item);
                        if fits
                            && (x - s.pos.0).abs() + (y - s.pos.1).abs() <= 3.5
                            && use_rate.get(item).is_some_and(|u| u.contains_key(&net))
                        {
                            let key = Key::S(format!("source{}", si + 1));
                            *supply.at(item.clone()).at(key.clone()) += rate;
                            reach.entry(item.clone()).or_default().entry(key).or_default().insert(net);
                        }
                    }
                }
            }
            for (item, sup) in supply.pairs() {
                struct Edge {
                    p: Key,
                    u: u64,
                    nets: Vec<u64>,
                    x: f64,
                }
                let mut edges: Vec<Edge> = vec![];
                let mut dem: LuaMap<u64, f64> = LuaMap::default();
                let tot_s: f64 = sup.pairs().iter().map(|(_, s)| **s).sum();
                for (us, f) in feeds_of.get(item).map(|f| f.pairs()).unwrap_or_default() {
                    for (mk, _) in sup.pairs() {
                        let shared: Vec<u64> =
                            f.0.iter()
                                .copied()
                                .filter(|n| reach.get(item).and_then(|r| r.get(mk)).is_some_and(|s| s.contains(n)))
                                .collect();
                        if !shared.is_empty() {
                            edges.push(Edge { p: mk.clone(), u: *us, nets: shared, x: 1.0 });
                            dem.insert(*us, f.1);
                        }
                    }
                }
                let tot_d: f64 = dem.pairs().iter().map(|(_, d)| **d).sum();
                if tot_d > 0.0 && tot_s > 0.0 && !edges.is_empty() {
                    for us in dem.keys() {
                        let d = dem.get(&us).copied().unwrap_or(0.0);
                        dem.insert(us, d * tot_s / tot_d);
                    }
                    for _ in 0..100 {
                        let mut col: BTreeMap<u64, f64> = BTreeMap::new();
                        for ed in &edges {
                            *col.entry(ed.u).or_insert(0.0) += ed.x;
                        }
                        for ed in edges.iter_mut() {
                            if col[&ed.u] > 0.0 {
                                ed.x = ed.x * dem.get(&ed.u).copied().unwrap_or(0.0) / col[&ed.u];
                            }
                        }
                        let mut row: BTreeMap<Key, f64> = BTreeMap::new();
                        for ed in &edges {
                            *row.entry(ed.p.clone()).or_insert(0.0) += ed.x;
                        }
                        for ed in edges.iter_mut() {
                            if row[&ed.p] > 0.0 {
                                ed.x = ed.x * sup.get(&ed.p).copied().unwrap_or(0.0) / row[&ed.p];
                            }
                        }
                    }
                    for ed in &edges {
                        let t = share_flow.entry(ed.p.clone()).or_default().entry(item.clone()).or_default();
                        for &net in &ed.nets {
                            *t.entry(net).or_insert(0.0) += ed.x / ed.nets.len() as f64;
                        }
                    }
                }
            }
        }
        // Pass 1: the channels users take from.
        let mut user_ch: BTreeMap<u64, Vec<UserIng>> = BTreeMap::new();
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k).cloned() else { continue };
            let e = self.machines[k].e;
            let unit = units[k];
            let mut ings: Vec<UserIng> = r
                .ingredients
                .iter()
                .map(|g| UserIng {
                    name: g.name.clone(),
                    fluid: g.type_ == "fluid",
                    amount: g.amount,
                    fuel: false,
                    ch: vec![],
                })
                .collect();
            // (Fuel: what the plan has it take besides the recipe.)
            let inr: BTreeSet<&str> = r.ingredients.iter().map(|g| g.name.as_str()).collect();
            for (name, _) in self.take_of(k) {
                if !inr.contains(name.as_str()) && self.protos.items.contains_key(&name) {
                    ings.push(UserIng { name, fluid: false, amount: 1.0, fuel: true, ch: vec![] });
                }
            }
            // (A furnace not yet set to its recipe has no fluid filters: an input box counts as the one fluid its
            // planned recipe takes.)
            let fluids_in: Vec<&str> =
                r.ingredients.iter().filter(|g| g.type_ == "fluid").map(|g| g.name.as_str()).collect();
            let no_recipe = self.s.ents[e].recipe.is_none();
            for ing in ings.iter_mut() {
                let mut keys = vec![];
                if ing.fluid {
                    for b in 0..self.s.ents[e].boxes.len() {
                        let mut flt = self.s.ents[e].boxes[b].filter.clone();
                        if flt.is_none() && fluids_in.len() == 1 && fluids_in[0] == ing.name && no_recipe {
                            flt = Some(ing.name.clone());
                        }
                        if flt.as_deref() == Some(&ing.name) && self.production_type(e, b) != "output" {
                            for seg in self.box_segments(e, b) {
                                keys.extend(ch.channel(rb, &format!("f:{}:{}", ing.name, seg), true));
                            }
                        }
                    }
                } else {
                    for net in self.rec.feeds.get(&unit).map(|f| f.keys()).unwrap_or_default() {
                        if comes(&arrives, net, &ing.name) {
                            keys.extend(ch.channel(rb, &format!("i:{}:{}", ing.name, net), true));
                        }
                    }
                    // (A machine handing to it: a channel for what that machine makes only.)
                    for maker in hands_to.get(&unit).map(|h| h.keys()).unwrap_or_default() {
                        let mk = by_unit.get(&maker).copied();
                        let mr = mk.and_then(|x| self.recipe_of_machine(x));
                        let mut makes = mr.is_none();
                        if let Some(mr) = mr {
                            if mr.products.iter().any(|p| p.name == ing.name) {
                                makes = true;
                            }
                        }
                        if let (Some(x), Some(_)) = (mk, mr) {
                            if self.burnt_of(x).contains(&ing.name) {
                                makes = true;
                            }
                        }
                        if makes {
                            keys.extend(ch.channel(rb, &format!("h:{}:{}", ing.name, maker), true));
                        }
                    }
                }
                ing.ch = keys;
            }
            user_ch.insert(unit, ings);
        }
        // The overflow ports: a signal each; the gate belt stands unless it is on.
        let mut port_of: BTreeMap<u64, BTreeMap<String, String>> = BTreeMap::new();
        let overflow: BTreeSet<String> = self.param_list("overflow").into_iter().collect();
        for sk in 0..self.sinks.len() {
            let s = &self.sinks[sk];
            if !s.overflow || s.mixed || !self.s.ents[s.gate].valid {
                continue;
            }
            let Some(b0) = self.sink_belt(sk) else { continue };
            let Some(&net) = self.rec.net_of.get(&self.unit(b0)) else { continue };
            let b = self.gate_for(b0);
            if self.kind(b) != "transport-belt" {
                continue;
            }
            let Some(sig) = rb.new_signal() else { continue };
            if !self.wire_to_network(rb, b, "circuit_green", "circuit_green") {
                continue;
            }
            self.set_condition(b, &sig, ">", 0.0);
            let ports = port_of.entry(net).or_default();
            for it in arrives.get(&net).map(|a| a.keys()).unwrap_or_default() {
                if overflow.is_empty() || overflow.contains(&it) {
                    ports.insert(it, sig.key());
                }
            }
        }
        // Pass 2: a cell per machine.
        let go = Sig::virt("signal-R");
        let wk = Sig::virt("signal-W");
        let fin = Sig::virt("signal-F");
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k).cloned() else { continue };
            let e = self.machines[k].e;
            let unit = units[k];
            let fl = self.flow_of(k);
            let mut is_target = fl.get("target").and_then(|t| t.as_bool()).unwrap_or(false);
            if r.products.iter().any(|p| targets.contains(&p.name)) {
                is_target = true;
            }
            let Some(d) = self.place_cell(rb, e) else {
                self.warnings.push(format!(
                    "circuit: no room for a cell at {} at {:?}",
                    self.s.ents[e].name, self.machines[k].pos
                ));
                continue;
            };
            // (A rocket silo's control behaviour reads none of it, not even its contents (measured): the check's
            // cell code stops there with the cell placed and wired but given no program.)
            if self.kind(e) == "rocket-silo" {
                self.warnings.push("circuit: a rocket silo's cell gets no program (as in the game check)".into());
                continue;
            }
            let has_wf = true;
            {
                let c = self.control(e);
                c.insert("read_contents".into(), json!(true));
                c.insert("in_crafting".into(), json!(true));
                if has_wf {
                    c.insert("read_working".into(), json!(true));
                    c.insert("working_signal".into(), wk.json());
                    c.insert("read_finished".into(), json!(true));
                    c.insert("finished_signal".into(), fin.json());
                }
            }
            self.set_condition(e, &go, ">", 0.0);
            let mut next_local = 0usize;
            let take: BTreeMap<String, f64> = self.take_of(k).into_iter().collect();
            let loop_in: BTreeSet<String> = names_of(fl.get("loop_in")).into_iter().collect();
            let loop_out: BTreeSet<String> = names_of(fl.get("loop_out")).into_iter().collect();
            let mut ings: Vec<CellIng> = vec![];
            for ing in user_ch.get(&unit).cloned().unwrap_or_default() {
                // (given: a catalyst the recipe gives back as much of as it takes; no quota holds it.)
                let given: f64 =
                    r.products.iter().filter(|p| p.name == ing.name).map(|p| p.mean_amount() * p.chance()).sum();
                let agg = ch.agg(rb, &ing.name);
                ings.push(CellIng {
                    k: format!("{}/{}", if ing.fluid { "fluid" } else { "item" }, ing.name),
                    amt: ing.amount,
                    take: take.get(&ing.name).copied(),
                    fuel: ing.fuel,
                    ch: ing.ch.clone(),
                    agg,
                    loop_in: loop_in.contains(&ing.name),
                    loop_out: loop_out.contains(&ing.name),
                    ins: vec![],
                    given: given >= ing.amount,
                });
            }
            // Inserters bringing items in. (Right after the build an inserter's pickup target is not set yet: an
            // unfiltered one takes what comes along its belt network.)
            for ie in self.rec.into.get(&unit).cloned().unwrap_or_default() {
                if !self.s.ents[ie].valid {
                    continue;
                }
                let mut items = self.filter_items(ie);
                if items.is_none() {
                    if let Some(net) = self.rec.ins_net.get(&self.unit(ie)) {
                        if let Some(a) = arrives.get(net).filter(|a| !a.is_empty()) {
                            items = Some(a.clone());
                        }
                    }
                }
                if let Some(sk) = self.wire_ins(&mut next_local, ie, e, d) {
                    for g in ings.iter_mut() {
                        if let Some(name) = g.k.strip_prefix("item/") {
                            if items.as_ref().is_none_or(|t| t.contains(&name.to_string())) {
                                g.ins.push(sk.clone());
                            }
                        }
                    }
                }
            }
            // Products.
            let all = self.products_of(rb, k, true);
            let none_used = !all.iter().any(|c| c.any_used);
            let purpose: Option<BTreeSet<String>> =
                fl.get("purpose").filter(|p| !p.is_null()).map(|p| names_of(Some(p)).into_iter().collect());
            let main_of = |name: &str| purpose.as_ref().is_none_or(|p| p.contains(name));
            let mut back: BTreeMap<String, f64> = BTreeMap::new();
            for ing in &r.ingredients {
                if ing.type_ == "item" && r.products.iter().any(|p| p.name == ing.name) {
                    back.insert(ing.name.clone(), ing.amount);
                }
            }
            let onto: Vec<(u64, LuaSet<String>)> = self
                .rec
                .onto
                .get(&unit)
                .map(|o| o.pairs().into_iter().map(|(n, s)| (*n, s.clone())).collect())
                .unwrap_or_default();
            let star = "*".to_string();
            let mut prods: Vec<CellProd> = vec![];
            for c in &all {
                let mut q = CellProd {
                    k: format!("{}/{}", if c.fluid { "fluid" } else { "item" }, c.name),
                    amt: c.amount,
                    limit: c.limit,
                    used: c.any_used,
                    main: main_of(&c.name),
                    back: back.get(&c.name).copied(),
                    agg: ch.agg(rb, &c.name),
                    ..Default::default()
                };
                if c.fluid {
                    for (seg, _) in c.segs.pairs() {
                        if let Some(x) = ch.channel(rb, &format!("f:{}:{}", c.name, seg), false) {
                            q.outs.push(OutWay { ch: Some(x), ..Default::default() });
                        }
                    }
                } else {
                    for (net, its) in &onto {
                        if its.contains(&c.name) || its.contains(&star) {
                            q.outs.push(OutWay {
                                ch: ch.channel(rb, &format!("i:{}:{}", c.name, net), false),
                                net: Some(*net),
                                only: Some(true),
                                exit: Some(true),
                                port: port_of.get(net).and_then(|p| p.get(&c.name)).cloned(),
                                looped: loop_net.get(&c.name).is_some_and(|s| s.contains(net)),
                                ..Default::default()
                            });
                        }
                    }
                    q.hands.extend(ch.channel(rb, &format!("h:{}:{}", c.name, unit), false));
                }
                prods.push(q);
            }
            for (b, _) in self.burnt_of(k).pairs() {
                let key = format!("item/{}", b);
                if prods.iter().any(|q| q.k == key) {
                    continue;
                }
                let mut q = CellProd {
                    k: key,
                    amt: Some(1.0),
                    limit: self.protos.items.get(b).map(|i| i.stack as f64).unwrap_or(0.0),
                    used: true,
                    main: true,
                    agg: ch.agg(rb, b),
                    burnt: true,
                    ..Default::default()
                };
                for (net, its) in &onto {
                    if its.contains(&star) || its.contains(b) {
                        q.outs.push(OutWay {
                            ch: ch.channel(rb, &format!("i:{}:{}", b, net), false),
                            net: Some(*net),
                            only: Some(true),
                            exit: Some(true),
                            port: port_of.get(net).and_then(|p| p.get(b)).cloned(),
                            ..Default::default()
                        });
                    }
                }
                q.hands.extend(ch.channel(rb, &format!("h:{}:{}", b, unit), false));
                prods.push(q);
            }
            // Inserters putting products onto belts (machine to machine ones belong to the user's cell).
            let takes_from: BTreeSet<u64> =
                self.rec.feeds.get(&unit).map(|f| f.keys()).unwrap_or_default().into_iter().collect();
            for o in self.rec.outs.clone() {
                if o.m != e || !self.s.ents[o.m].valid || !self.s.ents[o.e].valid {
                    continue;
                }
                let items = self.filter_items(o.e);
                let n_items = items.as_ref().map(|t| t.len()).unwrap_or(0);
                let mut sk = self.wire_ins(&mut next_local, o.e, e, d);
                // (A machine's own items first: an inserter carrying only an item the recipe takes back, onto a belt
                // it does not take from, works only while the machine holds twice the craft's amount.)
                let mut self_item: Option<String> = None;
                if sk.is_some() && !takes_from.contains(&o.net) {
                    if let Some(t) = &items {
                        let keys = t.keys();
                        if keys.iter().all(|it| back.contains_key(it)) && n_items == 1 {
                            self_item = keys.last().cloned();
                        }
                    } else {
                        let its: Vec<&String> =
                            r.products.iter().filter(|x| x.type_ == "item").map(|x| &x.name).collect();
                        if its.len() == 1 && back.contains_key(its[0]) {
                            self_item = Some(its[0].clone());
                        }
                    }
                }
                if let Some(si) = self_item {
                    let key = format!("item/{}", si);
                    let qi = match prods.iter().rposition(|x| x.k == key) {
                        Some(i) => i,
                        None => {
                            let agg = ch.agg(rb, &si);
                            prods.push(CellProd {
                                k: key,
                                amt: back.get(&si).copied(),
                                limit: 1e9,
                                agg,
                                catalyst: true,
                                ..Default::default()
                            });
                            prods.len() - 1
                        }
                    };
                    prods[qi].back = back.get(&si).copied();
                    prods[qi].outs.push(OutWay {
                        net: Some(o.net),
                        ins: vec![sk.take().unwrap_or_default()],
                        only: Some(true),
                        exit: Some(true),
                        ..Default::default()
                    });
                }
                if let Some(sk) = sk {
                    let n_prod = prods.iter().filter(|q| q.k.starts_with("item/")).count();
                    for q in prods.iter_mut() {
                        let name = q.k.get(5..).unwrap_or("").to_string();
                        for out in q.outs.iter_mut() {
                            if out.net == Some(o.net) && items.as_ref().is_none_or(|t| t.contains(&name)) {
                                out.ins.push(sk.clone());
                                out.ents.push(o.e);
                                // (Carrying several items, or unfiltered from a machine with several item products:
                                // not held for one of them.)
                                if (items.is_some() && n_items > 1) || (items.is_none() && n_prod > 1) {
                                    out.only = Some(false);
                                }
                                if takes_from.contains(&o.net) {
                                    out.exit = Some(false);
                                }
                            }
                        }
                    }
                }
            }
            // (A product the recipe also takes, more of it out than in, and others use: it listens to its users'
            // waits on the belts and pipes it reaches.)
            if self.params.get("listen_gain").and_then(|v| v.as_bool()) != Some(false) {
                let mut own_in: BTreeMap<String, f64> = BTreeMap::new();
                for ing in &r.ingredients {
                    *own_in.entry(ing.name.clone()).or_insert(0.0) += ing.amount;
                }
                for pr in &r.products {
                    let a = pr.mean_amount() * pr.chance();
                    let others = rb.used_by.get(&pr.name).is_some_and(|u| u.keys().iter().any(|&x| x != unit));
                    let Some(&oi) = own_in.get(&pr.name) else { continue };
                    if !(a > oi && others) {
                        continue;
                    }
                    let key = format!("{}/{}", if pr.type_ == "fluid" { "fluid" } else { "item" }, pr.name);
                    if prods.iter().any(|q| q.k == key && !q.catalyst) {
                        continue;
                    }
                    let mut q = CellProd {
                        k: key,
                        amt: Some(a - oi),
                        limit: 1e9,
                        used: true,
                        main: main_of(&pr.name),
                        agg: ch.agg(rb, &pr.name),
                        catalyst: true,
                        listen: true,
                        ..Default::default()
                    };
                    if pr.type_ == "fluid" {
                        for b in 0..self.s.ents[e].boxes.len() {
                            if self.production_type(e, b) == "output"
                                && self.s.ents[e].boxes[b].filter.as_deref() == Some(&pr.name)
                            {
                                for seg in self.box_segments(e, b) {
                                    if let Some(x) = ch.channel(rb, &format!("f:{}:{}", pr.name, seg), false) {
                                        q.outs.push(OutWay { ch: Some(x), ..Default::default() });
                                    }
                                }
                            }
                        }
                    } else {
                        for (net, its) in &onto {
                            if its.contains(&pr.name) || its.contains(&star) {
                                if let Some(x) = ch.channel(rb, &format!("i:{}:{}", pr.name, net), false) {
                                    q.outs.push(OutWay { ch: Some(x), net: Some(*net), ..Default::default() });
                                }
                            }
                        }
                        q.hands.extend(ch.channel(rb, &format!("h:{}:{}", pr.name, unit), false));
                    }
                    if !q.outs.is_empty() || !q.hands.is_empty() {
                        prods.push(q);
                    }
                }
            }
            // Plan shares: a product put onto two or more belts, each by inserters carrying only it, goes by the
            // plan's shares when nobody asks. The inserters onto each such belt leave the machine's red network for a
            // green wire of their own with a counter beside them (a flow combinator running "share").
            for qi in 0..prods.len() {
                let q = &prods[qi];
                if q.catalyst || q.burnt || !q.k.starts_with("item/") {
                    continue;
                }
                let item = q.k[5..].to_string();
                let mut group: Vec<(usize, f64)> = vec![];
                let mut total = 0.0;
                for (oi, o) in q.outs.iter().enumerate() {
                    let Some(net) = o.net else { continue };
                    if o.only != Some(true) || o.ents.is_empty() {
                        continue;
                    }
                    let rate = share_flow
                        .get(&Key::U(unit))
                        .and_then(|s| s.get(&item))
                        .and_then(|s| s.get(&net))
                        .or_else(|| use_rate.get(&item).and_then(|u| u.get(&net)))
                        .copied()
                        .unwrap_or(0.0);
                    group.push((oi, rate));
                    total += rate;
                }
                // (share_hands, when set: what it hands straight to machines beside it is a share too.)
                let (mut hand_rate, mut hand_amt) = (0.0, 0.0);
                if setting("share_hands").is_some() {
                    for hu in self.rec.hands.get(&unit).map(|h| h.keys()).unwrap_or_default() {
                        hand_rate += by_unit
                            .get(&hu)
                            .and_then(|&hk| self.take_of(hk).into_iter().find(|(n, _)| *n == item))
                            .map(|x| x.1)
                            .unwrap_or(0.0);
                    }
                    hand_amt = r.products.iter().filter(|p| p.name == item).map(|p| p.mean_amount() * p.chance()).sum();
                    if hand_amt <= 0.0 {
                        hand_rate = 0.0;
                    }
                }
                if !((group.len() >= 2 || (!group.is_empty() && hand_rate > 0.0)) && total + hand_rate > 0.0) {
                    continue;
                }
                total += hand_rate;
                if hand_rate > 0.0 {
                    prods[qi].hshare = Some(hand_rate / total);
                    prods[qi].hamt = Some(hand_amt);
                }
                for (oi, rate) in group {
                    let ents = prods[qi].outs[oi].ents.clone();
                    let Some(sc) = self.place_share(rb, e, &ents) else {
                        self.warnings
                            .push(format!("circuit: no room for a share counter at {:?}", self.s.ents[ents[0]].pos));
                        continue;
                    };
                    next_local += 1;
                    let Some(name) = LOCAL.get(next_local - 1) else {
                        self.s.destroy(sc);
                        continue;
                    };
                    let csig = Sig::virt(&format!("signal-{}", name));
                    for &ie in &ents {
                        self.disconnect(ie, "circuit_red", e, "circuit_red");
                        self.disconnect(ie, "circuit_red", d, "combinator_output_red");
                        self.connect(ie, "circuit_green", sc, "combinator_input_green");
                        self.connect(ie, "circuit_green", sc, "combinator_output_green");
                        let c = self.control(ie);
                        c.insert("read_hand".into(), json!(true));
                        // (defines.control_behavior.inserter.hand_read_mode.pulse)
                        c.insert("hand_mode".into(), json!(0));
                    }
                    self.connect(sc, "combinator_input_red", e, "circuit_red");
                    self.connect(sc, "combinator_output_red", e, "circuit_red");
                    let o = &mut prods[qi].outs[oi];
                    o.share = Some(rate / total);
                    o.cnt = Some(csig.key());
                    let ins = strings(&o.ins);
                    let cfg = json!({"program": "share", "params": {"holds": ins, "item": prods[qi].k, "count_out": csig.key()},
                        "count": [format!("green:{}", prods[qi].k)], "reads": {"red": ins, "green": [prods[qi].k]}});
                    self.adopt(sc, cfg)?;
                }
            }
            // (The signals it reads, so that it reads those alone.)
            let mut rr = vec![wk.key()];
            let mut gr: Vec<String> = vec![];
            let g_add = |k: &Option<String>, gr: &mut Vec<String>| {
                if let Some(k) = k {
                    if !gr.contains(k) {
                        gr.push(k.clone());
                    }
                }
            };
            for g in &ings {
                rr.push(g.k.clone());
                g_add(&g.agg, &mut gr);
                for c in &g.ch {
                    g_add(&Some(c.clone()), &mut gr);
                }
            }
            for q in &prods {
                rr.push(q.k.clone());
                g_add(&q.agg, &mut gr);
                for o in &q.outs {
                    g_add(&o.ch, &mut gr);
                    if let Some(c) = &o.cnt {
                        rr.push(c.clone());
                    }
                }
                for c in &q.hands {
                    g_add(&Some(c.clone()), &mut gr);
                }
            }
            // (Its planned share of its speed, for the opt-in busy_free rule.)
            let crafts = fl.get("crafts").and_then(|c| c.as_f64());
            let mut util = None;
            if has_wf {
                if let Some(cr) = crafts {
                    let prod = super::super::export::effects(self, e).1;
                    util = Some(cr * r.energy / (self.crafting_speed(e) * (1.0 + prod)));
                }
            }
            let mut params = Map::new();
            params.insert("go".into(), json!(go.key()));
            params.insert("W".into(), json!(wk.key()));
            params.insert("F".into(), json!(format!("red:{}", fin.key())));
            params.insert("target".into(), json!(is_target));
            if all.is_empty() {
                params.insert("free".into(), json!(true));
            }
            if none_used {
                params.insert("none_used".into(), json!(true));
            }
            if let (true, Some(c)) = (has_wf, crafts) {
                params.insert("crafts".into(), json!(c));
            }
            params.insert("ings".into(), lua_list(ings.iter().map(|g| g.json()).collect()));
            params.insert("prods".into(), lua_list(prods.iter().map(|q| q.json()).collect()));
            let or = |k: &str, d: Value| setting(k).cloned().unwrap_or(d);
            params.insert("stock".into(), or("stock", json!(1)));
            if let Some(a) = setting("ahead") {
                params.insert("ahead".into(), a.clone());
            }
            params.insert("rate_cap".into(), or("rate_cap", json!(2)));
            params.insert("slack".into(), or("slack", json!(3)));
            params.insert("fill".into(), json!(settings.get("fill").and_then(|v| v.as_bool()) != Some(false)));
            params.insert("quota_factor".into(), or("quota_factor", json!(1.5)));
            params.insert("quota_window".into(), or("quota_window", json!(1800)));
            params.insert("loop_window".into(), or("loop_window", json!(1800)));
            params.insert("loop_keep".into(), or("loop_keep", json!(2)));
            if let Some(u) = util {
                params.insert("util".into(), json!(u));
            }
            // (Any other setting goes to the program as it is: its opt-in rules.)
            for (k, v) in &settings {
                if !params.contains_key(k) {
                    params.insert(k.clone(), v.clone());
                }
            }
            let cfg = json!({"program": "flow", "params": Value::Object(params), "count": [format!("red:{}", fin.key())],
                "reads": {"red": strings(&rr), "green": strings(&gr)}});
            self.adopt(d, cfg)?;
            self.machines[k].cell = Some(d);
        }
        Ok(())
    }
}
