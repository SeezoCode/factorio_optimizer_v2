//! params.reserve_built (control.lua reserve_gates, from real parts): a gate past a loop's last user on each belt
//! network, so the loop's items queue in front of their users instead of passing them to the port. The gate is the
//! first plain belt tile down the belt from the last user's pickup tile; a sensor tile up to params.reserve tiles
//! back up the belt reads what it holds (hold mode) onto a green wire to the gate, which moves while the sensor holds
//! params.reserve_built or more of anything.
//!
//! The check sets the gates from the tenth second of its run on (and looks again every ten seconds for the first
//! ten minutes, then hourly). Without params.flow nothing it reads changes as the factory runs (the networks the
//! makers drop onto and the users take from are the layout's), so every look finds the same gates: the model has
//! them from the start, ten seconds before the game does.

use super::super::check::Builder;
use super::super::game::{order_key, LuaMap};
use super::Sig;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

/// An item and network's users' pickup tiles (the check's cands[item:net]).
#[derive(Default)]
struct Cand {
    item: String,
    picks: LuaMap<u64, usize>,
}

impl Builder<'_> {
    /// The plain belt at [p] (belt_at: a search of the small area around it for a transport belt).
    fn belt_at(&self, p: (f64, f64)) -> Option<usize> {
        let mut found: Vec<usize> =
            self.s.around(p).into_iter().filter(|&x| self.s.ents[x].kind == "transport-belt").collect();
        found.sort_by_key(|&i| order_key(&self.s.ents[i].bbox, self.s.ents[i].id));
        found.first().copied()
    }

    /// The belt [b] hands on to (down: its first output, an underground entrance's exit).
    fn down(&self, b: usize) -> Option<usize> {
        let links = self.belts.get(&b)?;
        if self.s.ents[b].kind == "underground-belt" && self.s.ents[b].io.as_deref() == Some("input") {
            return links.ug_pair;
        }
        links.outputs.first().copied()
    }

    /// The gates, as the check's first look sets them (see the module).
    pub(super) fn reserve_gates(&mut self) {
        let Some(lf) = self.param("loop_first").or_else(|| self.param("reserve_lf")).cloned() else { return };
        let Some(reserve) = self.param("reserve").and_then(|v| v.as_f64()) else { return };
        let Some(threshold) = self.param("reserve_built").and_then(|v| v.as_f64()) else { return };
        if self.param("reserve_gate_near").is_some() {
            self.warnings
                .push("params.reserve_gate_near is not built from the layout: its gates stand as without it".into());
        }
        let n = (reserve.floor() as i64).max(1);
        let reserve_all = self.param("reserve_all").is_some();
        let every_item = reserve_all || self.param("reserve_items").is_some();
        let reserve_self = self.param("reserve_self").is_some();
        // The networks each item's makers drop onto (run.drops of the makers, from the layout).
        let mut makes_on: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k) else { continue };
            let e = self.machines[k].e;
            for p in r.products.iter().filter(|p| p.type_ == "item") {
                let nets = makes_on.entry(p.name.clone()).or_default();
                nets.extend(self.rec.outs.iter().filter(|o| o.m == e).map(|o| o.net));
            }
        }
        // The pickup tiles of the users of each loop item (and, with params.reserve_self, of an item the recipe gives
        // back), by item and the network they take it from.
        let mut cands: LuaMap<String, Cand> = LuaMap::default();
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k) else { continue };
            let e = self.machines[k].e;
            let unit = self.unit(e);
            for ing in &r.ingredients {
                let it = &ing.name;
                let gives_back = reserve_self && r.products.iter().any(|p| p.name == *it);
                let inside = lf.get("inside").and_then(|x| x.get(it)).and_then(|x| x.get(&r.name));
                let in_loop = inside.is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
                if ing.type_ != "item" || !(every_item || gives_back || in_loop) {
                    continue;
                }
                let made_on = makes_on.get(it);
                let nets: BTreeSet<u64> = self
                    .rec
                    .feeds
                    .get(&unit)
                    .map(|f| f.keys())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|net| made_on.is_some_and(|m| m.contains(net)))
                    .collect();
                for &i in self.rec.into.get(&unit).map(|v| v.as_slice()).unwrap_or_default() {
                    let Some(&net) = self.rec.ins_net.get(&self.unit(i)) else { continue };
                    if !self.s.ents[i].valid || !nets.contains(&net) {
                        continue;
                    }
                    let Some(pb) = self.belt_at(self.pickup_position(i)) else { continue };
                    let c = cands.at(format!("{it}:{net}"));
                    c.item = it.clone();
                    c.picks.insert(self.unit(pb), pb);
                }
            }
        }
        // One gate per item and network, past the last of those tiles down the belt (the queue from it reaches the
        // others in turn).
        let mut taken: BTreeSet<u64> = BTreeSet::new();
        for (_, c) in cands.pairs() {
            let mut lasts = vec![];
            for (_, &pb) in c.picks.pairs() {
                let (mut cur, mut last) = (pb, true);
                for _ in 0..if reserve_all { 0 } else { 600 } {
                    match self.down(cur) {
                        Some(x) if self.s.ents[x].valid && self.s.ents[x].kind != "splitter" => cur = x,
                        _ => break,
                    }
                    if c.picks.contains(&self.unit(cur)) {
                        last = false;
                        break;
                    }
                }
                if last {
                    lasts.push(pb);
                }
            }
            for pb in lasts {
                // (The gate: the first plain belt tile on down the belt, through an underground, never past a
                // splitter.)
                let (mut gate, mut steps) = (Some(pb), 0i64);
                for _ in 0..8 {
                    gate = gate.and_then(|g| self.down(g));
                    steps += 1;
                    match gate {
                        Some(g) if self.s.ents[g].valid && !["transport-belt", "splitter"].contains(&self.kind(g)) => {}
                        _ => break,
                    }
                }
                let Some(gate) = gate.filter(|&g| self.s.ents[g].valid && self.kind(g) == "transport-belt") else {
                    continue;
                };
                if taken.contains(&self.unit(gate)) {
                    continue;
                }
                // (The queue is N tiles from the gate back, and reaches the pickup tile at least.)
                let mut sensor = pb;
                for _ in 0..(n - steps).max(0) {
                    let ins = self.belts.get(&sensor).map(|l| l.inputs.clone()).unwrap_or_default();
                    if ins.len() != 1 || self.kind(ins[0]) != "transport-belt" {
                        break;
                    }
                    sensor = ins[0];
                }
                let s = self.control(sensor);
                s.insert("read_contents".into(), json!(true));
                s.insert("read_mode".into(), json!(1));
                self.connect(gate, "circuit_green", sensor, "circuit_green");
                self.set_condition(gate, &Sig::virt("signal-anything"), "≥", threshold.floor());
                taken.insert(self.unit(gate));
            }
        }
    }
}
