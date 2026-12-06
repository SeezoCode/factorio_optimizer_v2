//! Port of tools/blueprints (analyze.py, testcopy.py, benchmark.py, fetch.py): community blueprints measured the way
//! the optimizer's layouts are measured, test copies of them for the in-game check, the benchmark table of both, and
//! a polite, cached client for factorio.school, where they come from.
//!
//! ```text
//! input      a blueprint from a string, a file, its JSON or a factorio.school record; books walked, listed, picked
//! gamedata   what the analysis needs of the game data: sizes, kinds, reaches, module effects (analyze.py Data)
//! grid       a blueprint's entities on the tile grid, their modules, its belt lines (analyze.py Ent, modules_of,
//!            kind_of, belt_components)
//! analyze    metrics, throughput (and the rate the design can feed itself, a small linear program), layout
//!            patterns; as text, JSON or a map of characters (analyze.py)
//! testcopy   feeds and sinks on a design's open belts, so the in-game check can run it (testcopy.py)
//! benchmark  community designs against the optimizer's runs, as markdown tables (benchmark.py)
//! fetch      factorio.school search and records, at most one request every 2 s, cached outside the repository
//!            (fetch.py)
//! fmt        Python's number formats the reports keep
//! ```
//!
//! Exact parity with the Python scripts is not the aim (the user's call, as for plan-sim and fo-check): they are tested
//! by behaviour, on hand-made blueprints with known answers, and the differences from the scripts are listed in
//! docs/RUST_PORT.md with their reasons.

pub mod analyze;
pub mod benchmark;
pub mod fetch;
pub mod fmt;
pub mod gamedata;
pub mod grid;
pub mod input;
pub mod testcopy;

pub use analyze::{analyze, AnalyzeOptions, Metrics};
pub use gamedata::BpData;
pub use input::{decode, pick, read_input, walk, Book};
