//! Fluid boxes as the game sets them up (Factorio 2.1): which of a crafting machine's boxes its recipe turns on, with
//! what filter and capacity, the pipe connections between boxes, and the fluid segments (boxes joined through
//! two-way connections, sharing one fluid in proportion to their capacities).
//!
//! The rules here were measured on built entities (tools/flow-sim/probe: every machine of the base game and of
//! Pyanodon's with every recipe it takes):
//! - A recipe's k fluids of one kind (ingredients or products) go to the n boxes of that kind in prototype order:
//!   the i-th (from 0) to box ceil(i * n / k) + 1, unless it names its box (fluidbox_index). Only those boxes are on,
//!   numbered in prototype order after the fluid energy source's box, which comes first.
//! - Capacity, from a = the amount per craft (a product's mean amount times its probability) and m = its
//!   fluidbox_multiplier (3 when unset): an input box whose connections only take in holds a * (m + 1); any other box
//!   the larger of that base (a product's: a * m * (1 + the machine's base productivity)) and its volume together with
//!   the volumes of the unused boxes of its kind after it up to the next used one (only its own volume when the
//!   recipe names the box).

use super::protos::{rotate, EntityProto, FluidBoxProto, PipeConnection, Protos};
use super::surface::{BoxState, Fluid, Surface};
use fo_core::data::data_model::RootData;
use std::collections::BTreeMap;

const CRAFTERS: [&str; 3] = ["assembling-machine", "furnace", "rocket-silo"];

/// The boxes of a prototype that are the energy source's (listed after the machine's own, their index starting
/// over).
pub fn energy_boxes(p: &EntityProto) -> Vec<usize> {
    let mut out = vec![];
    let mut last = 0;
    let mut over = false;
    for (k, b) in p.fluidboxes.iter().enumerate() {
        if k > 0 && b.index <= last {
            over = true;
        }
        if over {
            out.push(k);
        }
        last = b.index;
    }
    out
}

struct RecipeFluid {
    name: String,
    amount: f64,
    mult: f64,
    index: Option<usize>,
}

fn recipe_fluids(data: &RootData, recipe: &str) -> (Vec<RecipeFluid>, Vec<RecipeFluid>) {
    let Some(r) = data.recipes.get(recipe) else { return (vec![], vec![]) };
    let ins = r
        .ingredients
        .iter()
        .filter(|i| i.is_fluid())
        .map(|i| RecipeFluid {
            name: i.name.clone(),
            amount: i.amount,
            mult: i.fluidbox_multiplier.map(|m| m as f64).unwrap_or(3.0),
            index: i.fluidbox_index.filter(|&x| x > 0).map(|x| x as usize),
        })
        .collect();
    let outs = r
        .products
        .iter()
        .filter(|p| p.type_ == "fluid")
        .map(|p| RecipeFluid {
            name: p.name.clone(),
            amount: p.mean_amount() * p.chance(),
            mult: p.fluidbox_multiplier.map(|m| m as f64).unwrap_or(3.0),
            index: p.fluidbox_index.filter(|&x| x > 0).map(|x| x as usize),
        })
        .collect();
    (ins, outs)
}

