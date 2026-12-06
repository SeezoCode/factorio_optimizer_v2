//! params.self_exit_built and params.relief_exits (tools/factorio-verify/control.lua `start`).

use super::super::check::Builder;
use super::super::game::{order_key, LuaSet};
use super::{Cond, Sig, BELTS, EAST, NORTH};
use anyhow::Result;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// A product as the relief exits weigh it.
struct Product {
    name: String,
    signal: Sig,
    limit: f64,
    used: bool,
}

impl Builder<'_> {
    /// params.self_exit_built: an inserter carrying only an item its machine gives back, onto a belt the machine does
    /// not take that item back from, works only while the machine holds two crafts' worth of it (a green wire from the
    /// machine, which reads its contents without the craft in hand).
    pub(super) fn self_exits(&mut self) -> Result<()> {
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k).cloned() else { continue };
            let e = self.machines[k].e;
            let mut back: BTreeMap<String, f64> = BTreeMap::new();
            for ing in &r.ingredients {
                if ing.type_ == "item" && r.products.iter().any(|p| p.name == ing.name) {
                    back.insert(ing.name.clone(), ing.amount);
                }
            }
            if back.is_empty() {
                continue;
            }
            // (By positions: right after the build an inserter's pickup and drop targets are not set yet.)
            let bb = self.s.ents[e].bbox;
            let inside = |p: (f64, f64)| p.0 > bb[0] && p.0 < bb[2] && p.1 > bb[1] && p.1 < bb[3];
            let belt_net = |b: &Builder, p: (f64, f64)| -> Option<u64> {
                let mut f: Vec<usize> = b.s.at(p).into_iter().filter(|&x| BELTS.contains(&b.kind(x))).collect();
                f.sort_by_key(|&i| order_key(&b.s.ents[i].bbox, b.s.ents[i].id));
                f.first().and_then(|&x| b.rec.net_of.get(&b.unit(x)).copied())
            };
            let area = [bb[0] - 3.0, bb[1] - 3.0, bb[2] + 3.0, bb[3] + 3.0];
            let mut near: Vec<usize> =
                self.s.in_area(area).into_iter().filter(|&i| self.kind(i) == "inserter").collect();
            near.sort_by_key(|&i| order_key(&self.s.ents[i].bbox, self.s.ents[i].id));
            let mut takes = BTreeSet::new();
            for &ie in &near {
                if inside(self.drop_position(ie)) {
                    if let Some(n) = belt_net(self, self.pickup_position(ie)) {
                        takes.insert(n);
                    }
                }
            }
            for &ie in &near {
                let dn = if inside(self.pickup_position(ie)) { belt_net(self, self.drop_position(ie)) } else { None };
                let Some(dn) = dn else { continue };
                if takes.contains(&dn) {
                    continue;
                }
                let fname = self.s.ents[ie].filters.first().cloned();
                let mut item = fname.clone().filter(|f| back.contains_key(f));
                if item.is_none() && fname.is_none() {
                    // (unfiltered out of a machine with one item product: that product)
                    let its: Vec<&String> = r.products.iter().filter(|p| p.type_ == "item").map(|p| &p.name).collect();
                    if its.len() == 1 && back.contains_key(its[0]) {
                        item = Some(its[0].clone());
                    }
                }
                let Some(item) = item else { continue };
                {
                    let c = self.control(e);
                    c.insert("read_contents".into(), json!(true));
                    c.insert("in_crafting".into(), json!(false));
                }
                self.connect(e, "circuit_green", ie, "circuit_green");
                self.set_condition(ie, &Sig::new("item", &item), "≥", 2.0 * back[&item]);
            }
        }
        Ok(())
    }

    /// Whether a tile is one a machine places its results on itself (on_drop_tile: vector_to_place_result).
    pub(in crate::model) fn on_drop_tile(&self, x: f64, y: f64) -> bool {
        self.s.ents.iter().any(|m| {
            if !m.valid || !["assembling-machine", "furnace", "mining-drill"].contains(&m.kind.as_str()) {
                return false;
            }
            let Some(v) = self.protos.entities.get(&m.name).and_then(|p| p.place_result) else { return false };
            if v.0 == 0.0 && v.1 == 0.0 {
                return false;
            }
            let r = super::super::protos::rotate(v, m.dir);
            (m.pos.0 + r.0).floor() == x.floor() && (m.pos.1 + r.1).floor() == y.floor()
        })
    }

    /// params.relief_exits: one filter inserter out of each machine with a product that could stop it and another
    /// used product, into a chest of its own (the check's emptied steel chest), and a decider per such product on a
    /// red wire from the machine, sending that product's signal to the inserter (green) while it stands at its limit
    /// and another used product is under its own.
    pub(super) fn relief_exits(&mut self) -> Result<()> {
        let mut used_by: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
        for k in 0..self.machines.len() {
            let u = self.unit(self.machines[k].e);
            if let Some(r) = self.recipe_of_machine(k) {
                for ing in &r.ingredients {
                    used_by.entry(ing.name.clone()).or_default().insert(u);
                }
            }
        }
        // Against the machine's north, east, south and west sides, the inserter facing away from it.
        let sides: [(i64, i64, u8); 4] = [(0, -1, 8), (1, 0, 12), (0, 1, 0), (-1, 0, 4)];
        let targets = self.param_list("targets");
        let exit_catalyst = self.param("exit_catalyst").is_some();
        let void_except: BTreeSet<String> = self
            .params
            .get("void_except")
            .and_then(|v| v.as_object())
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        let in_crafting = self.param("pull_built").is_some()
            || self.param("relief_demand").is_some()
            || self.param("circuit").is_some();
        let areas = self.powered_areas();
        let mut rx_chests = vec![];
        let mut rx_done: LuaSet<u64> = LuaSet::default();
        for k in 0..self.machines.len() {
            let Some(r) = self.recipe_of_machine(k).cloned() else { continue };
            let e = self.machines[k].e;
            let unit = self.unit(e);
            let own: BTreeMap<String, f64> = r.ingredients.iter().map(|g| (g.name.clone(), g.amount)).collect();
            let used = |n: &str| used_by.get(n).is_some_and(|u| u.iter().any(|&x| x != unit));
            let (mut items, mut all, mut any_used) = (vec![], vec![], false);
            for p in &r.products {
                // (params.exit_catalyst: a catalyst too, once its input holds what the inserters put in and its
                // output stands at its limit.)
                if own.contains_key(&p.name) && !(exit_catalyst && p.type_ == "item") {
                    continue;
                }
                let amount = p.mean_amount();
                let mut c: Option<Product> = None;
                let is_item = p.type_ == "item";
                if is_item {
                    let stack = self.protos.items.get(&p.name).map(|x| x.stack as f64).unwrap_or(100.0);
                    let rl = self.relief_limit(e, r.energy);
                    let mut limit = 1f64.max((rl * amount * p.chance()).ceil().min(stack - amount.ceil() + 1.0));
                    if let Some(&oa) = own.get(&p.name) {
                        // (A pure catalyst, as much back as in: its output limit and one craft's worth in the input;
                        // one with a gain keeps the full input's worth.)
                        let net = amount * p.chance() - oa;
                        if net.abs() < 1e-9 || self.param("exit_catalyst_all").is_some() {
                            limit += oa;
                        } else {
                            limit += rl * oa;
                        }
                    }
                    c = Some(Product { name: p.name.clone(), signal: Sig::new("item", &p.name), limit, used: false });
                } else {
                    for b in 0..self.s.ents[e].boxes.len() {
                        if self.production_type(e, b) == "output"
                            && self.s.ents[e].boxes[b].filter.as_deref() == Some(&p.name)
                        {
                            let cap = self.s.ents[e].boxes[b].capacity;
                            c = Some(Product {
                                name: p.name.clone(),
                                signal: Sig::new("fluid", &p.name),
                                limit: 1f64.max((cap - amount).floor() + 1.0),
                                used: false,
                            });
                        }
                    }
                }
                if let Some(mut c) = c {
                    c.used = used(&p.name);
                    any_used |= c.used;
                    if is_item {
                        items.push(all.len());
                    }
                    all.push(c);
                }
            }
            let mut jobs: Vec<(usize, Vec<Cond>)> = vec![];
            for &pi in &items {
                let p = &all[pi];
                let mut conds = vec![];
                let cond = |s: &Sig, cmp: &'static str, k: f64, ct: Option<&'static str>| Cond {
                    first: s.clone(),
                    comparator: cmp,
                    constant: k,
                    nets: None,
                    compare_type: ct,
                };
                // (A loop's carrier stays, and so does what the factory is for.)
                if void_except.contains(&p.name) || targets.contains(&p.name) {
                } else if !any_used {
                    conds.push(cond(&p.signal, ">=", p.limit, None));
                } else {
                    for q in &all {
                        if q.used && q.name != p.name {
                            conds.push(cond(&p.signal, ">=", p.limit, Some("or")));
                            conds.push(cond(&q.signal, "<", q.limit, Some("and")));
                        }
                    }
                }
                if !conds.is_empty() {
                    jobs.push((pi, conds));
                }
            }
            if jobs.is_empty() {
                continue;
            }
            // The inserter on a free tile against the machine with a free tile behind it for the chest.
            let bb = self.s.ents[e].bbox;
            let (x0, y0) = ((bb[0] + 0.5).floor() as i64, (bb[1] + 0.5).floor() as i64);
            let (x1, y1) = ((bb[2] - 0.5).ceil() as i64 - 1, (bb[3] - 0.5).ceil() as i64 - 1);
            let (mut ins, mut chest) = (None, None);
            let fi = self.protos.entity("fast-inserter")?;
            let ic = self.protos.entity("infinity-chest")?;
            'sides: for sd in sides {
                let (from, to) = if sd.0 != 0 { (y0, y1) } else { (x0, x1) };
                for kk in from..=to {
                    let ix = if sd.0 > 0 {
                        x1 + 1
                    } else if sd.0 < 0 {
                        x0 - 1
                    } else {
                        kk
                    };
                    let iy = if sd.1 > 0 {
                        y1 + 1
                    } else if sd.1 < 0 {
                        y0 - 1
                    } else {
                        kk
                    };
                    let ip = (ix as f64 + 0.5, iy as f64 + 0.5);
                    let cp = ((ix + sd.0) as f64 + 0.5, (iy + sd.1) as f64 + 0.5);
                    if !(self.s.can_place(self.protos, fi, ip, sd.2)
                        && self.s.can_place(self.protos, ic, cp, 0)
                        && !self.on_drop_tile(ip.0, ip.1)
                        && !self.on_drop_tile(cp.0, cp.1))
                    {
                        continue;
                    }
                    let i = self.create("fast-inserter", ip, sd.2)?;
                    if !self.powered(i, &areas) {
                        self.s.destroy(i);
                        continue;
                    }
                    ins = Some(i);
                    chest = Some(self.create("infinity-chest", cp, 0)?);
                    break 'sides;
                }
            }
            let (Some(ins), Some(chest)) = (ins, chest) else {
                self.warnings.push(format!(
                    "no room for a relief exit at {} at {:?}",
                    self.s.ents[e].name, self.machines[k].pos
                ));
                continue;
            };
            // (A plain chest in its place, emptied and counted by the check.)
            let cpos = self.s.ents[chest].pos;
            self.s.destroy(chest);
            let steel = self.create("steel-chest", cpos, 0)?;
            rx_chests.push(self.unit(steel));
            self.s.ents[ins].use_filters = true;
            self.control(ins).insert("set_filters".into(), json!(true));
            {
                let c = self.control(e);
                c.insert("read_contents".into(), json!(true));
                c.insert("in_crafting".into(), json!(in_crafting));
            }
            let mut placed = 0;
            let ipos = self.s.ents[ins].pos;
            for (pi, conds) in &jobs {
                let mut found = false;
                'rings: for ring in 1i64..=6 {
                    for dx in -ring..=ring {
                        for dy in -ring..=ring {
                            if dx.abs() != ring && dy.abs() != ring {
                                continue;
                            }
                            for dir in [NORTH, EAST] {
                                let pos = (
                                    ipos.0 + dx as f64 + if dir == EAST { 0.5 } else { 0.0 },
                                    ipos.1 + dy as f64 + if dir == NORTH { 0.5 } else { 0.0 },
                                );
                                let Some(c) = self.try_place("decider-combinator", pos, dir) else { continue };
                                if self.powered(c, &areas) && self.can_wire_reach(c, e) && self.can_wire_reach(c, ins) {
                                    self.connect(c, "combinator_input_red", e, "circuit_red");
                                    self.connect(c, "combinator_output_green", ins, "circuit_green");
                                    self.set_decider(c, conds, std::slice::from_ref(&all[*pi].signal));
                                    found = true;
                                    break 'rings;
                                }
                                self.s.destroy(c);
                            }
                        }
                    }
                }
                if found {
                    placed += 1;
                }
            }
            if placed == jobs.len() {
                rx_done.add(unit);
            }
        }
        if !rx_chests.is_empty() {
            self.extra.insert("rx_chests".into(), json!(rx_chests));
        }
        let done: Vec<u64> = rx_done.keys();
        if !done.is_empty() {
            self.extra.insert("rx_done".into(), json!(done));
        }
        Ok(())
    }
}
