//! A run of the optimizer as phases in a run folder (docs/RUST_PORT.md, "Agreed design"): plan, then split, blocks,
//! stitch (on command only) for a factory of blocks or search for one box, then emit, sim and check. Each phase runs
//! on its own (started, stopped, run again), reads what earlier phases wrote, records the hashes of what it read
//! (so the UI can show a phase as stale when they change), reports everything to the run's event log, and answers
//! the commands sent to it.

pub mod commands;
pub mod events;
pub mod phases;
pub mod results;
pub mod rundir;
pub mod series;
pub mod verdicts;

pub use phases::{run_phase, Outcome, PhaseOptions};
pub use rundir::{Phase, PhaseState, RunDir};