/// The boxes entity [p] has with [recipe] (None: no recipe).
pub fn boxes_for(p: &EntityProto, data: &RootData, recipe: Option<&str>) -> Vec<BoxState> {
    let energy = energy_boxes(p);
    let own: Vec<usize> = (0..p.fluidboxes.len()).filter(|k| !energy.contains(k)).collect();
    let mut out: Vec<BoxState> = energy
        .iter()
        .map(|&k| BoxState {
            proto: k,
            capacity: p.fluidboxes[k].volume,
            filter: p.fluidboxes[k].filter.clone(),
            fluid: None,
        })
        .collect();
    let plain = |out: &mut Vec<BoxState>| {
        for (n, &k) in own.iter().enumerate() {
            let cap = p.capacities.get(energy.len() + n).copied().unwrap_or(p.fluidboxes[k].volume);
            out.push(BoxState { proto: k, capacity: cap, filter: p.fluidboxes[k].filter.clone(), fluid: None });
        }
    };
    if !CRAFTERS.contains(&p.kind.as_str()) {
        plain(&mut out);
        return out;
    }
    let (ins, outs) = recipe.map(|r| recipe_fluids(data, r)).unwrap_or_default();
    if ins.is_empty() && outs.is_empty() {
        if !p.fluid_boxes_off {
            plain(&mut out);
        }
        return out;
    }
    let of_kind = |kind: &str| -> Vec<usize> {
        own.iter().copied().filter(|&k| p.fluidboxes[k].production_type == kind).collect()
    };
    let (in_boxes, out_boxes) = (of_kind("input"), of_kind("output"));
    if ins.len() > in_boxes.len() || outs.len() > out_boxes.len() {
        // (a recipe the machine cannot take: every box stays plain)
        plain(&mut out);
        return out;
    }
    let prod = p.base_effect.get("productivity").copied().unwrap_or(0.0);
    // (proto box -> (fluid, capacity))
    let mut used: BTreeMap<usize, (String, f64)> = BTreeMap::new();
    for (fl, boxes, input) in [(&ins, &in_boxes, true), (&outs, &out_boxes, false)] {
        let (n, k) = (boxes.len(), fl.len());
        let mut at: Vec<usize> = vec![];
        for (i, f) in fl.iter().enumerate() {
            let pos = match f.index {
                Some(x) => x.min(n) - 1,
                None => (i * n).div_ceil(k),
            };
            at.push(pos.min(n - 1));
        }
        for (i, f) in fl.iter().enumerate() {
            let pos = at[i];
            let b: &FluidBoxProto = &p.fluidboxes[boxes[pos]];
            let one_way = !b.connections.is_empty() && b.connections.iter().all(|c| c.flow == "input");
            let base = if input { f.amount * (f.mult + 1.0) } else { f.amount * f.mult * (1.0 + prod) };
            let cap = if input && one_way {
                base
            } else {
                let mut floor = b.volume;
                if f.index.is_none() {
                    for (q, &bq) in boxes.iter().enumerate().skip(pos + 1) {
                        if at.contains(&q) {
                            break;
                        }
                        floor += p.fluidboxes[bq].volume;
                    }
                }
                base.max(floor)
            };
            used.insert(boxes[pos], (f.name.clone(), cap));
        }
    }
    // (numbered inputs first, then outputs, each in prototype order)
    for kind in ["input", "output"] {
        for &k in &own {
            if p.fluidboxes[k].production_type != kind {
                continue;
            }
            if let Some((name, cap)) = used.get(&k) {
                out.push(BoxState { proto: k, capacity: *cap, filter: Some(name.clone()), fluid: None });
            }
        }
    }
    out
}

/// A connection of a built box: where it is and what it reaches.
#[derive(Clone, Debug)]
pub struct Link {
    /// The entity and box (index into its boxes) it reaches.
    pub entity: usize,
    pub box_index: usize,
    /// This connection's flow ("input", "output", "input-output").
    pub flow: String,
}

fn dir_vec(d: u8) -> (f64, f64) {
    match d / 4 % 4 {
        0 => (0.0, -1.0),
        1 => (1.0, 0.0),
        2 => (0.0, 1.0),
        _ => (-1.0, 0.0),
    }
}

/// A connection's position (the tile of the box it belongs to) and direction on a built entity.
fn placed(c: &PipeConnection, pos: (f64, f64), dir: u8, mirror: bool) -> ((f64, f64), u8) {
    let (local, d) = if mirror {
        let p0 = c.positions[0];
        (rotate((-p0.0, p0.1), dir), ((16 - c.direction as i32) % 16) as u8)
    } else {
        (c.positions[(dir / 4 % 4) as usize], c.direction)
    };
    // (on the middle of its tile: Py's heat exchanger has its connections at 1.949 tiles from its centre)
    (((pos.0 + local.0).floor() + 0.5, (pos.1 + local.1).floor() + 0.5), (d + dir) % 16)
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
}

