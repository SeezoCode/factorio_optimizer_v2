//! Port of the check's flow-control parts built from real entities (mods/factorio-optimizer-verify/control.lua
//! `start`, after its records, up to the export): the belt networks and who feeds whom, then
//!  * params.circuit (level L1c): a flow combinator beside each machine running the flow program on its wires, with
//!    share counters where a product goes onto several belts by plan;
//!  * params.pull_built (L1), with params.relief_built and its demand deciders: deciders on wires over the poles;
//!  * params.self_exit_built (L1): an exit carrying an item its machine gives back works only while it holds two
//!    crafts' worth;
//!  * params.relief_exits (L1, L1c): an inserter, a chest and deciders at each machine with a product that could stop
//!    it and another used product;
//!  * params.reserve_built (L1): gates past a loop's last user on each belt, which the check sets from the tenth
//!    second of its run on (reserve.rs: here from the start, unless [super::Options::reserve_gates] is off).
//!
//! The check's helper poles (medium poles set toward the factory's poles where a port's belt reaches none) are set
//! where find_non_colliding_position puts them (game.rs).
//!
//! Each part places its entities where the game does (ring searches around the machine, tried in the game's order,
//! each trial taking a unit number), wires them as the game lets it (game.rs: wire reach, power) and walks the check's
//! Lua tables in the game's `pairs` order, so that the signals, the cells' plans and the export's entity order come
//! out as the game's.

mod circuit;
mod exits;
mod reserve;

use super::check::{Builder, CRAFTERS};
use super::game::{LuaMap, LuaSet};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const NORTH: u8 = 0;
pub(super) const EAST: u8 = 4;
pub(super) const BELTS: [&str; 3] = ["transport-belt", "underground-belt", "splitter"];

/// A machine's inserter onto a belt network (run.outs).
#[derive(Clone, Debug)]
pub struct Out {
    pub e: usize,
    pub m: usize,
    pub net: u64,
}

/// The check's belt-network records (run.net_of, feeds, outs, pick_belts, ins_net, into, hands, onto), by unit
/// number as the check keys them.
#[derive(Default, Debug)]
pub struct Records {
    pub net_of: BTreeMap<u64, u64>,
    pub feeds: LuaMap<u64, LuaSet<u64>>,
    pub outs: Vec<Out>,
    pub pick_belts: BTreeSet<u64>,
    pub ins_net: BTreeMap<u64, u64>,
    pub into: BTreeMap<u64, Vec<usize>>,
    pub hands: LuaMap<u64, LuaSet<u64>>,
    pub onto: LuaMap<u64, LuaMap<u64, LuaSet<String>>>,
}

/// A signal (SignalID).
#[derive(Clone, Debug, PartialEq)]
pub struct Sig {
    pub t: String,
    pub name: String,
}

impl Sig {
    fn new(t: &str, name: &str) -> Sig {
        Sig { t: t.to_string(), name: name.to_string() }
    }
    fn virt(name: &str) -> Sig {
        Sig::new("virtual", name)
    }
    /// The flow program's key for it ("item/iron-plate").
    pub fn key(&self) -> String {
        format!("{}/{}", self.t, self.name)
    }
    fn json(&self) -> Value {
        json!({"type": self.t, "name": self.name})
    }
}

/// A product of a machine as a decider or a cell sees it (products_of).
#[derive(Clone, Debug)]
pub(super) struct Prod {
    name: String,
    fluid: bool,
    signal: Sig,
    limit: f64,
    demand: Vec<Sig>,
    segs: LuaSet<u64>,
    amount: Option<f64>,
    used: bool,
    any_used: bool,
}

/// The relief/pull/circuit build's state (the check's `rb` and its locals).
pub(super) struct Rb {
    with_demand: bool,
    /// Every pole, in the game's order (a search of the surface; helper poles join as they are set).
    poles: Vec<usize>,
    /// The poles there were when the build began (the check's `poles`): a helper chain heads for the nearest.
    first_poles: Vec<usize>,
    /// Helper poles not yet joined to a pole of the factory (a chain still looking): no wire ends on them.
    loose: BTreeSet<usize>,
    /// The helper poles set (rb.helper_poles).
    helper_poles: usize,
    pool: Vec<Sig>,
    next_name: usize,
    used_by: LuaMap<String, LuaSet<u64>>,
    dsig: BTreeMap<String, Sig>,
    areas: Vec<[f64; 4]>,
}

impl Rb {
    fn new_signal(&mut self) -> Option<Sig> {
        self.next_name += 1;
        self.pool.get(self.next_name - 1).cloned()
    }
}

