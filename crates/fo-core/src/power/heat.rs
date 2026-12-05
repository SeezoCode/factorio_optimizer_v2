//! Aquilo heating (port of src/main/kotlin/power/Heat.kt).

use crate::geom::{Dir, Kind, PlacedEntity, Tile};

/// Whether [e] freezes without heat: everything but heat pipes, chests, infinity pipes and loaders; poles with [poles].
pub fn needs_heat(e: &PlacedEntity, poles: bool) -> bool {
    match e.kind {
        Kind::Pole => poles,
        Kind::HeatPipe | Kind::Chest | Kind::InfinityChest | Kind::InfinityPipe | Kind::LoaderIn | Kind::LoaderOut => {
            false
        }
        _ => true,
    }
}

/// Tiles sharing an edge with [e]'s footprint, outside it.
pub fn edge_neighbours(e: &PlacedEntity) -> Vec<Tile> {
    let r = e.rect();
    Dir::ALL.iter().flat_map(|d| r.side_tiles(*d, 1)).collect()
}