fn flows_join(a: &str, b: &str) -> bool {
    !((a == "input" && b == "input") || (a == "output" && b == "output"))
}

/// Every built box's connections, by entity and box.
pub fn links(s: &Surface, protos: &Protos) -> BTreeMap<(usize, usize), Vec<Link>> {
    // (every placed connection: entity, box, connection, position, direction)
    struct Placed {
        e: usize,
        b: usize,
        c: PipeConnection,
        at: (f64, f64),
        d: u8,
    }
    let mut all: Vec<Placed> = vec![];
    let mut by_tile: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, e) in s.ents.iter().enumerate() {
        if !e.valid || e.boxes.is_empty() {
            continue;
        }
        let Some(p) = protos.entities.get(&e.name) else { continue };
        for (bi, bs) in e.boxes.iter().enumerate() {
            for c in &p.fluidboxes[bs.proto].connections {
                if c.kind == "linked" {
                    continue;
                }
                let (at, d) = placed(c, e.pos, e.dir, e.mirror);
                let k = all.len();
                by_tile.entry((at.0.floor() as i64, at.1.floor() as i64)).or_default().push(k);
                all.push(Placed { e: i, b: bi, c: c.clone(), at, d });
            }
        }
    }
    let mut out: BTreeMap<(usize, usize), Vec<Link>> = BTreeMap::new();
    for (i, e) in s.ents.iter().enumerate() {
        for bi in 0..e.boxes.len() {
            if e.valid {
                out.insert((i, bi), vec![]);
            }
        }
    }
    for q in &all {
        let v = dir_vec(q.d);
        let back = (q.d + 8) % 16;
        let found: Option<usize> = if q.c.kind == "underground" {
            (1..=q.c.max_underground.max(1) as i64).find_map(|n| {
                let t = (q.at.0 + v.0 * n as f64, q.at.1 + v.1 * n as f64);
                by_tile.get(&(t.0.floor() as i64, t.1.floor() as i64)).and_then(|l| {
                    l.iter().copied().find(|&k| {
                        let o = &all[k];
                        o.e != q.e
                            && o.c.kind == "underground"
                            && o.d == back
                            && near(o.at, t)
                            && !o.c.categories.is_disjoint(&q.c.categories)
                    })
                })
            })
        } else {
            let t = (q.at.0 + v.0, q.at.1 + v.1);
            by_tile.get(&(t.0.floor() as i64, t.1.floor() as i64)).and_then(|l| {
                l.iter().copied().find(|&k| {
                    let o = &all[k];
                    o.e != q.e
                        && o.c.kind == "normal"
                        && o.d == back
                        && near(o.at, t)
                        && !o.c.categories.is_disjoint(&q.c.categories)
                        && flows_join(&o.c.flow, &q.c.flow)
                })
            })
        };
        if let Some(k) = found {
            let o = &all[k];
            out.entry((q.e, q.b)).or_default().push(Link { entity: o.e, box_index: o.b, flow: q.c.flow.clone() });
        }
    }
    out
}

/// Whether a box joins a fluid segment: every connection of it both ways; a valve's joins the segment on its
/// two-way side (measured: Py's overflow valve after a pipe reads back in the pipe's segment, and its one-way
/// output side, into a sinkhole, in none).
pub fn in_segment(p: &EntityProto, b: &BoxState) -> bool {
    let bp = &p.fluidboxes[b.proto];
    if p.kind == "valve" {
        return bp.connections.iter().any(|c| c.flow == "input-output");
    }
    bp.connections.iter().all(|c| c.flow == "input-output")
}

