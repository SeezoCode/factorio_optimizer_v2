//! Placement: where machines stand in the box (port of src/main/kotlin/place): placed machines and their fluid
//! connections, the annealing cost model, the annealer and direct-insertion clusters.

pub mod annealer;
pub mod clusters;
pub mod place_model;
pub mod placement;
pub use annealer::*;
pub use clusters::*;
pub use place_model::*;
pub use placement::*;
