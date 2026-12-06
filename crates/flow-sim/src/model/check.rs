//! Port of the in-game check's build (tools/factorio-verify/control.lua `start`) up to its export: the blueprint
//! built where the game puts it, item requests fulfilled, power, then the check's own records and changes (loop
//! starters, warm start, sources and sinks at the loaders' chests, fluid drains, local sinks, overflow and target
//! marks, plain pipe ends under the relief rules). The layout's own circuit settings and wires come with the
//! blueprint ([control_from_blueprint]).

use super::belts::{self, BeltLinks, BELT_TYPES};
use super::fluids::{self, Link, Segments};
use super::geom::snap;
use super::protos::{list, Protos};
use super::surface::{Fluid, InfinityPipe, Surface};
use super::Options;
use anyhow::{anyhow, Result};
use fo_core::data::data_model::{Recipe, RootData};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const CRAFTERS: [&str; 3] = ["assembling-machine", "furnace", "rocket-silo"];

/// The check's params for parts a model built from a layout does not have (a model asked for with one says so in
/// its warnings): belt_hold's sensors and deciders (no level asks for it); the script rules of params.flow and the
/// robots of params.bots, which the simulator does not run from params either; and params.reserve_built's gates,
/// which the check builds from the tenth second of its run on, after the export. (params.real_voids is reported
/// where it would change a port: check_records.)
pub const NOT_BUILT: &[&str] = &["belt_hold", "flow", "bots", "robots_per_roboport", "reserve_built"];

/// The check's record of a machine (run.machines).
#[derive(Clone, Debug)]
pub struct MachineRec {
    pub e: usize,
    pub recipe: Option<String>,
    pub plan_recipe: Option<String>,
    pub pos: (f64, f64),
    pub flow: Option<Value>,
    pub cell: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub chest: usize,
    pub loader: usize,
    pub pos: (f64, f64),
    pub keep: Vec<(String, f64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Sink {
    pub chest: usize,
    pub loader: Option<usize>,
    pub gate: usize,
    pub belt: Option<usize>,
    pub pos: (f64, f64),
    pub overflow: bool,
    pub mixed: bool,
    pub local: bool,
    pub target: bool,
}

#[derive(Clone, Debug)]
pub struct Prime {
    pub e: usize,
    pub recipe: String,
}

/// The check's state while it builds (its `run`), with the surface.
pub struct Builder<'a> {
    pub protos: &'a Protos,
    pub data: &'a RootData,
    pub params: Value,
    pub opts: Options,
    pub s: Surface,
    pub links: BTreeMap<(usize, usize), Vec<Link>>,
    pub segs: Segments,
    pub belts: BTreeMap<usize, BeltLinks>,
    pub dx: f64,
    pub dy: f64,
    pub bp_entities: Vec<Value>,
    pub machines: Vec<MachineRec>,
    pub inserters: Vec<usize>,
    pub sources: Vec<Source>,
    pub sinks: Vec<Sink>,
    pub primes: Vec<Prime>,
    pub seeded: BTreeMap<String, f64>,
    pub warnings: Vec<String>,
    /// Top-level keys the check's later parts add to the export (budget, bootstrapped, rx_chests, ...).
    pub extra: Map<String, Value>,
    /// The check's belt-network records (control.rs).
    pub rec: super::control::Records,
    /// The poles the energy interfaces feed (one per electric network).
    pub hubs: Vec<usize>,
    /// The fluid ports made plain pipe ends under the relief rules, with their fluid (run.rgates).
    pub rgates: Vec<(usize, String)>,
}

fn round(v: f64, step: f64) -> f64 {
    (v / step + 0.5).floor() * step
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn text<'v>(v: &'v Value, k: &str) -> Option<&'v str> {
    v.get(k).and_then(|x| x.as_str())
}

fn names(v: Option<&Value>) -> Vec<String> {
    list(v).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
}

fn signal(v: Option<&Value>) -> Option<Value> {
    let v = v?;
    let name = text(v, "name")?;
    Some(serde_json::json!({"type": text(v, "type").unwrap_or("item"), "name": name}))
}