/// A decider condition as the check sets it.
#[derive(Clone, Debug)]
pub(super) struct Cond {
    first: Sig,
    comparator: &'static str,
    constant: f64,
    nets: Option<(bool, bool)>,
    compare_type: Option<&'static str>,
}

fn nets_json(n: (bool, bool)) -> Value {
    json!({"red": n.0, "green": n.1})
}

/// A comparator as the game reads it back: ">=" as "≥", "<=" as "≤", "!=" as "≠".
fn comparator(c: &str) -> &str {
    match c {
        ">=" => "≥",
        "<=" => "≤",
        "!=" => "≠",
        _ => c,
    }
}

impl Builder<'_> {
    fn unit(&self, i: usize) -> u64 {
        self.s.ents[i].id
    }

    fn kind(&self, i: usize) -> &str {
        &self.s.ents[i].kind
    }

    fn is_crafter(&self, i: usize) -> bool {
        CRAFTERS.contains(&self.kind(i))
    }

    /// The machine's recipe, or the one the plan gave it (`e.get_recipe() or prototypes.recipe[m.plan_recipe]`).
    fn recipe_of_machine(&self, k: usize) -> Option<&'_ fo_core::data::data_model::Recipe> {
        let m = &self.machines[k];
        if !self.s.ents[m.e].valid {
            return None;
        }
        self.s.ents[m.e].recipe.as_deref().or(m.plan_recipe.as_deref()).and_then(|r| self.data.recipes.get(r))
    }

    /// A circuit wire between two connectors (LuaWireConnector::connect_to); false where it is there already. A belt's
    /// connector, asked for with or_create, gives it a control behaviour (reading in pulses until set).
    pub fn connect(&mut self, a: usize, ca: &'static str, b: usize, cb: &'static str) -> bool {
        if self.s.ents[a].wires.iter().any(|w| w.0 == ca && w.1 == (b, cb)) {
            return false;
        }
        self.s.ents[a].wires.push((ca, (b, cb)));
        self.s.ents[b].wires.push((cb, (a, ca)));
        for x in [a, b] {
            if BELTS.contains(&self.kind(x)) {
                self.control(x);
            }
        }
        true
    }

    fn disconnect(&mut self, a: usize, ca: &'static str, b: usize, cb: &'static str) {
        self.s.ents[a].wires.retain(|w| !(w.0 == ca && w.1 == (b, cb)));
        self.s.ents[b].wires.retain(|w| !(w.0 == cb && w.1 == (a, ca)));
    }

    /// The entity's control behaviour as the export reads it back, made where it has none
    /// (get_or_create_control_behavior: a machine counts the craft in hand by default, a belt reads in pulses).
    fn control(&mut self, i: usize) -> &mut Map<String, Value> {
        let kind = self.s.ents[i].kind.clone();
        let c = self.s.ents[i].control.get_or_insert_with(Map::new);
        if CRAFTERS.contains(&kind.as_str()) && !c.contains_key("in_crafting") {
            c.insert("in_crafting".into(), json!(true));
        }
        if BELTS.contains(&kind.as_str()) && !c.contains_key("read_mode") {
            c.insert("read_mode".into(), json!(0));
        }
        c
    }

    fn set_condition(&mut self, i: usize, sig: &Sig, comparator: &str, constant: f64) {
        let c = self.control(i);
        c.insert("enable".into(), json!(true));
        c.insert(
            "condition".into(),
            json!({"first": sig.json(), "constant": constant, "comparator": self::comparator(comparator)}),
        );
    }

    /// The belt networks (belts joined through their neighbours and undergrounds; the root of a union is the root of
    /// the side it hands on to) and, by each inserter's pickup and drop positions, what feeds what.
    pub fn belt_records(&mut self) {
        let belts = self.game_order(|i| BELTS.contains(&self.kind(i)));
        let mut parent: BTreeMap<u64, u64> = belts.iter().map(|&b| (self.unit(b), self.unit(b))).collect();
        fn find(p: &mut BTreeMap<u64, u64>, mut x: u64) -> u64 {
            while p[&x] != x {
                let gp = p[&p[&x]];
                p.insert(x, gp);
                x = gp;
            }
            x
        }
        let union = |p: &mut BTreeMap<u64, u64>, a: u64, c: u64| {
            if p.contains_key(&a) && p.contains_key(&c) {
                let (ra, rc) = (find(p, a), find(p, c));
                if ra != rc {
                    p.insert(ra, rc);
                }
            }
        };
        for &b in &belts {
            let links = self.belts.get(&b).cloned().unwrap_or_default();
            for o in links.outputs {
                union(&mut parent, self.unit(b), self.unit(o));
            }
            if self.kind(b) == "underground-belt" {
                if let Some(u) = links.ug_pair {
                    union(&mut parent, self.unit(b), self.unit(u));
                }
            }
        }
        let mut rec = Records::default();
        let units: Vec<u64> = parent.keys().copied().collect();
        for u in units {
            let r = find(&mut parent, u);
            rec.net_of.insert(u, r);
        }
        // What is at an inserter's pickup or drop position (right after the build its targets are not set yet).
        let at = |b: &Builder, p: (f64, f64)| -> Option<usize> {
            let mut found = b.s.around(p);
            found.sort_by_key(|&i| super::game::order_key(&b.s.ents[i].bbox, b.s.ents[i].id));
            found.into_iter().find(|&x| BELTS.contains(&b.kind(x)) || b.is_crafter(x))
        };
        for &ie in &self.inserters.clone() {
            let d = at(self, self.drop_position(ie));
            let pk = at(self, self.pickup_position(ie));
            let (du, pu) = (d.map(|x| self.unit(x)), pk.map(|x| self.unit(x)));
            if let (Some(d), Some(pk), Some(du), Some(pu)) = (d, pk, du, pu) {
                if let Some(&n) = rec.net_of.get(&pu) {
                    rec.feeds.at(du).add(n);
                }
                if let Some(&n) = rec.net_of.get(&du) {
                    if self.is_crafter(pk) {
                        rec.outs.push(Out { e: ie, m: pk, net: n });
                    }
                }
                if self.is_crafter(d) {
                    if let Some(&n) = rec.net_of.get(&pu) {
                        rec.pick_belts.insert(pu);
                        rec.ins_net.insert(self.unit(ie), n);
                    }
                }
                if self.is_crafter(d) && self.is_crafter(pk) {
                    rec.hands.at(pu).add(du);
                }
            }
            if let (Some(d), Some(du)) = (d, du) {
                if self.is_crafter(d) {
                    rec.into.entry(du).or_default().push(ie);
                }
            }
        }
        // What each machine drops onto each belt network: its filtered inserters' items, or everything it makes.
        for o in rec.outs.clone() {
            let e = &self.s.ents[o.e];
            let items = rec.onto.at(self.unit(o.m)).at(o.net);
            let mut filtered = false;
            if e.use_filters {
                for f in &e.filters {
                    filtered = true;
                    items.add(f.clone());
                }
            }
            if !filtered {
                items.add("*".to_string());
            }
        }
        self.rec = rec;
    }

    /// The flow-control parts the params ask for, in the check's order.
    pub fn flow_control(&mut self) -> Result<()> {
        self.belt_records();
        if self.param("relief_built").is_some() || self.param("pull_built").is_some() || self.param("circuit").is_some()
        {
            self.relief_pull_circuit()?;
        }
        if self.param("self_exit_built").is_some() {
            self.self_exits()?;
        }
        if self.param("relief_exits").is_some() {
            self.relief_exits()?;
        }
        if self.opts.reserve_gates && self.param("reserve_built").is_some() {
            self.reserve_gates();
        }
        Ok(())
    }

    fn poles_in_order(&self) -> Vec<usize> {
        self.game_order(|i| self.kind(i) == "electric-pole")
    }

    /// The pole nearest [e] that its connector reaches (the check's to_pole), wired to [e]'s [conn] on the pole's
    /// [color] connector when [wire].
    fn wire_to_pole(&mut self, rb: &Rb, e: usize, conn: &'static str, color: &'static str, wire: bool) -> bool {
        // (The check asks for the connector with or_create: a belt has a control behaviour from then on, wired or
        // not. Measured: a port's belt no pole or helper pole reached reads back with one, reading in pulses.)
        if BELTS.contains(&self.kind(e)) {
            self.control(e);
        }
        let pe = self.s.ents[e].pos;
        let mut best: Option<(usize, f64)> = None;
        for &p in &rb.poles {
            if p == e || rb.loose.contains(&p) || !self.s.ents[p].valid {
                continue;
            }
            let pp = self.s.ents[p].pos;
            let d = (pp.0 - pe.0).powi(2) + (pp.1 - pe.1).powi(2);
            if d > 24.0 * 24.0 || !self.can_wire_reach(e, p) {
                continue;
            }
            if best.is_none_or(|(_, bd)| d < bd) {
                best = Some((p, d));
            }
        }
        // (Wired, the answer is connect_to's: false where that wire was there already.)
        match best {
            Some((p, _)) if wire => self.connect(e, conn, p, color),
            Some(_) => true,
            None => false,
        }
    }

    /// The check's wire_to_network: [e] wired to the nearest pole it reaches. Where none does (a port's belt at the
    /// factory's edge is often out of reach: a belt's wire spans 9 tiles), medium poles are set toward the nearest of
    /// the poles there were at the start, 7 tiles at a time (each where find_non_colliding_position puts it, within
    /// 2.5 tiles), up to six, each wired on from the last, until one reaches a pole of the factory.
    fn wire_to_network(&mut self, rb: &mut Rb, e: usize, conn: &'static str, color: &'static str) -> bool {
        if self.wire_to_pole(rb, e, conn, color, true) {
            return true;
        }
        let pe = self.s.ents[e].pos;
        let mut target: Option<(usize, f64)> = None;
        for &p in &rb.first_poles {
            if !self.s.ents[p].valid {
                continue;
            }
            let pp = self.s.ents[p].pos;
            let d = (pp.0 - pe.0).powi(2) + (pp.1 - pe.1).powi(2);
            if target.is_none_or(|(_, td)| d < td) {
                target = Some((p, d));
            }
        }
        let Some((target, _)) = target else { return false };
        let tp = self.s.ents[target].pos;
        let (mut prev, mut prev_conn, mut at) = (e, conn, pe);
        let mut chain = vec![];
        for _ in 0..6 {
            let (dx, dy) = (tp.0 - at.0, tp.1 - at.1);
            let len = (dx * dx + dy * dy).sqrt();
            let hop = len.min(7.0);
            let centre = (at.0 + dx / len * hop, at.1 + dy / len * hop);
            let Some(spot) = self.find_non_colliding_position("medium-electric-pole", centre, 2.5, 0.5) else { break };
            let Ok(np) = self.create("medium-electric-pole", spot, 0) else { break };
            self.helper_pole(rb, np);
            chain.push(np);
            rb.loose.insert(np);
            if !self.connect(prev, prev_conn, np, color) {
                break;
            }
            if self.wire_to_pole(rb, np, color, color, true) {
                for q in &chain {
                    rb.loose.remove(q);
                }
                return true;
            }
            (prev, prev_conn, at) = (np, color, self.s.ents[np].pos);
        }
        // (No chain reached: the check leaves the wire out too, and counts the part unwired.)
        false
    }

    /// A pole set by script joins the poles within its copper wire's reach (as one a player places does), and so
    /// their electric network: it powers its supply area from then on. As the game connects a pole: the nearest
    /// first, and none already wired to one it took (no triangles; measured on the game's blueprint of a built copy,
    /// a helper pole beside a pole and the substation that pole was wired to took that pole alone).
    fn helper_pole(&mut self, rb: &mut Rb, np: usize) {
        let at = self.s.ents[np].pos;
        let dist = |p: (f64, f64)| (p.0 - at.0).powi(2) + (p.1 - at.1).powi(2);
        let mut near: Vec<usize> =
            self.poles_in_order().into_iter().filter(|&q| q != np && self.can_wire_reach(np, q)).collect();
        near.sort_by(|&a, &b| dist(self.s.ents[a].pos).total_cmp(&dist(self.s.ents[b].pos)));
        for q in near {
            if self.s.ents[np].copper.iter().any(|&t| self.s.ents[t].copper.contains(&q)) {
                continue;
            }
            self.s.ents[np].copper.push(q);
            self.s.ents[q].copper.push(np);
        }
        rb.poles = self.poles_in_order();
        rb.areas = self.powered_areas();
        rb.helper_poles += 1;
    }

    /// A combinator of [name] placed by script where the game puts it, with a unit number of its own (a trial one
    /// taken back still used one up).
    fn try_place(&mut self, name: &str, pos: (f64, f64), dir: u8) -> Option<usize> {
        let p = self.protos.entities.get(name)?;
        let at = super::geom::snap(p, dir, pos);
        if !self.s.can_place(self.protos, p, at, dir) {
            return None;
        }
        self.create(name, pos, dir).ok()
    }

    /// The tiles of the ring [ring] around box [bb], in the check's order (x outer, y inner, the ring's edge only).
    fn ring(bb: &[f64; 4], ring: i64) -> Vec<(i64, i64)> {
        let (x0, y0) = (bb[0].floor() as i64 - ring, bb[1].floor() as i64 - ring);
        let (x1, y1) = (bb[2].ceil() as i64 + ring - 1, bb[3].ceil() as i64 + ring - 1);
        let mut out = vec![];
        for x in x0..=x1 {
            for y in y0..=y1 {
                if x == x0 || x == x1 || y == y0 || y == y1 {
                    out.push((x, y));
                }
            }
        }
        out
    }

    /// A decider beside machine [m] (place_decider): red in from the machine; with [green_in] green in from the poles;
    /// its output on the poles' wire of colour [out_color], or with [to_machine] on the machine's red wire.
    fn place_decider(
        &mut self,
        rb: &mut Rb,
        m: usize,
        green_in: bool,
        out_green: bool,
        to_machine: bool,
    ) -> Option<usize> {
        let bb = self.s.ents[m].bbox;
        let (out_conn, out_color) = if out_green {
            ("combinator_output_green", "circuit_green")
        } else {
            ("combinator_output_red", "circuit_red")
        };
        for ring in 1..=10 {
            for (x, y) in Self::ring(&bb, ring) {
                for dir in [NORTH, EAST] {
                    let pos =
                        if dir == NORTH { (x as f64 + 0.5, y as f64 + 1.0) } else { (x as f64 + 1.0, y as f64 + 0.5) };
                    let Some(d) = self.try_place("decider-combinator", pos, dir) else { continue };
                    let ok = self.powered(d, &rb.areas)
                        && self.can_wire_reach(d, m)
                        && (to_machine || self.wire_to_pole(rb, d, out_conn, out_color, false))
                        && (!green_in || self.wire_to_pole(rb, d, "combinator_input_green", "circuit_green", false));
                    if ok {
                        self.connect(d, "combinator_input_red", m, "circuit_red");
                        if to_machine {
                            self.connect(d, "combinator_output_red", m, "circuit_red");
                        } else {
                            self.wire_to_pole(rb, d, out_conn, out_color, true);
                        }
                        if green_in {
                            self.wire_to_pole(rb, d, "combinator_input_green", "circuit_green", true);
                        }
                        let with_demand = rb.with_demand;
                        let c = self.control(m);
                        c.insert("read_contents".into(), json!(true));
                        c.insert("in_crafting".into(), json!(with_demand));
                        return Some(d);
                    }
                    self.s.destroy(d);
                }
            }
        }
        None
    }

    /// A decider's parameters as the export reads them back (measured: a condition's comparator comes back in its
    /// one-character form and its compare_type as "or" where none was set; an output's constant of 1 does not come
    /// back at all).
    fn set_decider(&mut self, d: usize, conds: &[Cond], outs: &[Sig]) {
        let both = (true, true);
        let cs: Vec<Value> = conds
            .iter()
            .map(|c| {
                json!({"first": c.first.json(), "constant": c.constant, "comparator": comparator(c.comparator),
                    "compare_type": c.compare_type.unwrap_or("or"),
                    "first_nets": nets_json(c.nets.unwrap_or(both)), "second_nets": nets_json(both)})
            })
            .collect();
        let os: Vec<Value> =
            outs.iter().map(|s| json!({"signal": s.json(), "copy": false, "nets": nets_json(both)})).collect();
        let c = self.control(d);
        c.insert("parameters".into(), json!({"conditions": cs, "outputs": os}));
    }

    /// The pipe networks a machine's box [k] belongs to (box_segments): its own segment, or those of the pipes it
    /// connects to.
    fn box_segments(&self, i: usize, k: usize) -> Vec<u64> {
        if let Some(&s) = self.segs.of.get(&(i, k)) {
            return vec![s as u64 + 1];
        }
        let mut out = vec![];
        for l in self.links.get(&(i, k)).cloned().unwrap_or_default() {
            if let Some(&s) = self.segs.of.get(&(l.entity, l.box_index)) {
                out.push(s as u64 + 1);
            }
        }
        out
    }

    fn production_type(&self, i: usize, k: usize) -> String {
        let e = &self.s.ents[i];
        let p = &self.protos.entities[&e.name];
        p.fluidboxes.get(e.boxes[k].proto).map(|b| b.production_type.clone()).unwrap_or_default()
    }

    /// relief_limit: how many crafts' worth of a product in its output stops a machine taking ingredients.
    fn relief_limit(&self, i: usize, energy: f64) -> f64 {
        let p = &self.protos.entities[&self.s.ents[i].name];
        if p.place_result.is_some_and(|v| v.0 != 0.0 || v.1 != 0.0) {
            return 1.0;
        }
        let speed = self.crafting_speed(i);
        2f64.max((speed / energy).ceil() + 1.0)
    }

    /// The machine's crafting speed with its modules and beacons (LuaEntity::crafting_speed).
    fn crafting_speed(&self, i: usize) -> f64 {
        let p = &self.protos.entities[&self.s.ents[i].name];
        p.crafting_speed.unwrap_or(1.0) * (1.0 + super::export::effects(self, i).0)
    }

    /// One machine's products as a decider sees them (products_of).
    fn products_of(&self, rb: &Rb, k: usize, heated: bool) -> Vec<Prod> {
        let e = self.machines[k].e;
        let unit = self.unit(e);
        let Some(r) = self.recipe_of_machine(k) else { return vec![] };
        let own: BTreeSet<&str> = r.ingredients.iter().map(|g| g.name.as_str()).collect();
        let used = |name: &str| rb.used_by.get(&name.to_string()).is_some_and(|u| u.keys().iter().any(|&x| x != unit));
        let purpose: Option<BTreeSet<String>> = if self.param("relief_main").is_some() {
            self.params.get("purpose").and_then(|p| p.get(&r.name)).map(|p| {
                p.as_object()
                    .map(|o| o.iter().filter(|(_, v)| v.as_bool() == Some(true)).map(|(k, _)| k.clone()).collect())
                    .unwrap_or_default()
            })
        } else {
            None
        };
        let onto = self.rec.onto.get(&unit);
        let mut list = vec![];
        for p in &r.products {
            if own.contains(p.name.as_str()) && !(heated && p.type_ == "fluid" && p.temperature.is_some()) {
                continue;
            }
            let amount = p.mean_amount();
            let mut c: Option<Prod> = None;
            if p.type_ == "item" {
                let stack = self.protos.items.get(&p.name).map(|x| x.stack as f64).unwrap_or(100.0);
                let limit = 1f64.max(
                    (self.relief_limit(e, r.energy) * amount * p.chance()).ceil().min(stack - amount.ceil() + 1.0),
                );
                let mut demand = vec![];
                for (net, its) in onto.map(|o| o.pairs()).unwrap_or_default() {
                    if its.contains(&p.name) || its.contains(&"*".to_string()) {
                        if let Some(s) = rb.dsig.get(&format!("i:{}:{}", p.name, net)) {
                            demand.push(s.clone());
                        }
                    }
                }
                if let Some(s) = rb.dsig.get(&format!("h:{}:{}", p.name, unit)) {
                    demand.push(s.clone());
                }
                c = Some(Prod {
                    name: p.name.clone(),
                    fluid: false,
                    signal: Sig::new("item", &p.name),
                    limit,
                    demand,
                    segs: LuaSet::default(),
                    amount: None,
                    used: false,
                    any_used: false,
                });
            } else {
                let boxes = self.s.ents[e].boxes.len();
                for pass in 0..2 {
                    for b in 0..boxes {
                        let flt = self.s.ents[e].boxes[b].filter.clone();
                        let out = self.production_type(e, b) == "output";
                        let fits = if pass == 0 {
                            out && flt.as_deref() == Some(&p.name)
                        } else {
                            out && flt.is_none() && c.is_none()
                        };
                        if !fits {
                            continue;
                        }
                        let cap = self.s.ents[e].boxes[b].capacity;
                        let x = c.get_or_insert_with(|| Prod {
                            name: p.name.clone(),
                            fluid: true,
                            signal: Sig::new("fluid", &p.name),
                            limit: 1f64.max((cap - amount).floor() + 1.0),
                            demand: vec![],
                            segs: LuaSet::default(),
                            amount: Some(amount),
                            used: false,
                            any_used: false,
                        });
                        for seg in self.box_segments(e, b) {
                            x.segs.add(seg);
                            if let Some(s) = rb.dsig.get(&format!("f:{}:{}", p.name, seg)) {
                                x.demand.push(s.clone());
                            }
                        }
                    }
                    if c.is_some() {
                        break;
                    }
                }
            }
            if let Some(mut c) = c {
                c.any_used = used(&p.name);
                c.used = c.any_used && purpose.as_ref().is_none_or(|s| s.contains(&p.name));
                list.push(c);
            }
        }
        list
    }

    /// The conditions under which products [ps] of a machine are let out (conditions).
    fn conditions(&self, rb: &Rb, ps: &[Prod], all: &[Prod]) -> Vec<Cond> {
        let red = Some((true, false));
        let green = Some((false, true));
        let any_used = all.iter().any(|q| q.any_used);
        let mut out = vec![];
        let c = |s: &Sig, cmp: &'static str, k: f64, nets, ct| Cond {
            first: s.clone(),
            comparator: cmp,
            constant: k,
            nets,
            compare_type: Some(ct),
        };
        for p in ps {
            if !any_used {
                out.push(c(&p.signal, ">=", p.limit, red, "or"));
                continue;
            }
            for q in all {
                if !q.used || q.name == p.name {
                    continue;
                }
                if !rb.with_demand {
                    out.push(c(&p.signal, ">=", p.limit, red, "or"));
                    out.push(c(&q.signal, "<", q.limit, red, "and"));
                } else {
                    for d in &q.demand {
                        out.push(c(&p.signal, ">=", p.limit, red, "or"));
                        out.push(c(&q.signal, "<", q.limit, red, "and"));
                        out.push(c(d, ">", 0.0, green, "and"));
                    }
                }
            }
        }
        out
    }

    /// params.relief_built, params.pull_built and params.circuit (they share the poles' wires, the signal pool and
    /// the decider placement).
    fn relief_pull_circuit(&mut self) -> Result<()> {
        let with_demand = self.param("relief_demand").is_some() || self.param("pull_built").is_some();
        // Every pole gets a red and a green wire along its copper ones.
        let poles = self.poles_in_order();
        for &p in &poles {
            for q in self.s.ents[p].copper.clone() {
                if self.s.ents[q].valid && self.kind(q) == "electric-pole" && self.unit(q) > self.unit(p) {
                    self.connect(p, "circuit_red", q, "circuit_red");
                    self.connect(p, "circuit_green", q, "circuit_green");
                }
            }
        }
        // The signal pool: items by name; with params.circuit then fluids, virtual signals and recipes.
        let mut names: Vec<&String> = self.protos.items.iter().filter(|(_, it)| !it.hidden).map(|(n, _)| n).collect();
        names.sort();
        let mut pool: Vec<Sig> = names.into_iter().map(|n| Sig::new("item", n)).collect();
        if self.param("circuit").is_some() {
            let mut more: Vec<Sig> = vec![];
            more.extend(self.protos.fluids.iter().filter(|(_, f)| !f.hidden).map(|(n, _)| Sig::new("fluid", n)));
            more.extend(
                self.protos.virtual_signals.iter().filter(|(_, v)| !v.0 && !v.1).map(|(n, _)| Sig::new("virtual", n)),
            );
            more.extend(self.protos.recipes_shown.iter().map(|n| Sig::new("recipe", n)));
            more.sort_by(|a, b| format!("{}{}", a.t, a.name).cmp(&format!("{}{}", b.t, b.name)));
            pool.extend(more);
        }
        let mut used_by: LuaMap<String, LuaSet<u64>> = LuaMap::default();
        for k in 0..self.machines.len() {
            let unit = self.unit(self.machines[k].e);
            if let Some(r) = self.recipe_of_machine(k) {
                for ing in &r.ingredients {
                    used_by.at(ing.name.clone()).add(unit);
                }
            }
        }
        let mut rb = Rb {
            with_demand,
            first_poles: poles.clone(),
            poles,
            loose: BTreeSet::new(),
            helper_poles: 0,
            pool,
            next_name: 0,
            used_by,
            dsig: BTreeMap::new(),
            areas: self.powered_areas(),
        };
        // Demand: a signal for each (item, belt network), (fluid, pipe network) and (item, maker handing it over).
        let mut hands_to: LuaMap<u64, LuaSet<u64>> = LuaMap::default();
        for (maker, users) in self.rec.hands.pairs() {
            for (u, _) in users.pairs() {
                hands_to.at(*u).add(*maker);
            }
        }
        if with_demand {
            for k in 0..self.machines.len() {
                let e = self.machines[k].e;
                let unit = self.unit(e);
                let Some(r) = self.recipe_of_machine(k).cloned() else { continue };
                for ing in &r.ingredients {
                    let mut keys: Vec<String> = vec![];
                    let mut add = |s: String| {
                        if !keys.contains(&s) {
                            keys.push(s)
                        }
                    };
                    if ing.type_ == "fluid" {
                        for b in 0..self.s.ents[e].boxes.len() {
                            if self.s.ents[e].boxes[b].filter.as_deref() == Some(&ing.name)
                                && self.production_type(e, b) != "output"
                            {
                                for seg in self.box_segments(e, b) {
                                    add(format!("f:{}:{}", ing.name, seg));
                                }
                            }
                        }
                    } else {
                        for net in self.rec.feeds.get(&unit).map(|f| f.keys()).unwrap_or_default() {
                            add(format!("i:{}:{}", ing.name, net));
                        }
                        for maker in hands_to.get(&unit).map(|f| f.keys()).unwrap_or_default() {
                            add(format!("h:{}:{}", ing.name, maker));
                        }
                    }
                    if keys.is_empty() {
                        continue;
                    }
                    let Some(d) = self.place_decider(&mut rb, e, false, true, false) else { continue };
                    let mut outs = vec![];
                    for key in keys {
                        if !rb.dsig.contains_key(&key) {
                            let s = rb.new_signal();
                            if let Some(s) = s {
                                rb.dsig.insert(key.clone(), s);
                            }
                        }
                        if let Some(s) = rb.dsig.get(&key) {
                            outs.push(s.clone());
                        }
                    }
                    let t = if ing.type_ == "fluid" { "fluid" } else { "item" };
                    let cond = Cond {
                        first: Sig::new(t, &ing.name),
                        comparator: "<",
                        constant: 1f64.max(ing.amount.ceil()),
                        nets: Some((true, false)),
                        compare_type: None,
                    };
                    self.set_decider(d, &[cond], &outs);
                }
            }
        }
        if self.param("relief_built").is_some() {
            self.relief_ports(&mut rb);
        }
        if self.param("pull_built").is_some() {
            self.pull(&mut rb);
        }
        if self.param("circuit").is_some() {
            self.circuit(&mut rb, &hands_to)?;
        }
        Ok(())
    }

    /// The belt a sink takes from (sink_belt): its loader's input, or a local sink's belt.
    fn sink_belt(&self, k: usize) -> Option<usize> {
        let s = &self.sinks[k];
        if let Some(b) = s.belt {
            return self.s.ents[b].valid.then_some(b);
        }
        let l = s.loader?;
        self.belts.get(&l).and_then(|x| x.inputs.first().copied())
    }

    /// params.relief_built: each overflow port's last belt enabled only while its own signal is on the red network,
    /// sent by a decider at each maker dropping onto that belt network a product it could be stopped by.
    fn relief_ports(&mut self, rb: &mut Rb) {
        for k in 0..self.sinks.len() {
            let s = &self.sinks[k];
            if !s.overflow || s.mixed {
                continue;
            }
            let Some(b) = self.sink_belt(k) else { continue };
            let Some(&net) = self.rec.net_of.get(&self.unit(b)) else { continue };
            let Some(sig) = rb.new_signal() else { continue };
            let mut deciders = 0;
            for m in 0..self.machines.len() {
                let e = self.machines[m].e;
                let items: Vec<String> = match self.rec.onto.get(&self.unit(e)).and_then(|o| o.get(&net)) {
                    Some(its) => its.keys(),
                    None => continue,
                };
                if self.recipe_of_machine(m).is_none() {
                    continue;
                }
                let all = self.products_of(rb, m, false);
                let ps: Vec<Prod> = all
                    .iter()
                    .filter(|c| !c.fluid && (items.contains(&c.name) || items.contains(&"*".to_string())))
                    .cloned()
                    .collect();
                let conds = self.conditions(rb, &ps, &all);
                if conds.is_empty() {
                    continue;
                }
                let Some(d) = self.place_decider(rb, e, rb.with_demand, false, false) else { continue };
                self.set_decider(d, &conds, std::slice::from_ref(&sig));
                deciders += 1;
            }
            if deciders > 0
                && self.kind(b) == "transport-belt"
                && self.wire_to_network(rb, b, "circuit_red", "circuit_red")
            {
                self.set_condition(b, &sig, ">", 0.0);
            }
        }
        // Fluid ports: a signal each, sent by a decider at every maker with an output box of that fluid on its pipes.
        for (g, fluid) in self.rgates.clone() {
            let Some(&seg) = self.segs.of.get(&(g, 0)) else { continue };
            let seg = seg as u64 + 1;
            let Some(sig) = rb.new_signal() else { continue };
            for m in 0..self.machines.len() {
                if self.recipe_of_machine(m).is_none() {
                    continue;
                }
                let all = self.products_of(rb, m, false);
                let ps: Vec<Prod> =
                    all.iter().filter(|c| c.fluid && c.name == fluid && c.segs.contains(&seg)).cloned().collect();
                if ps.is_empty() {
                    continue;
                }
                let conds = self.conditions(rb, &ps, &all);
                if conds.is_empty() {
                    continue;
                }
                let e = self.machines[m].e;
                if let Some(d) = self.place_decider(rb, e, rb.with_demand, false, false) {
                    self.set_decider(d, &conds, std::slice::from_ref(&sig));
                }
            }
        }
    }

    /// params.pull_built: each machine works only while its own signal is on its wire, sent by a decider beside it
    /// while any demand signal it can serve is on the poles' green wire.
    fn pull(&mut self, rb: &mut Rb) {
        let targets = self.param_list("targets");
        let go = Sig::virt("signal-R");
        for k in 0..self.machines.len() {
            let e = self.machines[k].e;
            let Some(r) = self.recipe_of_machine(k) else { continue };
            let free = r.products.iter().any(|p| targets.contains(&p.name));
            let mut conds = vec![];
            let mut seen = BTreeSet::new();
            let mut any_used = false;
            for c in self.products_of(rb, k, true) {
                any_used |= c.any_used;
                for d in c.demand {
                    if seen.insert(d.name.clone()) {
                        conds.push(Cond {
                            first: d,
                            comparator: ">",
                            constant: 0.0,
                            nets: Some((false, true)),
                            compare_type: Some("or"),
                        });
                    }
                }
            }
            if free || !any_used || conds.is_empty() {
                continue;
            }
            let Some(d) = self.place_decider(rb, e, true, false, true) else { continue };
            self.set_decider(d, &conds, std::slice::from_ref(&go));
            self.set_condition(e, &go, ">", 0.0);
        }
    }
}
