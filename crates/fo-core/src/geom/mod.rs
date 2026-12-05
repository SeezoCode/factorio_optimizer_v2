//! Geometry and layouts (port of src/main/kotlin/geom).

#[allow(clippy::module_inception)]
pub mod geom;
pub mod layout;

pub use geom::{Dir, GridDims, Rect, Tile};
pub use layout::{border_tiles, CircuitCondition, GroundTile, Kind, Layout, PlacedEntity};
