//! Ready-made block layouts (Kotlin blocks/Templates.kt): the split keeps machine columns in blocks of their own, and
//! the block search is offered the templates' layouts next to what it finds. The port of Templates.kt is under way;
//! until it is in, there are no templates (the log says so once) and the search finds every block's layout itself.

use super::Ctx;
use fo_core::config::{BlocksConfig, RunConfiguration};
use fo_core::data::RootData;
use fo_core::plan::ProductionPlan;
use fo_core::search::TrialResult;
use indexmap::IndexMap;

/// Recipes to keep in blocks of their own, each with the most machines per block (Templates.columnRecipes).
pub fn column_recipes(
    ctx: &Ctx,
    _plan: &ProductionPlan,
    _config: &RunConfiguration,
    _cfg: &BlocksConfig,
) -> IndexMap<String, i32> {
    ctx.say("templates: not available in this version yet; no machine columns kept apart");
    IndexMap::new()
}

/// Ready-made layouts for a block's plan (Templates.layouts).
pub fn layouts(
    _data: &RootData,
    _config: &RunConfiguration,
    _plan: &ProductionPlan,
) -> Result<Vec<TrialResult>, String> {
    Ok(vec![])
}
