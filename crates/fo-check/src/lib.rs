//! Port of tools/factorio-verify/verify.py (the in-game check's launcher), tools/py-campaign/launch.py's levels and
//! tools/factory-flow/tag.py: a run's test blueprint built in a headless Factorio server, run and judged.
//!
//! The check's own script stays in Lua (tools/factorio-verify/control.lua, the verify mod); this crate puts together
//! the `params` table it starts with, runs the game over RCON, and judges the report it writes.
//!
//! ```text
//! options   verify.py's options (Options) and the help levels L0..L5 (Level)
//! inputs    what a check reads: blueprint, job, ports.json, the built plan (CheckInputs), where the game is (GameEnv)
//! params    the params table for /verify_start, and the tagged blueprint (build_params)
//! tag       tag.py: flow-mod tags and the built copy's parts merged in (tag_blueprint)
//! mods      which mods a check enables, and the game's folders for it
//! rcon      the RCON client
//! launch    the game run (run_game) and the whole check to its verdict (check)
//! judge     the verdict, word for word as verify.py prints it, and as data
//! py        Python's number formats, sums and json.dumps, so the text and the table come out as verify.py's
//! export    tools/factorio-exporter/export.py: the game data exported from a local Factorio with mods (the
//!           exporter mod asked over RCON on the same kind of headless server)
//! ```

pub mod export;
pub mod inputs;
pub mod judge;
pub mod launch;
pub mod mods;
pub mod options;
pub mod params;
pub mod py;
pub mod rcon;
pub mod tag;

pub use inputs::{CheckInputs, GameEnv};
pub use judge::{judge, JudgeOptions, Verdict};
pub use launch::{check, plan, run_game, CheckEnd, CheckResult, Control, GameEnd};
pub use options::{Level, Options};
pub use params::{build_params, Prepared};
pub use tag::tag_blueprint;
