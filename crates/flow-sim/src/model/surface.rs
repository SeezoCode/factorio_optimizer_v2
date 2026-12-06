//! The surface the check builds on, as far as the export reads it: the entities with their unit numbers, positions,
//! boxes, inventories and settings, and the game's searches over them (by area, by position, by radius).

use super::geom::{bbox, contains, overlaps, Grid};
use super::protos::{EntityProto, Protos};
use anyhow::Result;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// Item counts by name (an inventory's contents).
pub type Contents = BTreeMap<String, f64>;

/// A fluid in a box: name, amount, temperature.
#[derive(Clone, Debug, PartialEq)]
pub struct Fluid {
    pub name: String,
    pub amount: f64,
    pub temperature: f64,
}

/// An infinity pipe's filter.
#[derive(Clone, Debug)]
pub struct InfinityPipe {
    pub name: String,
    pub mode: String,
    pub percentage: f64,
    pub temperature: Option<f64>,
}

/// One of an entity's fluid boxes as the built entity has it (after its recipe chose which boxes are on).
#[derive(Clone, Debug)]
pub struct BoxState {
    /// The prototype box (index into [EntityProto::fluidboxes]).
    pub proto: usize,
    pub capacity: f64,
    pub filter: Option<String>,
    /// The fluid in a box of no segment (a machine's one-way box).
    pub fluid: Option<Fluid>,
}

/// A wire end: the entity (surface index) and its connector ("circuit_red", "combinator_output_green", ...).
pub type WireEnd = (usize, &'static str);

#[derive(Clone, Debug, Default)]
pub struct Ent {
    pub id: u64,
    pub name: String,
    pub kind: String,
    pub pos: (f64, f64),
    pub dir: u8,
    pub mirror: bool,
    pub bbox: [f64; 4],
    pub valid: bool,
    pub recipe: Option<String>,
    pub tags: Option<Value>,
    pub modules: Contents,
    pub input: Contents,
    pub output: Contents,
    pub fuel: Contents,
    pub burnt: Contents,
    pub chest: Contents,
    pub boxes: Vec<BoxState>,
    /// Underground belt or loader: "input" or "output".
    pub io: Option<String>,
    pub use_filters: bool,
    pub filters: Vec<String>,
    pub filter_mode: Option<String>,
    pub infinity_filters: Vec<(String, f64)>,
    pub infinity_pipe: Option<InfinityPipe>,
    pub splitter: (Option<String>, Option<String>, Option<String>),
    pub control: Option<Map<String, Value>>,
    pub disabled_by_script: bool,
    /// Copper wires (poles), by surface index.
    pub copper: Vec<usize>,
    /// Circuit wires from this entity's connector to another's.
    pub wires: Vec<(&'static str, WireEnd)>,
    /// What the check's records add to the export (plan_recipe, flow, cell, flow_cfg, ...).
    pub extra: Map<String, Value>,
}

/// The entities built, with the search index.
#[derive(Default)]
pub struct Surface {
    pub ents: Vec<Ent>,
    grid: Grid,
    pub next_id: u64,
}

impl Surface {
    pub fn new(first_id: u64) -> Surface {
        Surface { next_id: first_id, ..Default::default() }
    }

    pub fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Places an entity (its position already where the game puts it) and gives it the next unit number.
    pub fn add(&mut self, proto: &EntityProto, pos: (f64, f64), dir: u8, mirror: bool) -> usize {
        let b = bbox(proto, dir, pos);
        let id = self.take_id();
        let i = self.ents.len();
        self.ents.push(Ent {
            id,
            name: proto.name.clone(),
            kind: proto.kind.clone(),
            pos,
            dir,
            mirror,
            bbox: b,
            valid: true,
            ..Default::default()
        });
        self.grid.add(i, &b);
        i
    }

    pub fn destroy(&mut self, i: usize) {
        if self.ents[i].valid {
            self.ents[i].valid = false;
            let b = self.ents[i].bbox;
            self.grid.remove(i, &b);
            // (its wires go with it)
            for e in self.ents.iter_mut() {
                e.copper.retain(|&x| x != i);
                e.wires.retain(|w| w.1 .0 != i);
            }
            self.ents[i].wires.clear();
            self.ents[i].copper.clear();
        }
    }

    /// Entities whose box overlaps [area] (left, top, right, bottom), by surface order.
    pub fn in_area(&self, area: [f64; 4]) -> Vec<usize> {
        self.grid
            .near(&area)
            .into_iter()
            .filter(|&i| self.ents[i].valid && overlaps(&self.ents[i].bbox, &area))
            .collect()
    }

    /// Entities whose box holds point [p].
    pub fn at(&self, p: (f64, f64)) -> Vec<usize> {
        let area = [p.0, p.1, p.0, p.1];
        self.grid.near(&area).into_iter().filter(|&i| self.ents[i].valid && contains(&self.ents[i].bbox, p)).collect()
    }

    /// What a search of the small area around [p] finds (the check's "what stands at" lookups: ±0.05 tiles).
    pub fn around(&self, p: (f64, f64)) -> Vec<usize> {
        self.in_area([p.0 - 0.05, p.1 - 0.05, p.0 + 0.05, p.1 + 0.05])
    }

    /// Entities within [r] of [p] (the distance from [p] to the nearest point of their box).
    pub fn within(&self, p: (f64, f64), r: f64) -> Vec<usize> {
        let area = [p.0 - r, p.1 - r, p.0 + r, p.1 + r];
        self.grid
            .near(&area)
            .into_iter()
            .filter(|&i| {
                let b = &self.ents[i].bbox;
                let dx = (b[0] - p.0).max(0.0).max(p.0 - b[2]);
                let dy = (b[1] - p.1).max(0.0).max(p.1 - b[3]);
                self.ents[i].valid && dx * dx + dy * dy <= r * r
            })
            .collect()
    }

    /// Whether an entity of [proto] fits at [pos] facing [dir]: no entity that collides with it in the way.
    pub fn can_place(&self, protos: &Protos, proto: &EntityProto, pos: (f64, f64), dir: u8) -> bool {
        let b = bbox(proto, dir, pos);
        self.in_area(b).into_iter().all(|i| match protos.entities.get(&self.ents[i].name) {
            Some(q) => q.collision_layers.is_disjoint(&proto.collision_layers),
            None => true,
        })
    }

    /// The valid entities, by unit number.
    pub fn by_id(&self) -> BTreeMap<u64, usize> {
        self.ents.iter().enumerate().filter(|(_, e)| e.valid).map(|(i, e)| (e.id, i)).collect()
    }

    pub fn proto<'a>(&self, protos: &'a Protos, i: usize) -> Result<&'a EntityProto> {
        protos.entity(&self.ents[i].name)
    }
}
