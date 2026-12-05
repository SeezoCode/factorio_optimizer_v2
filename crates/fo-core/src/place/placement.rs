//! Placed machines (port of src/main/kotlin/place/Placement.kt).

use crate::config::{ConfigSource, RunConfiguration};
use crate::data::game_constants::{self as gc, Flow, GameTables};
use crate::geom::{Dir, Rect, Tile};
use crate::plan::{MachineInstance, ProductionPlan};
use crate::util::jhash::JSet;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// A fluid connection of a placed machine: the pipe tile just outside it, the side it is on, whether it takes or gives
/// fluid, its 1-based index among connections of that flow, and the recipe's fluid there (none: unused).
#[derive(Clone, Debug, PartialEq)]
pub struct ConnTile {
    pub tile: Tile,
    pub side: Dir,
    pub flow: Flow,
    pub index: i32,
    pub fluid: Option<String>,
}

/// Fluid connections of a [machine] of size [w] x [h] at ([x], [y]) with rotation [rot] (0..3) and [mirror], the
/// recipe's fluids on the connections [fluid_in] and [fluid_out] name (fluid -> 1-based index).
#[allow(clippy::too_many_arguments)]
pub fn connections_of(
    g: &GameTables,
    machine: &str,
    w: i32,
    h: i32,
    fluid_in: &IndexMap<String, i32>,
    fluid_out: &IndexMap<String, i32>,
    x: i32,
    y: i32,
    rot: i32,
    mirror: bool,
) -> Vec<ConnTile> {
    let base = g.base_fluid_connections(machine);
    if base.is_empty() {
        return vec![];
    }
    if g.connections_only_with_fluid_recipe(machine) && fluid_in.is_empty() && fluid_out.is_empty() {
        return vec![];
    }
    base.iter()
        .map(|c| {
            let (dx, dy) = gc::place_connection(c, w, h, rot, mirror);
            let by_index = if c.flow == Flow::Input { fluid_in } else { fluid_out };
            ConnTile {
                tile: Tile::new(x + dx, y + dy),
                side: gc::place_side(c, rot, mirror),
                flow: c.flow,
                index: c.index,
                fluid: by_index.iter().find(|(_, v)| **v == c.index).map(|(k, _)| k.clone()),
            }
        })
        .collect()
}

/// Machine [id] (index into the plan's machines) with its top-left at ([x], [y]), turned [rot] (north: as in the
/// connection table) and maybe mirrored. Only machines with fluid connections care about rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlacedMachine {
    pub id: i32,
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub rot: Dir,
    #[serde(default)]
    pub mirror: bool,
}

impl PlacedMachine {
    pub fn new(id: i32, x: i32, y: i32) -> Self {
        PlacedMachine { id, x, y, rot: Dir::N, mirror: false }
    }
    /// Orientation code: quarter turns, plus 4 when mirrored.
    pub fn code(&self) -> i32 {
        self.rot.ordinal() as i32 + if self.mirror { 4 } else { 0 }
    }
}

/// Fluid connections of [inst] at ([x], [y]) turned [rot] (0..3) and maybe mirrored.
pub fn connections(g: &GameTables, inst: &MachineInstance, x: i32, y: i32, rot: i32, mirror: bool) -> Vec<ConnTile> {
    connections_of(g, &inst.machine, inst.w, inst.h, &inst.fluid_in, &inst.fluid_out, x, y, rot, mirror)
}

/// Whether turning or mirroring [inst] changes anything (it has fluid connections).
pub fn orientable(g: &GameTables, inst: &MachineInstance) -> bool {
    !connections(g, inst, 0, 0, 0, false).is_empty()
}

/// Where every machine of a plan stands in a [w] x [h] box.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub w: i32,
    pub h: i32,
    pub machines: Vec<PlacedMachine>,
}

impl Placement {
    pub fn rect(&self, plan: &ProductionPlan, m: &PlacedMachine) -> Rect {
        let inst = &plan.machines[m.id as usize];
        Rect::new(m.x, m.y, inst.w, inst.h)
    }
    pub fn connections(&self, g: &GameTables, plan: &ProductionPlan, m: &PlacedMachine) -> Vec<ConnTile> {
        connections(g, &plan.machines[m.id as usize], m.x, m.y, m.rot.ordinal() as i32, m.mirror)
    }
}

