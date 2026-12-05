//! Port of src/main/kotlin/route/RingPorts.kt: a routed layout's ports moved one tile out, onto the ring around the
//! box.

use crate::data::game_constants as gc;
use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use crate::validate::{OutputSpec, SourceSpec};
use indexmap::IndexMap;
use std::collections::HashMap;

/// A routed layout with its ports moved onto the ring around the box: the entities and the new port tiles.
#[derive(Clone, Debug, PartialEq)]
pub struct RingedPorts {
    pub entities: Vec<PlacedEntity>,
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
}

const PIPE_KINDS: [Kind; 3] = [Kind::Pipe, Kind::PipeUg, Kind::InfinityPipe];

/// The entities so far and what stands on each tile (the last one added there).
struct Ring {
    list: Vec<PlacedEntity>,
    occ: HashMap<Tile, usize>,
    w: i32,
    h: i32,
}

impl Ring {
    fn in_box(&self, t: Tile) -> bool {
        (0..self.w).contains(&t.x) && (0..self.h).contains(&t.y)
    }

    fn at(&self, t: Tile) -> Option<&PlacedEntity> {
        self.occ.get(&t).map(|&i| &self.list[i])
    }

    fn add(&mut self, e: PlacedEntity) {
        let i = self.list.len();
        for t in e.rect().iter_tiles() {
            self.occ.insert(t, i);
        }
        self.list.push(e);
    }

    /// A ring pipe joins every neighbour: none may hold a pipe of another fluid.
    fn pipe_safe(&self, r: Tile, fluid: &str) -> bool {
        Dir::ALL.into_iter().all(|d| match self.at(r + d) {
            Some(e) => !PIPE_KINDS.contains(&e.kind) || e.fluid.as_deref() == Some(fluid),
            None => true,
        })
    }

    fn pipe_out(&mut self, t: Tile, fluid: &str, net: Option<i32>) -> Option<Tile> {
        let d = Dir::ALL
            .into_iter()
            .filter(|&d| !self.in_box(t + d))
            .find(|&d| !self.occ.contains_key(&(t + d)) && self.pipe_safe(t + d, fluid))?;
        let r = t + d;
        self.add(PlacedEntity {
            fluid: Some(fluid.to_string()),
            net,
            ..PlacedEntity::new(gc::PIPE, Kind::Pipe, r.x, r.y, Dir::N)
        });
        Some(r)
    }
}

/// Moves every port on the box edge one tile out, onto the ring around the box, so inputs and outputs stand out: an
/// input belt gets one more belt behind it (inputs enter the box heading straight in, so lanes stay as they are), an
/// output belt one more in front, a fluid port one more pipe unless that pipe would touch a pipe of another fluid.
/// Ports already outside the box, or whose ring tile is taken, stay where they are, and so does a fluid port on a
/// pipe-to-ground (it sits beside a port of another fluid and is fed through its open side).
pub fn ring_ports(
    entities: &[PlacedEntity],
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
    w: i32,
    h: i32,
    belt_name: &str,
) -> RingedPorts {
    let mut ring = Ring { list: entities.to_vec(), occ: HashMap::new(), w, h };
    for (i, e) in entities.iter().enumerate() {
        for t in e.rect().iter_tiles() {
            ring.occ.insert(t, i);
        }
    }
    // Inputs, one ring tile per port tile (two items sharing a belt move together).
    let mut moved: HashMap<Tile, Tile> = HashMap::new();
    let mut by_tile: IndexMap<Tile, Vec<&SourceSpec>> = IndexMap::new();
    for s in sources {
        by_tile.entry(s.tile).or_default().push(s);
    }
    for (t, group) in &by_tile {
        let t = *t;
        if !ring.in_box(t) {
            continue;
        }
        let Some(e) = ring.at(t) else { continue };
        let (kind, dir, net) = (e.kind, e.dir, e.net);
        if group[0].fluid {
            if kind == Kind::Pipe {
                if let Some(r) = ring.pipe_out(t, &group[0].item, net) {
                    moved.insert(t, r);
                }
            }
            continue;
        }
        if !kind.belt_family() || kind == Kind::Splitter {
            continue;
        }
        let r = t + dir.opposite();
        if ring.in_box(r) || ring.occ.contains_key(&r) {
            continue;
        }
        ring.add(PlacedEntity { net, ..PlacedEntity::new(belt_name, Kind::Belt, r.x, r.y, dir) });
        moved.insert(t, r);
    }
    let new_sources: Vec<SourceSpec> = sources
        .iter()
        .map(|s| match moved.get(&s.tile) {
            Some(&t) => SourceSpec { tile: t, ..s.clone() },
            None => s.clone(),
        })
        .collect();
    let mut new_outputs = Vec::with_capacity(outputs.len());
    for o in outputs {
        new_outputs.push(ring_output(&mut ring, o, belt_name));
    }
    RingedPorts { entities: ring.list, sources: new_sources, outputs: new_outputs }
}

/// Output [o] moved onto the ring, or as it is.
fn ring_output(ring: &mut Ring, o: &OutputSpec, belt_name: &str) -> OutputSpec {
    if !ring.in_box(o.tile) {
        return o.clone();
    }
    let Some(e) = ring.at(o.tile) else { return o.clone() };
    let (kind, dir, net) = (e.kind, e.dir, e.net);
    if o.fluid {
        let r = if kind == Kind::Pipe { ring.pipe_out(o.tile, &o.item, net) } else { None };
        return match r {
            Some(t) => OutputSpec { tile: t, ..o.clone() },
            None => o.clone(),
        };
    }
    if kind != Kind::Belt && kind != Kind::UgOut {
        return o.clone();
    }
    let r = o.tile + dir;
    if ring.in_box(r) || ring.occ.contains_key(&r) {
        return o.clone();
    }
    ring.add(PlacedEntity { net, ..PlacedEntity::new(belt_name, Kind::Belt, r.x, r.y, dir) });
    OutputSpec { tile: r, ..o.clone() }
}
