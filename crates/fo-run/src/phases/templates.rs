//! Ready-made block layouts (Kotlin blocks/Templates.kt, ported as fo_core::blocks::templates): the split keeps
//! machine columns in blocks of their own, the block search is offered the templates' layouts next to what it finds,
//! and a single box's search starts from one where it fits.

use super::Ctx;
use fo_core::blocks::templates;
use fo_core::config::{BlocksConfig, RunConfiguration};
use fo_core::data::RootData;
use fo_core::plan::ProductionPlan;
use fo_core::search::TrialResult;
use indexmap::IndexMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

/// Recipes to keep in blocks of their own, each with the most machines per block (Templates.columnRecipes, as
/// runFactory asks: the job's template_ingredients, template_min_machines, half its max_machines, template_columns).
pub fn column_recipes(ctx: &Ctx, plan: &ProductionPlan, config: &RunConfiguration, cfg: &BlocksConfig) -> IndexMap<String, i32> {
    let pure = templates::column_recipes(
        plan,
        config,
        cfg.template_ingredients,
        cfg.template_min_machines,
        cfg.max_machines / 2,
        cfg.template_columns,
    );
    if !pure.is_empty() {
        let each: Vec<String> = pure
            .iter()
            .map(|(r, cap)| if *cap == i32::MAX { r.clone() } else { format!("{r} (at most {cap} a block)") })
            .collect();
        ctx.say(&format!("templates: machine columns kept in blocks of their own: {}", each.join(", ")));
    }
    pure
}

/// Ready-made layouts for a block's plan (Templates.layouts), smallest first; a panic in them is an error (as
/// runFactory's runCatching), the block then searched without.
pub fn layouts(data: &RootData, config: &RunConfiguration, plan: &ProductionPlan) -> Result<Vec<TrialResult>, String> {
    layouts_noted(data, config, plan, &mut |_| {})
}

/// [layouts], with [note] hearing why there is none.
pub fn layouts_noted(
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    note: &mut dyn FnMut(String),
) -> Result<Vec<TrialResult>, String> {
    catch_unwind(AssertUnwindSafe(|| templates::layouts(data, config, plan, note))).map_err(|p| {
        p.downcast_ref::<String>()
            .cloned()
            .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "a panic".into())
    })
}
