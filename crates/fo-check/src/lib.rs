//! Port of tools/factorio-verify/verify.py (the in-game check's launcher), tools/py-campaign/launch.py's levels and
//! tools/factory-flow/tag.py: a run's test blueprint built in a headless Factorio server, run and judged.
//!
//! The check's own script stays in Lua (mods/factorio-optimizer-verify/control.lua, the verify mod); this crate puts
//! together the `params` table it starts with, runs the game over RCON, and judges the report it writes.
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
//! analysis  the scripts run by hand on a finished check's output (shortfall, starve, chains, stall, why, pipes,
//!           nets)
//! live      a running check: Lua queries over RCON (live.py, the probes), stop and clean up (probes/stop.sh,
//!           clean.py)
//! probes    the probes' readings: recipes behind plan now (peek2.py, chainlive.py, item.py), a run by the hour
//!           (sum.py), loop samples (sa.py)
//! blocks    blocks.py: each block of a factory run checked on its own, looking for machines that lock up
//! bench     bench.py: jobs solved through the `fo` phases and checked in the game, a line each
//! pack      tools/factory-flow/pack.py: the factory-flow mod zipped for a game's mods folder
//! protos    tools/flow-sim/dump_protos.py: the game's prototypes for the flow simulator's model builder
//! sandbox   tools/flow-combinator/test/sandbox.py: a small game with the flow-combinator mod, Lua chunks over RCON
//! ```

pub mod analysis;
pub mod bench;
pub mod blocks;
pub mod live;
pub mod pack;
pub mod probes;
pub mod protos;
pub mod sandbox;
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
pub use options::{Level, Options, Spec, GROUPS};
pub use params::{build_params, Prepared};
pub use tag::tag_blueprint;
