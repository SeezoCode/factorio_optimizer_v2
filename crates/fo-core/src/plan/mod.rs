//! The production plan (port of src/main/kotlin/plan): targets -> recipe rates (a linear program) -> machines, ports,
//! terminals and nets.
pub mod build;
pub mod byproducts;
pub mod launches;
pub mod lp;
pub mod model;
pub mod modules;
pub mod quality;
pub mod rates;
pub mod solver;
pub mod sushi;

pub use build::{build_plan, build_plan_run, build_plan_with, loop_carriers, loop_seeds, overflow_items};
pub use byproducts::{with_raw_byproducts, BYPRODUCT_SUFFIX};
pub use launches::{is_launch, with_launch_products, LAUNCH_MARK};
pub use lp::{PlanRun, PlanStep, StepSink};
pub use model::*;
pub use modules::{beacon_need, beacon_spec, in_beacon_range, BeaconSpec};
pub use quality::with_quality_production;
pub use sushi::{pack_sushi, sushi_split_items, with_block_loops};

use crate::config::RunConfiguration;
use crate::data::data_model::RootData;

/// The game data and job the planner works on, as the Kotlin version's Main prepared them: quality production's
/// variants, raw by-products renamed, rocket launch products.
pub fn prepare(data: &RootData, config: &RunConfiguration) -> (RootData, RunConfiguration) {
    let (data1, config) = with_quality_production(data, config);
    let data = with_launch_products(with_raw_byproducts(data1, &config));
    (data, config)
}