/// An entity's circuit settings from its blueprint control_behavior, as the export reads them back from the built
/// entity's control behaviour (only what is set: an enable condition, read contents and its mode, a machine's
/// include-in-crafting, an inserter's read hand and set filters).
pub fn control_from_blueprint(kind: &str, cb: &Value) -> Option<Map<String, Value>> {
    let mut c = Map::new();
    let flag = |k: &str| cb.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let enable = flag("circuit_enabled") || flag("circuit_enable_disable");
    if enable {
        c.insert("enable".into(), Value::Bool(true));
        let cond = cb.get("circuit_condition").cloned().unwrap_or(Value::Null);
        let mut m = Map::new();
        if let Some(s) = signal(cond.get("first_signal")) {
            m.insert("first".into(), s);
        }
        if let Some(s) = signal(cond.get("second_signal")) {
            m.insert("second".into(), s);
        }
        m.insert("constant".into(), serde_json::json!(num(&cond, "constant").unwrap_or(0.0)));
        m.insert("comparator".into(), serde_json::json!(text(&cond, "comparator").unwrap_or("<")));
        c.insert("condition".into(), Value::Object(m));
    }
    match kind {
        "transport-belt" | "underground-belt" | "splitter" => {
            if flag("circuit_read_hand_contents") || flag("read_contents") {
                c.insert("read_contents".into(), Value::Bool(true));
            }
            c.insert("read_mode".into(), serde_json::json!(num(cb, "circuit_contents_read_mode").unwrap_or(0.0)));
        }
        "assembling-machine" | "furnace" | "rocket-silo" => {
            if flag("read_contents") {
                c.insert("read_contents".into(), Value::Bool(true));
            }
            // (2.1 counts the craft in hand by default)
            c.insert(
                "in_crafting".into(),
                Value::Bool(cb.get("include_in_crafting").and_then(|x| x.as_bool()).unwrap_or(true)),
            );
        }
        "inserter" => {
            if flag("circuit_read_hand_contents") {
                c.insert("read_hand".into(), Value::Bool(true));
                c.insert("hand_mode".into(), serde_json::json!(num(cb, "circuit_hand_read_mode").unwrap_or(0.0)));
            }
            if flag("circuit_set_filters") {
                c.insert("set_filters".into(), Value::Bool(true));
            }
        }
        _ => {}
    }
    (!c.is_empty()).then_some(c)
}

fn add(t: &mut BTreeMap<String, f64>, k: &str, n: f64) {
    *t.entry(k.to_string()).or_insert(0.0) += n;
}