/// The fluid segments: boxes joined through two-way connections.
#[derive(Default, Debug)]
pub struct Segments {
    /// Segment of each box in one, by (entity, box).
    pub of: BTreeMap<(usize, usize), usize>,
    pub members: Vec<Vec<(usize, usize)>>,
    pub fluid: Vec<Option<Fluid>>,
}

impl Segments {
    pub fn build(s: &Surface, protos: &Protos, links: &BTreeMap<(usize, usize), Vec<Link>>) -> Segments {
        let mut keys: Vec<(usize, usize)> = vec![];
        for (i, e) in s.ents.iter().enumerate() {
            if !e.valid {
                continue;
            }
            let Some(p) = protos.entities.get(&e.name) else { continue };
            for (bi, b) in e.boxes.iter().enumerate() {
                if in_segment(p, b) {
                    keys.push((i, bi));
                }
            }
        }
        let idx: BTreeMap<(usize, usize), usize> = keys.iter().enumerate().map(|(n, k)| (*k, n)).collect();
        let mut parent: Vec<usize> = (0..keys.len()).collect();
        fn find(p: &mut [usize], mut x: usize) -> usize {
            while p[x] != x {
                p[x] = p[p[x]];
                x = p[x];
            }
            x
        }
        for (k, ls) in links {
            let Some(&a) = idx.get(k) else { continue };
            for l in ls {
                if let Some(&b) = idx.get(&(l.entity, l.box_index)) {
                    let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                    if ra != rb {
                        parent[ra.max(rb)] = ra.min(rb);
                    }
                }
            }
        }
        let mut seg = Segments::default();
        let mut root_seg: BTreeMap<usize, usize> = BTreeMap::new();
        for (n, k) in keys.iter().enumerate() {
            let r = find(&mut parent, n);
            let sid = *root_seg.entry(r).or_insert_with(|| {
                seg.members.push(vec![]);
                seg.fluid.push(None);
                seg.members.len() - 1
            });
            seg.members[sid].push(*k);
            seg.of.insert(*k, sid);
        }
        seg
    }

    pub fn capacity(&self, s: &Surface, sid: usize) -> f64 {
        self.members[sid].iter().map(|&(i, b)| s.ents[i].boxes[b].capacity).sum()
    }

    /// What a box holds: its share of its segment's fluid, or its own.
    pub fn fluid_of(&self, s: &Surface, i: usize, b: usize) -> Option<Fluid> {
        match self.of.get(&(i, b)) {
            Some(&sid) => self.fluid[sid].as_ref().map(|f| {
                let cap = self.capacity(s, sid);
                let share = if cap > 0.0 { f.amount * s.ents[i].boxes[b].capacity / cap } else { 0.0 };
                Fluid { name: f.name.clone(), amount: share, temperature: f.temperature }
            }),
            None => s.ents[i].boxes[b].fluid.clone(),
        }
    }

    /// LuaEntity::set_fluid: the box then holds [f] (its segment's other boxes keep their share). False where it
    /// does not fit (the game raises then).
    pub fn set_fluid(&mut self, s: &mut Surface, i: usize, b: usize, f: Fluid) -> bool {
        if f.amount > s.ents[i].boxes[b].capacity + 1e-9 {
            return false;
        }
        match self.of.get(&(i, b)).copied() {
            Some(sid) => {
                let cap = self.capacity(s, sid);
                let have = self.fluid_of(s, i, b).map(|x| x.amount).unwrap_or(0.0);
                let total = self.fluid[sid].as_ref().filter(|x| x.name == f.name).map(|x| x.amount).unwrap_or(0.0);
                let amount = (total - have + f.amount).min(cap);
                self.fluid[sid] = Some(Fluid { name: f.name, amount, temperature: f.temperature });
            }
            None => s.ents[i].boxes[b].fluid = Some(f),
        }
        true
    }
}
