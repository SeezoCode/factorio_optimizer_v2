//! flow-sim: a fast model of a Factorio factory's item flow (moved from tools/flow-sim into the workspace).
//!
//! The model's input is a JSON document in the schema of the in-game check's export
//! (mods/factorio-optimizer-verify/control.lua `flow_sim_export`): every entity of the factory as built, the recipes,
//! items and fluids it uses, and the check's own records (sources, sinks, loop starters, relief exits, its params). It
//! comes either from the game (fo-check --export-model / --export-only) or from the optimizer's own layout
//! ([model::model_from_blueprint]), which needs no game; the game's export stays as the calibration of the second
//! (tests/model.rs).
//!
//! - [load]: the World from a model document.
//! - [run]: a run of the model (the step loop, its progress, a stop flag) and its report.
//! - [model]: the model document from a blueprint, the game data and the check's params.
//! - [world], [sim], [step], [belts], [cells], [native]: the model's state and one step of it.
//! - [diag]: diagnostics of a run (`--diagnose`, `--chain`).
//! - [upgrade]: an old export's missing fields (products' chances, fuel categories, util), filled in as it is read.
//! - [tools]: the binary's helper subcommands (compare, replay, verdicts, series, mseries, supply, sweep, upgrade),
//!   ports of tools/flow-sim's scripts.

// The step code works on parallel arrays by index (belts, lanes, machines, cells), and its tables are tuples.
#![allow(clippy::needless_range_loop, clippy::type_complexity, clippy::too_many_arguments)]

pub mod belts;
pub mod cells;
pub mod diag;
pub mod json;
pub mod load;
pub mod model;
pub mod native;
pub mod run;
pub mod sim;
pub mod step;
pub mod tools;
pub mod upgrade;
pub mod world;
