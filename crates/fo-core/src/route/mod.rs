//! Stage 3: routing. Belts (and pipes) between the placed machines, by negotiated congestion ([path_finder]), with
//! direct insertion between neighbours ([access]) and the pieces around it.

pub mod access;
pub mod min_heap;
pub mod path_finder;
pub mod pipes;
pub mod spoilage;

pub use access::{AccessOption, DiLink, EffectiveTerminal};
pub use path_finder::{route, ChainStat, RouteProblem, RouteResult, RouteStats};
