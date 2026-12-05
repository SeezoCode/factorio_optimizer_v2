//! Placed machines (port of src/main/kotlin/place/Placement.kt).

use crate::data::game_constants::{self as gc, Flow, GameTables};
use crate::geom::{Dir, Tile};
use indexmap::IndexMap;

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