/// Tiles the placer and router keep free: forbidden tiles, reserved rectangles and fixed port tiles inside the box
/// (in the order a Java `HashSet` iterates them).
pub fn static_obstacles(config: &RunConfiguration, plan: &ProductionPlan, w: i32, h: i32) -> JSet<Tile> {
    let mut out = JSet::new();
    let inside = |t: &Tile| (0..w).contains(&t.x) && (0..h).contains(&t.y);
    for r in &config.forbidden_tiles {
        for t in Rect::new(r.x, r.y, r.w, r.h).tiles() {
            if inside(&t) {
                out.insert(t);
            }
        }
    }
    for r in config.reserved_rects(w, h) {
        for t in r.tiles() {
            if inside(&t) {
                out.insert(t);
            }
        }
    }
    for p in &plan.ports {
        for s in &p.specs {
            if let (Some(x), Some(y)) = (s.x, s.y) {
                let t = Tile::new(x, y);
                if inside(&t) {
                    out.insert(t);
                }
            }
        }
    }
    out
}

/// Candidate start tiles of a port in a [w] x [h] box, each with the direction pointing out of the box (or none).
pub fn port_candidates(specs: &[ConfigSource], w: i32, h: i32, corners: bool) -> Vec<(Tile, Option<Dir>)> {
    let mut out: IndexMap<Tile, Option<Dir>> = IndexMap::new();
    fn edge(out: &mut IndexMap<Tile, Option<Dir>>, e: &str, from: Option<i32>, to: Option<i32>, w: i32, h: i32, corners: bool) {
        match e {
            "north" => range(from, to, w, corners).for_each(|i| {
                out.entry(Tile::new(i, 0)).or_insert(Some(Dir::N));
            }),
            "south" => range(from, to, w, corners).for_each(|i| {
                out.entry(Tile::new(i, h - 1)).or_insert(Some(Dir::S));
            }),
            "west" => range(from, to, h, corners).for_each(|i| {
                out.entry(Tile::new(0, i)).or_insert(Some(Dir::W));
            }),
            "east" => range(from, to, h, corners).for_each(|i| {
                out.entry(Tile::new(w - 1, i)).or_insert(Some(Dir::E));
            }),
            "any" => {
                for s in ["north", "east", "south", "west"] {
                    edge(out, s, None, None, w, h, corners);
                }
            }
            _ => {}
        }
    }
    for s in specs {
        match &s.edge {
            Some(e) => edge(&mut out, e, s.from, s.to, w, h, corners),
            None => {
                out.entry(Tile::new(s.x.unwrap(), s.y.unwrap())).or_insert(s.dir.as_deref().map(Dir::from_name));
            }
        }
    }
    out.into_iter().collect()
}

/// The tiles of a side a port may use: [from]..[to] as given, else the whole side, or without its two corners when
/// [corners] is false (fluid ports: a corner belongs to two sides, and a pipe port's ring tile there may land on the
/// other side's ring).
fn range(from: Option<i32>, to: Option<i32>, size: i32, corners: bool) -> std::ops::RangeInclusive<i32> {
    let trim = !corners && size >= 3;
    let lo = from.unwrap_or(if trim { 1 } else { 0 });
    let hi = to.unwrap_or(if trim { size - 2 } else { size - 1 });
    0.max(lo)..=(size - 1).min(hi)
}

/// A hand placement for router tests: machines by recipe.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureMachine {
    pub recipe: String,
    pub x: i32,
    pub y: i32,
    #[serde(default = "north")]
    pub rot: String,
}

fn north() -> String {
    "N".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementFixture {
    pub job: String,
    pub w: i32,
    pub h: i32,
    pub machines: Vec<FixtureMachine>,
}

impl PlacementFixture {
    /// Matches fixture machines to plan instances by recipe, in order.
    pub fn to_placement(&self, plan: &ProductionPlan) -> anyhow::Result<Placement> {
        let mut pool: IndexMap<&str, std::collections::VecDeque<i32>> = IndexMap::new();
        for m in &plan.machines {
            pool.entry(m.recipe.as_str()).or_default().push_back(m.id);
        }
        let mut placed = vec![];
        for fm in &self.machines {
            let id = pool
                .get_mut(fm.recipe.as_str())
                .and_then(|q| q.pop_front())
                .ok_or_else(|| anyhow::anyhow!("Fixture places more {} machines than the plan has", fm.recipe))?;
            placed.push(PlacedMachine { id, x: fm.x, y: fm.y, rot: Dir::from_name(&fm.rot), mirror: false });
        }
        let missing: Vec<String> =
            pool.iter().filter(|(_, q)| !q.is_empty()).map(|(r, q)| format!("{}={}", r, q.len())).collect();
        anyhow::ensure!(missing.is_empty(), "Fixture leaves machines unplaced: {{{}}}", missing.join(", "));
        Ok(Placement { w: self.w, h: self.h, machines: placed })
    }
}