impl<'a> Builder<'a> {
    pub fn new(protos: &'a Protos, data: &'a RootData, params: Value, opts: Options) -> Builder<'a> {
        Builder {
            protos,
            data,
            params,
            s: Surface::new(opts.first_unit),
            opts,
            links: BTreeMap::new(),
            segs: Segments::default(),
            belts: BTreeMap::new(),
            dx: 0.0,
            dy: 0.0,
            bp_entities: vec![],
            machines: vec![],
            inserters: vec![],
            sources: vec![],
            sinks: vec![],
            primes: vec![],
            seeded: BTreeMap::new(),
            warnings: vec![],
            extra: Map::new(),
            rec: Default::default(),
            hubs: vec![],
            rgates: vec![],
        }
    }

    pub fn param(&self, k: &str) -> Option<&Value> {
        self.params.get(k).filter(|v| !v.is_null() && v.as_bool() != Some(false))
    }

    pub fn param_list(&self, k: &str) -> Vec<String> {
        names(self.params.get(k))
    }

    /// A position in blueprint coordinates (the check's bp_pos).
    pub fn bp_pos(&self, p: (f64, f64)) -> (f64, f64) {
        (round(p.0 - self.dx, 0.5), round(p.1 - self.dy, 0.5))
    }

    pub fn recipe(&self, name: &str) -> Option<&'a Recipe> {
        self.data.recipes.get(name)
    }

    /// Rebuilds the fluid links and segments after the surface changed, keeping what each box held.
    pub fn refresh_fluids(&mut self) {
        let mut held: BTreeMap<(usize, usize), Fluid> = BTreeMap::new();
        for &(i, b) in self.segs.of.keys() {
            if self.s.ents[i].valid && b < self.s.ents[i].boxes.len() {
                if let Some(f) = self.segs.fluid_of(&self.s, i, b) {
                    held.insert((i, b), f);
                }
            }
        }
        self.links = fluids::links(&self.s, self.protos);
        self.segs = Segments::build(&self.s, self.protos, &self.links);
        for sid in 0..self.segs.members.len() {
            let mut f: Option<Fluid> = None;
            for m in &self.segs.members[sid] {
                if let Some(h) = held.get(m) {
                    match &mut f {
                        None => f = Some(h.clone()),
                        Some(x) if x.name == h.name => x.amount += h.amount,
                        _ => {}
                    }
                }
            }
            self.segs.fluid[sid] = f;
        }
    }

    pub fn refresh_belts(&mut self) {
        self.belts = belts::link(&self.s, self.protos);
    }

    /// Places an entity built by the check (surface.create_entity), where the game puts it.
    pub fn create(&mut self, name: &str, pos: (f64, f64), dir: u8) -> Result<usize> {
        let p = self.protos.entity(name)?;
        let at = snap(p, dir, pos);
        let i = self.s.add(p, at, dir, false);
        let bx = fluids::boxes_for(p, self.data, None);
        self.s.ents[i].boxes = bx;
        Ok(i)
    }

    /// Builds the blueprint and runs the check's start up to its export.
    pub fn start(&mut self, bp: &Value) -> Result<()> {
        let ents: Vec<Value> = list(bp.get("entities")).into_iter().cloned().collect();
        if ents.is_empty() {
            return Err(anyhow!("the blueprint is empty"));
        }
        let tiles: Vec<Value> = list(bp.get("tiles")).into_iter().cloned().collect();
        let (mut minx, mut miny, mut maxx) = (f64::MAX, f64::MAX, f64::MIN);
        for e in &ents {
            let p = e.get("position").cloned().unwrap_or(Value::Null);
            let (x, y) = (num(&p, "x").unwrap_or(0.0), num(&p, "y").unwrap_or(0.0));
            minx = minx.min(x);
            miny = miny.min(y);
            maxx = maxx.max(x);
        }
        // Where the game puts the blueprint built at (0, 0): its centre (the middle of the tiles its entities and
        // tiles cover) on the tile at the origin.
        let (mut l, mut t, mut r, mut b) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for e in &ents {
            let name = text(e, "name").unwrap_or("");
            let p = e.get("position").cloned().unwrap_or(Value::Null);
            let (x, y) = (num(&p, "x").unwrap_or(0.0), num(&p, "y").unwrap_or(0.0));
            let dir = num(e, "direction").unwrap_or(0.0) as u8;
            let cb = self.protos.entities.get(name).map(|q| q.box_at(dir)).unwrap_or([-0.5, -0.5, 0.5, 0.5]);
            l = l.min(x + cb[0]);
            t = t.min(y + cb[1]);
            r = r.max(x + cb[2]);
            b = b.max(y + cb[3]);
        }
        for tl in &tiles {
            let p = tl.get("position").cloned().unwrap_or(Value::Null);
            let (x, y) = (num(&p, "x").unwrap_or(0.0), num(&p, "y").unwrap_or(0.0));
            l = l.min(x);
            t = t.min(y);
            r = r.max(x + 1.0);
            b = b.max(y + 1.0);
        }
        let cx = (l.floor() + r.ceil()) / 2.0;
        let cy = (t.floor() + b.ceil()) / 2.0;
        let (sx, sy) = (-cx.floor(), -cy.floor());
        // (the ghosts take their unit numbers first; tiles too)
        self.s.next_id += (ents.len() + tiles.len()) as u64;
        let mut gx = f64::MAX;
        let mut gy = f64::MAX;
        let mut by_number: BTreeMap<u64, usize> = BTreeMap::new();
        let mut proxies: Vec<(usize, Value)> = vec![];
        for e in &ents {
            let name = text(e, "name").unwrap_or("");
            let Some(p) = self.protos.entities.get(name) else {
                self.warnings.push(format!("no prototype for {}", name));
                continue;
            };
            let pos = e.get("position").cloned().unwrap_or(Value::Null);
            let at = (num(&pos, "x").unwrap_or(0.0) + sx, num(&pos, "y").unwrap_or(0.0) + sy);
            gx = gx.min(at.0);
            gy = gy.min(at.1);
            let dir = num(e, "direction").unwrap_or(0.0) as u8;
            let mirror = e.get("mirror").and_then(|x| x.as_bool()).unwrap_or(false);
            let i = self.s.add(p, at, dir, mirror);
            if let Some(n) = num(e, "entity_number") {
                by_number.insert(n as u64, i);
            }
            let x = &mut self.s.ents[i];
            x.recipe = text(e, "recipe").map(|s| s.to_string());
            x.tags = e.get("tags").cloned();
            x.io = text(e, "type").map(|s| s.to_string());
            x.use_filters = e.get("use_filters").and_then(|v| v.as_bool()).unwrap_or(false);
            x.filters = list(e.get("filters")).iter().filter_map(|f| text(f, "name").map(|s| s.to_string())).collect();
            x.filter_mode = text(e, "filter_mode").map(|s| s.to_string());
            if let Some(inf) = e.get("infinity_settings") {
                if p.kind == "infinity-pipe" {
                    if let Some(n) = text(inf, "name") {
                        x.infinity_pipe = Some(InfinityPipe {
                            name: n.to_string(),
                            mode: text(inf, "mode").unwrap_or("at-least").to_string(),
                            percentage: num(inf, "percentage").unwrap_or(0.0),
                            temperature: num(inf, "temperature"),
                        });
                    }
                } else {
                    x.infinity_filters = list(inf.get("filters"))
                        .iter()
                        .filter_map(|f| Some((text(f, "name")?.to_string(), num(f, "count").unwrap_or(0.0))))
                        .collect();
                }
            }
            x.splitter = (
                text(e, "input_priority").map(|s| s.to_string()),
                text(e, "output_priority").map(|s| s.to_string()),
                e.get("filter").and_then(|f| text(f, "name").or(f.as_str())).map(|s| s.to_string()),
            );
            x.control = e.get("control_behavior").and_then(|cb| control_from_blueprint(&p.kind, cb));
            let recipe = x.recipe.clone();
            x.boxes = fluids::boxes_for(p, self.data, recipe.as_deref());
            if let Some(items) = e.get("items") {
                if !list(Some(items)).is_empty() {
                    // (an item request proxy, numbered right after its entity)
                    self.s.take_id();
                    proxies.push((i, items.clone()));
                }
            }
        }
        let gmin = (gx, gy);
        self.dx = gmin.0 - minx;
        self.dy = gmin.1 - miny;
        // Blueprint wires: copper between poles; circuit wires (connectors 1 red, 2 green, 3/4 a combinator's
        // output red/green).
        for w in list(bp.get("wires")) {
            let v: Vec<u64> = list(Some(w)).iter().filter_map(|x| x.as_u64()).collect();
            if v.len() < 4 {
                continue;
            }
            let (Some(&a), Some(&c)) = (by_number.get(&v[0]), by_number.get(&v[2])) else { continue };
            let conn = |k: u64, kind: &str| -> Option<&'static str> {
                let comb = kind.ends_with("combinator");
                match k {
                    1 => Some(if comb { "combinator_input_red" } else { "circuit_red" }),
                    2 => Some(if comb { "combinator_input_green" } else { "circuit_green" }),
                    3 => Some("combinator_output_red"),
                    4 => Some("combinator_output_green"),
                    _ => None,
                }
            };
            if v[1] == 5 && v[3] == 5 {
                self.s.ents[a].copper.push(c);
                self.s.ents[c].copper.push(a);
            } else if let (Some(ka), Some(kc)) =
                (conn(v[1], &self.s.ents[a].kind.clone()), conn(v[3], &self.s.ents[c].kind.clone()))
            {
                self.s.ents[a].wires.push((ka, (c, kc)));
                self.s.ents[c].wires.push((kc, (a, ka)));
            }
        }
        // Item requests (modules, a machine's starting items), as fulfil_proxies puts them in.
        for (i, items) in proxies {
            for it in list(Some(&items)) {
                let name = it.get("id").and_then(|x| text(x, "name")).unwrap_or("").to_string();
                for at in list(it.get("items").and_then(|x| x.get("in_inventory"))) {
                    let count = num(at, "count").unwrap_or(1.0);
                    let inv = num(at, "inventory").unwrap_or(1.0) as u32;
                    let e = &mut self.s.ents[i];
                    let target = match (e.kind.as_str(), inv) {
                        ("beacon", _) => &mut e.modules,
                        ("assembling-machine" | "furnace" | "rocket-silo", 4) => &mut e.modules,
                        ("assembling-machine" | "furnace" | "rocket-silo", 2) => &mut e.input,
                        ("assembling-machine" | "furnace" | "rocket-silo", 3) => &mut e.output,
                        ("assembling-machine" | "furnace" | "rocket-silo", 1) => &mut e.fuel,
                        _ => &mut e.chest,
                    };
                    add(target, &name, count);
                }
            }
        }
        self.power(maxx + self.dx + 6.0, miny + self.dy)?;
        self.refresh_fluids();
        self.refresh_belts();
        self.check_records()?;
        self.flow_control()?;
        // What the check would add from real entities that is not built here.
        for &k in NOT_BUILT {
            if self.param(k).is_some() {
                self.warnings.push(format!("params.{} is not built from the layout: the model runs without it", k));
            }
        }
        Ok(())
    }

    /// Under the relief rules a fluid port is a plain pipe end: a pipe of its neighbours' kind in the infinity
    /// pipe's place (Py's pipes do not join the base game's).
    fn port_to_pipe_end(&mut self, i: usize) -> Result<()> {
        let pos = self.s.ents[i].pos;
        let mut kind = "pipe".to_string();
        for x in self.s.within(pos, 1.2) {
            let e = &self.s.ents[x];
            if e.kind == "pipe" {
                kind = e.name.clone();
            } else if e.kind == "pipe-to-ground" && kind == "pipe" {
                let plain = e.name.replace("-to-ground", "");
                if self.protos.entities.contains_key(&plain) {
                    kind = plain;
                }
            }
        }
        let fluid = self.s.ents[i].infinity_pipe.as_ref().map(|f| f.name.clone()).unwrap_or_default();
        self.s.destroy(i);
        let np = self.create(&kind, pos, 0)?;
        self.rgates.push((np, fluid));
        Ok(())
    }

    /// One energy interface per electric network of the blueprint, wired to one of its poles, off to the side.
    fn power(&mut self, x0: f64, y0: f64) -> Result<()> {
        let poles: Vec<usize> = (0..self.s.ents.len())
            .filter(|&i| self.s.ents[i].valid && self.s.ents[i].kind == "electric-pole")
            .collect();
        let mut net: BTreeMap<usize, usize> = BTreeMap::new();
        let mut nets: Vec<Vec<usize>> = vec![];
        for &p in &poles {
            if net.contains_key(&p) {
                continue;
            }
            let id = nets.len();
            let mut todo = vec![p];
            let mut members = vec![];
            net.insert(p, id);
            while let Some(q) = todo.pop() {
                members.push(q);
                for &c in &self.s.ents[q].copper.clone() {
                    if let std::collections::btree_map::Entry::Vacant(v) = net.entry(c) {
                        v.insert(id);
                        todo.push(c);
                    }
                }
            }
            members.sort();
            nets.push(members);
        }
        let mut y = y0;
        for members in nets {
            let eei = self.create("electric-energy-interface", (x0, y), 0)?;
            let _ = eei;
            let hub = self.create("medium-electric-pole", (x0 + 1.5, y - 0.5), 0)?;
            self.hubs.push(hub);
            if let Some(&first) = members.first() {
                self.s.ents[hub].copper.push(first);
                self.s.ents[first].copper.push(hub);
            }
            y += 4.0;
        }
        Ok(())
    }

    /// Items in a machine's input (the check's held).
    fn held(&self, i: usize, name: &str) -> f64 {
        self.s.ents[i].input.get(name).copied().unwrap_or(0.0)
    }

    fn insert(&mut self, i: usize, name: &str, n: f64) -> f64 {
        if n <= 0.0 {
            return 0.0;
        }
        // (LuaEntity::insert fills a burner's fuel slots first with a fuel it burns: a coke oven given coal for
        // its recipe has it as fuel; the rest goes to the input)
        let mut left = n;
        if let Some(bu) = self.protos.entities.get(&self.s.ents[i].name).and_then(|p| p.burner.as_ref()) {
            if let Some(it) = self.protos.items.get(name) {
                if it.fuel > 0.0 && it.fuel_categories.iter().any(|c| bu.categories.contains(c)) {
                    let fuel = &self.s.ents[i].fuel;
                    let other_stacks = fuel.iter().filter(|(k, v)| k.as_str() != name && **v > 0.0).count() as f64;
                    let room = (bu.fuel_slots as f64 - other_stacks).max(0.0) * it.stack as f64
                        - fuel.get(name).copied().unwrap_or(0.0);
                    let put = left.min(room.max(0.0));
                    if put > 0.0 {
                        add(&mut self.s.ents[i].fuel, name, put);
                        left -= put;
                    }
                }
            }
        }
        if left > 0.0 {
            add(&mut self.s.ents[i].input, name, left);
        }
        n
    }

    fn seeded_count(&mut self, name: &str, n: f64) {
        if n > 0.0 {
            add(&mut self.seeded, name, n);
        }
    }

    fn fluid_default(&self, name: &str) -> f64 {
        self.data
            .fluids
            .get(name)
            .and_then(|f| f.default_temperature)
            .or_else(|| self.protos.fluids.get(name).map(|f| f.default))
            .unwrap_or(15.0)
    }

    /// The machine's input boxes for fluid [name] (box indices).
    fn input_boxes(&self, i: usize, name: &str) -> Vec<usize> {
        let e = &self.s.ents[i];
        let Some(p) = self.protos.entities.get(&e.name) else { return vec![] };
        (0..e.boxes.len())
            .filter(|&k| {
                e.boxes[k].filter.as_deref() == Some(name) && p.fluidboxes[e.boxes[k].proto].production_type == "input"
            })
            .collect()
    }

    /// set_fluid with the check's fallback: two crafts' worth, or one where that does not fit.
    fn put_fluid(&mut self, i: usize, k: usize, name: &str, first: f64, second: f64, t: f64) {
        if !self.segs.set_fluid(&mut self.s, i, k, Fluid { name: name.into(), amount: first, temperature: t }) {
            self.segs.set_fluid(&mut self.s, i, k, Fluid { name: name.into(), amount: second, temperature: t });
        }
    }

    /// The check's prime: a loop's catalysts and seeds into a machine at the build (crafted = false).
    fn prime(&mut self, i: usize, r: &Recipe) -> bool {
        let mut back: BTreeSet<String> = BTreeSet::new();
        let mut made_at: BTreeMap<String, f64> = BTreeMap::new();
        let mut own: BTreeSet<String> = BTreeSet::new();
        for p in &r.products {
            back.insert(p.name.clone());
            own.insert(p.name.clone());
            if let Some(t) = p.temperature {
                made_at.insert(p.name.clone(), t);
            }
        }
        let seeds: BTreeSet<String> = self.param_list("seeds").into_iter().collect();
        back.extend(seeds.iter().cloned());
        let carrier: BTreeSet<String> = self.param_list("seed_carriers").into_iter().collect();
        let seed_kit = num(&self.params, "seed_kit");
        let mut any = false;
        for ing in &r.ingredients {
            if !back.contains(&ing.name) {
                continue;
            }
            any = true;
            if ing.type_ == "item" {
                let factor = if carrier.contains(&ing.name) {
                    1.0
                } else if seeds.contains(&ing.name) {
                    seed_kit.unwrap_or(5.0)
                } else {
                    2.0
                };
                let mut want = (ing.amount * factor).ceil();
                if seed_kit.is_some() && seeds.contains(&ing.name) && !carrier.contains(&ing.name) {
                    let stack = self.protos.items.get(&ing.name).map(|x| x.stack as f64).unwrap_or(50.0);
                    want = want.min(stack.max(ing.amount.ceil()));
                }
                if self.param("seed_own_wait").is_some()
                    && own.contains(&ing.name)
                    && self.s.ents[i].output.get(&ing.name).copied().unwrap_or(0.0) > 0.0
                {
                    want = 0.0;
                }
                let add = want - self.held(i, &ing.name);
                if add > 0.0 {
                    let n = self.insert(i, &ing.name, add);
                    self.seeded_count(&ing.name.clone(), n);
                }
            } else {
                let takes = |t: f64| {
                    ing.minimum_temperature.is_none_or(|m| t >= m)
                        && ing.maximum_temperature.is_none_or(|m| t <= m)
                        && ing.temperature.is_none_or(|x| t == x)
                };
                let mut cands: Vec<f64> = vec![];
                if let Some(&t) = made_at.get(&ing.name) {
                    cands.push(t);
                }
                if seeds.contains(&ing.name) {
                    cands.extend(
                        list(self.params.get("seed_temps").and_then(|x| x.get(&ing.name)))
                            .iter()
                            .filter_map(|x| x.as_f64()),
                    );
                }
                if !made_at.contains_key(&ing.name) {
                    cands.push(self.fluid_default(&ing.name));
                }
                let Some(t) = cands.iter().copied().find(|&c| takes(c)) else { continue };
                for k in self.input_boxes(i, &ing.name) {
                    let have = self.segs.fluid_of(&self.s, i, k);
                    if have.as_ref().is_none_or(|h| h.amount < ing.amount) {
                        self.put_fluid(i, k, &ing.name, ing.amount * 2.0, ing.amount, t);
                        let now = self.segs.fluid_of(&self.s, i, k).map(|f| f.amount).unwrap_or(0.0);
                        let was = have.map(|f| f.amount).unwrap_or(0.0);
                        self.seeded_count(&format!("[{}]", ing.name), now - was);
                    }
                }
            }
        }
        any
    }

    /// The check's warm_start (params.prime_all): two crafts' worth of everything the machine takes.
    fn warm_start(&mut self, i: usize, r: &Recipe) {
        // (a burner's fuel: what the plan's demand of the recipe has beyond its ingredients)
        if let Some(bp) = self.protos.entities.get(&self.s.ents[i].name).and_then(|p| p.burner.clone()) {
            let ings: BTreeSet<&str> = r.ingredients.iter().map(|x| x.name.as_str()).collect();
            let demand = self
                .params
                .get("demand_of")
                .and_then(|d| d.get(&r.name))
                .and_then(|x| x.as_object())
                .cloned()
                .unwrap_or_default();
            for item in demand.keys() {
                if ings.contains(item.as_str()) {
                    continue;
                }
                let Some(it) = self.protos.items.get(item) else { continue };
                let fits = it.fuel > 0.0 && it.fuel_categories.iter().any(|c| bp.categories.contains(c));
                if fits && self.s.ents[i].fuel.get(item).copied().unwrap_or(0.0) < 5.0 {
                    add(&mut self.s.ents[i].fuel, item, 5.0);
                }
            }
        }
        let mut carrier: BTreeSet<String> = self.param_list("seed_carriers").into_iter().collect();
        for p in &r.products {
            if p.type_ == "item" {
                carrier.insert(p.name.clone());
            }
        }
        for ing in &r.ingredients {
            if ing.type_ == "item" {
                let want = (ing.amount * if carrier.contains(&ing.name) { 1.0 } else { 2.0 }).ceil();
                let have = self.held(i, &ing.name);
                if have < want {
                    self.insert(i, &ing.name, want - have);
                }
            } else {
                let mut cands: Vec<f64> = list(self.params.get("seed_temps").and_then(|x| x.get(&ing.name)))
                    .iter()
                    .filter_map(|x| x.as_f64())
                    .collect();
                cands.push(self.fluid_default(&ing.name));
                let ok = |c: f64| {
                    ing.minimum_temperature.is_none_or(|m| c >= m) && ing.maximum_temperature.is_none_or(|m| c <= m)
                };
                let t = cands.iter().copied().find(|&c| ok(c)).unwrap_or(ing.minimum_temperature.unwrap_or(cands[0]));
                for k in self.input_boxes(i, &ing.name) {
                    self.put_fluid(i, k, &ing.name, (ing.amount * 2.0).max(0.0), ing.amount, t);
                }
            }
        }
    }

    /// The infinity chest at a loader's far end (either end).
    fn loader_chest(&self, l: usize) -> Option<usize> {
        let e = &self.s.ents[l];
        let d = match e.dir / 4 % 4 {
            0 | 2 => (0.0, 1.0),
            _ => (1.0, 0.0),
        };
        let reach = if e.kind == "loader" { 1.5 } else { 1.0 };
        for sign in [1.0, -1.0] {
            let p = (e.pos.0 + d.0 * reach * sign, e.pos.1 + d.1 * reach * sign);
            if let Some(c) = self.s.at(p).into_iter().find(|&c| self.s.ents[c].kind == "infinity-container") {
                return Some(c);
            }
        }
        None
    }

    /// The check's records from the built factory: machines (with loop starters and warm start), inserters, the
    /// loaders' sources and sinks, the fluid ports, local sinks, and the overflow and target marks.
    fn check_records(&mut self) -> Result<()> {
        let mut planned: BTreeMap<(i64, i64), String> = BTreeMap::new();
        let mut planned_flow: BTreeMap<(i64, i64), Value> = BTreeMap::new();
        let key = |p: (f64, f64)| ((p.0 * 2.0).round() as i64, (p.1 * 2.0).round() as i64);
        for be in &self.bp_entities_from_surface() {
            if let Some(tags) = &be.1 {
                if let Some(r) = text(tags, "recipe") {
                    planned.insert(key(be.0), r.to_string());
                }
                if let Some(f) = tags.get("flow") {
                    planned_flow.insert(key(be.0), f.clone());
                }
            }
        }
        let prime_all = self.param("prime_all").is_some();
        let relief_any = self.param("dead_end").is_some()
            || self.param("relief_gate").is_some()
            || self.param("relief_built").is_some();
        let mut pipes_changed = false;
        // (In the game's order: the check walks find_entities_filtered, and its machines, inserters, sources and
        // sinks keep that order.)
        for i in self.game_order(|_| true) {
            if !self.s.ents[i].valid {
                continue;
            }
            let kind = self.s.ents[i].kind.clone();
            if CRAFTERS.contains(&kind.as_str()) {
                let pos = self.bp_pos(self.s.ents[i].pos);
                let plan_recipe = planned.get(&key(pos)).cloned();
                let rname = self.s.ents[i].recipe.clone().or(plan_recipe.clone());
                self.machines.push(MachineRec {
                    e: i,
                    recipe: rname.clone(),
                    plan_recipe,
                    pos,
                    flow: planned_flow.get(&key(pos)).cloned(),
                    cell: None,
                });
                if let Some(r) = rname.as_deref().and_then(|r| self.recipe(r)) {
                    if self.prime(i, r) {
                        self.primes.push(Prime { e: i, recipe: r.name.clone() });
                    }
                    if prime_all {
                        self.warm_start(i, r);
                    }
                }
            } else if kind == "inserter" {
                self.inserters.push(i);
            } else if kind == "loader" || kind == "loader-1x1" {
                let Some(c) = self.loader_chest(i) else { continue };
                let pos = self.bp_pos(self.s.ents[i].pos);
                if self.s.ents[i].io.as_deref() == Some("input") {
                    self.s.ents[c].infinity_filters.clear();
                    self.sinks.push(Sink { chest: c, loader: Some(i), gate: i, pos, ..Default::default() });
                } else {
                    let keep: Vec<(String, f64)> =
                        self.s.ents[c].infinity_filters.iter().map(|(n, k)| (n.clone(), k.max(50.0))).collect();
                    self.s.ents[c].infinity_filters.clear();
                    self.sources.push(Source { chest: c, loader: i, pos, keep });
                }
            } else if kind == "infinity-pipe" {
                let Some(f) = self.s.ents[i].infinity_pipe.clone() else { continue };
                let out_port =
                    f.mode == "remove" || f.mode == "at-most" || (f.mode == "exactly" && f.percentage == 0.0);
                if out_port && self.param("real_voids").is_some() && self.has_real_void(&f.name) {
                    // (params.real_voids: the check would end this port in Py's own void, an overflow valve and a
                    // gas vent or sinkhole; not built here, the port stays the test copy's.)
                    self.warnings.push(format!(
                        "params.real_voids is not built from the layout: the {} port at {:?} stays an infinity pipe",
                        f.name,
                        self.bp_pos(self.s.ents[i].pos)
                    ));
                }
                if relief_any && out_port {
                    self.port_to_pipe_end(i)?;
                    pipes_changed = true;
                } else if f.mode == "remove" || ((f.mode == "exactly" || f.mode == "at-most") && f.percentage == 0.0) {
                    self.s.ents[i].infinity_pipe = None;
                } else if f.mode == "at-most" && self.param("fluid_gates").is_some() {
                    self.s.ents[i].infinity_pipe = Some(InfinityPipe { percentage: 0.9, ..f });
                } else if f.mode == "at-most" {
                    if let Some(k) = num(&self.params, "overflow_keep") {
                        self.s.ents[i].infinity_pipe = Some(InfinityPipe { percentage: k, ..f });
                    }
                }
            }
        }
        if pipes_changed {
            self.refresh_fluids();
        }
        // Local sinks: an inserter dropping into an infinity chest.
        let mut keep = vec![];
        for &i in &self.inserters.clone() {
            let drop = self.drop_position(i);
            let c = self.s.around(drop).into_iter().find(|&x| self.s.ents[x].kind == "infinity-container");
            if let Some(c) = c {
                self.s.ents[c].infinity_filters.clear();
                let pick = self.pickup_position(i);
                let b = self.s.around(pick).into_iter().find(|&x| {
                    ["transport-belt", "underground-belt", "splitter"].contains(&self.s.ents[x].kind.as_str())
                });
                let pos = self.bp_pos(self.s.ents[i].pos);
                self.sinks.push(Sink { chest: c, gate: i, belt: b, pos, local: true, ..Default::default() });
            } else {
                keep.push(i);
            }
        }
        self.inserters = keep;
        // Each port marks the one sink nearest it.
        let nearest = |sinks: &[Sink], at: (f64, f64)| -> Option<usize> {
            let mut best = None;
            let mut bd = 3.5 + 1e-6;
            for (k, s) in sinks.iter().enumerate() {
                let d = (s.pos.0 - at.0).abs() + (s.pos.1 - at.1).abs();
                if d < bd {
                    best = Some(k);
                    bd = d;
                }
            }
            best
        };
        let at_list = |k: &str| -> Vec<(f64, f64)> {
            list(self.params.get(k)).iter().filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?))).collect()
        };
        for at in at_list("mixed_at") {
            if let Some(k) = nearest(&self.sinks, at) {
                self.sinks[k].mixed = true;
            }
        }
        for at in at_list("target_at") {
            if let Some(k) = nearest(&self.sinks, at) {
                self.sinks[k].target = true;
            }
        }
        for at in at_list("overflow_at") {
            if let Some(k) = nearest(&self.sinks, at) {
                if !self.sinks[k].mixed {
                    self.sinks[k].overflow = true;
                    let g = self.sinks[k].gate;
                    self.s.ents[g].disabled_by_script = true;
                }
            }
        }
        if relief_any {
            let mut keep: BTreeSet<usize> = BTreeSet::new();
            for at in at_list("target_at") {
                if let Some(k) = nearest(&self.sinks, at) {
                    keep.insert(k);
                }
            }
            for k in 0..self.sinks.len() {
                if !keep.contains(&k) {
                    self.sinks[k].overflow = true;
                    self.sinks[k].mixed = false;
                    let g = self.sinks[k].gate;
                    self.s.ents[g].disabled_by_script = true;
                }
            }
        }
        Ok(())
    }

    /// Whether params.real_voids has a void for [fluid] (real_void: a one-ingredient recipe of Py's venting or runoff
    /// category taking it, with the gas vent or sinkhole and the overflow valve in the game).
    fn has_real_void(&self, fluid: &str) -> bool {
        let has = |n: &str| self.protos.entities.contains_key(n);
        if !has("py-overflow-valve") {
            return false;
        }
        [("py-venting", "py-gas-vent"), ("py-runoff", "py-sinkhole")].iter().any(|(cat, ent)| {
            has(ent)
                && self.data.recipes.values().any(|r| {
                    r.category == *cat
                        && r.ingredients.len() == 1
                        && r.ingredients[0].type_ == "fluid"
                        && r.ingredients[0].name == fluid
                })
        })
    }

    /// The blueprint's entities' positions (blueprint coordinates) and tags, from what was built.
    fn bp_entities_from_surface(&self) -> Vec<((f64, f64), Option<Value>)> {
        self.s
            .ents
            .iter()
            .filter(|e| e.valid && e.tags.is_some())
            .map(|e| (self.bp_pos(e.pos), e.tags.clone()))
            .collect()
    }

    pub fn pickup_position(&self, i: usize) -> (f64, f64) {
        let e = &self.s.ents[i];
        let v = self
            .protos
            .entities
            .get(&e.name)
            .and_then(|p| p.inserter.as_ref())
            .map(|x| x.pickup)
            .unwrap_or((0.0, -1.0));
        let r = super::protos::rotate((super::geom::fixed(v.0), super::geom::fixed(v.1)), e.dir);
        (e.pos.0 + r.0, e.pos.1 + r.1)
    }

    pub fn drop_position(&self, i: usize) -> (f64, f64) {
        let e = &self.s.ents[i];
        let v =
            self.protos.entities.get(&e.name).and_then(|p| p.inserter.as_ref()).map(|x| x.drop).unwrap_or((0.0, 1.0));
        let r = super::protos::rotate((super::geom::fixed(v.0), super::geom::fixed(v.1)), e.dir);
        (e.pos.0 + r.0, e.pos.1 + r.1)
    }

    /// Whether [i] is a belt-like entity.
    pub fn is_belt(&self, i: usize) -> bool {
        BELT_TYPES.contains(&self.s.ents[i].kind.as_str())
    }
}
