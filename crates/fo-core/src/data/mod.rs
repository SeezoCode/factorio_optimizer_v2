//! Game data: recipes, items, fluids, machines (port of src/main/kotlin/data).

pub mod data_model;
pub mod game_constants;
pub mod loader;
pub mod temperatures;

pub use data_model::*;
pub use game_constants::{
    game, is_chest, register, BeltTier, GameTables, InserterSpec, PoleSpec, MARKER_TILES, MAX_BELT_STACK, QUALITIES,
};
pub use loader::{load_default_data, load_root_data, read_resource_or_file};
pub use temperatures::{fluid_at, game_name, temperature_of};
