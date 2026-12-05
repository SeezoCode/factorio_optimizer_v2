//! Plan-level analysis tools (port of tools/plan-sim): two factory simulators that run a plan without a layout, the
//! LP that finds how far a plan can bend (margin) with the LP-file solver it uses, and three readings of a plan or of
//! an in-game check (structure, balance, waits).

pub mod balance;
pub mod graph;
pub mod lp_file;
pub mod margin;
pub mod plan;
pub mod py;
pub mod sim;
pub mod sim2;
pub mod structure;
pub mod waits;
