//! The factory optimizer (port of the Kotlin version in src/main/kotlin; see docs/RUST_PORT.md).
//!
//! From a job (targets, game data, settings) to a valid factory blueprint: game data ([data]), geometry and layouts
//! ([geom]), jobs and tuning (`config`), blueprints (`emit`), the production plan (`plan`), the validator
//! (`validate`), routing (`route`), placement (`place`), power, beacons and test copies (`power`), the layout search
//! (`search`) and factories of blocks (`blocks`).

pub mod config;
pub mod data;
pub mod emit;
pub mod geom;
pub mod place;
pub mod plan;
pub mod power;
pub mod route;
pub mod search;
pub mod blocks;
pub mod util;
pub mod validate;
