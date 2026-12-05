//! Single-recipe rate expansion; port of src/main/kotlin/plan/Rates.kt (the planner proper is [crate::plan::lp]).

use crate::data::data_model::{Recipe, RootData};
use crate::util::kotlin_list;
use anyhow::{ensure, Result};
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

/// item -> the recipe that makes it. Only recipes in the allowed categories that the machine can craft count; recipe
/// names need not equal item names. When several recipes make an item, the overrides pick, then the recipe named
/// like the item, then the alphabetically first one.
pub struct RecipeIndex<'a> {
    by_item: HashMap<String, Vec<&'a Recipe>>,
    overrides: IndexMap<String, String>,
    warned: HashSet<String>,
}

impl<'a> RecipeIndex<'a> {
    pub fn new(
        data: &'a RootData,
        allowed_categories: &[String],
        forbidden_recipes: &[String],
        overrides: IndexMap<String, String>,
        machine: Option<&str>,
    ) -> Result<Self> {
        let machine_categories: Option<Vec<String>> = machine.map(|m| data.crafting_categories(m).to_vec());
        let mut by_item: HashMap<String, Vec<&Recipe>> = HashMap::new();
        for r in data.recipes.values() {
            if !r.in_any(allowed_categories) || forbidden_recipes.contains(&r.name) {
                continue;
            }
            if machine_categories.as_ref().is_some_and(|c| !r.in_any(c)) {
                continue;
            }
            let Some(mp) = &r.main_product else { continue };
            by_item.entry(mp.name.clone()).or_default().push(r);
        }
        for list in by_item.values_mut() {
            list.sort_by(|a, b| a.name.cmp(&b.name));
        }
        for (item, recipe) in &overrides {
            ensure!(
                by_item.get(item).is_some_and(|l| l.iter().any(|r| r.name == *recipe)),
                "recipe_overrides: '{}' is not an allowed recipe making '{}'",
                recipe,
                item
            );
        }
        Ok(RecipeIndex { by_item, overrides, warned: HashSet::new() })
    }

    pub fn recipe_for(&mut self, item: &str, warn: &mut dyn FnMut(String)) -> Option<&'a Recipe> {
        let options = self.by_item.get(item)?;
        if options.len() == 1 {
            return Some(options[0]);
        }
        if let Some(name) = self.overrides.get(item) {
            return options.iter().find(|r| r.name == *name).copied();
        }
        let pick = options.iter().find(|r| r.name == item).copied().unwrap_or(options[0]);
        if self.warned.insert(item.to_string()) {
            let names: Vec<&str> = options.iter().map(|r| r.name.as_str()).collect();
            warn(format!(
                "several recipes make '{}' ({}); using '{}'. Set recipe_overrides to choose.",
                item,
                kotlin_list(&names),
                pick.name
            ));
        }
        Some(pick)
    }
}

/// Items per second of every recipe's main product (by recipe name), and of every raw input.
#[derive(Clone, Debug, Default)]
pub struct Rates {
    pub recipe_output: IndexMap<String, f64>,
    pub raw: IndexMap<String, f64>,
    pub fluids: IndexMap<String, f64>,
}

/// Expands targets (main product items/s) into recipe output rates and raw-input rates. Raw = no allowed recipe makes
/// it. Fluid ingredients are collected separately.
pub fn compute_rates(
    targets: &[(String, f64)],
    index: &mut RecipeIndex,
    warn: &mut dyn FnMut(String),
) -> Result<Rates> {
    let mut rates = Rates::default();
    fn demand(
        item: &str,
        rate: f64,
        depth: i32,
        index: &mut RecipeIndex,
        rates: &mut Rates,
        warn: &mut dyn FnMut(String),
    ) -> Result<()> {
        ensure!(depth < 64, "Recipe loop while expanding '{}'", item);
        let Some(recipe) = index.recipe_for(item, warn) else {
            *rates.raw.entry(item.to_string()).or_insert(0.0) += rate;
            return Ok(());
        };
        *rates.recipe_output.entry(recipe.name.clone()).or_insert(0.0) += rate;
        let crafts = rate / recipe.main_product.as_ref().unwrap().expected_amount();
        for ing in &recipe.ingredients {
            if ing.is_fluid() {
                *rates.fluids.entry(ing.name.clone()).or_insert(0.0) += crafts * ing.amount;
            } else {
                demand(&ing.name, crafts * ing.amount, depth + 1, index, rates, warn)?;
            }
        }
        Ok(())
    }
    for (item, amount) in targets {
        if index.recipe_for(item, warn).is_none() {
            warn(format!("target '{}' has no allowed recipe; it would be a raw input, skipped", item));
        } else {
            demand(item, *amount, 0, index, &mut rates, warn)?;
        }
    }
    Ok(rates)
}

/// Machines needed: ceil(r * e / (a * s)), with a small tolerance so 2.0000001 does not become 3.
pub fn machine_count(output_rate: f64, recipe: &Recipe, crafting_speed: f64) -> i32 {
    let exact =
        output_rate * recipe.energy / (recipe.main_product.as_ref().unwrap().expected_amount() * crafting_speed);
    1.max((exact - 1e-9).ceil() as i32)
}

/// [machine_count] for a machine of the game data at a quality.
pub fn machine_count_in(data: &RootData, output_rate: f64, recipe: &Recipe, machine: &str, quality: &str) -> i32 {
    machine_count(output_rate, recipe, data.crafting_speed(machine, quality))
}
