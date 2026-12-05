//! The validator (port of src/main/kotlin/validate): re-derives belts, items, rates, power, fluids and heat from a
//! layout's entities alone and reports what would not work in the game.

pub mod max_flow;
pub mod spec;
pub mod validator;
pub use spec::*;
pub use validator::*;
