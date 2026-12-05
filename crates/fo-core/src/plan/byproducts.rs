//! Raw resources made as by-products; port of src/main/kotlin/plan/Byproducts.kt.

use crate::config::RunConfiguration;
use crate::data::data_model::RootData;
use crate::plan::lp::{burn_allowed, default_raw};
use std::collections::{BTreeSet, HashSet};

/// Suffix of a raw resource made as a by-product, which leaves instead of being used ("stone#byproduct").
pub const BYPRODUCT_SUFFIX: &str = "#byproduct";

/// Raw resources made as by-products ([RunConfiguration::raw_byproducts] "leave", the default). Pyanodon's copper
/// screener and crusher give stone besides copper; if that stone went to the machines that also take raw stone, they
/// would take the raw stone (a full belt, a full pipe) as readily, and in a game the by-product backs up whenever they
/// need less than both bring: then the screener stops, and copper with it. (A 57-machine Py factory stood at 3% of
/// its plan this way.)
///
/// So a raw resource (the job's raw_resources and sources, or the data's) that a recipe with other products makes,
/// and does not take, is made as an item of its own, "name#byproduct", that nothing uses: it leaves the block like
/// any surplus, and what needs the resource takes it raw. A machine making only the resource is left as it is (when
/// raw supply fills its belt, only it waits). Names go back to the game's with [crate::data::temperatures::game_name],
/// as temperatures do.
pub fn with_raw_byproducts(data: RootData, config: &RunConfiguration) -> RootData {
    if config.raw_byproducts != "leave" {
        return data;
    }
    let mut raw: HashSet<String> = match &config.raw_resources {
        Some(r) => r.iter().cloned().collect(),
        None => default_raw(&data),
    };
    raw.extend(config.sources.iter().map(|s| s.name.clone()));
    let targets: HashSet<&str> = config.targets.iter().map(|t| t.name.as_str()).collect();
    // (Sorted: the Kotlin version added the new items in hash order.)
    let mut renamed: BTreeSet<String> = BTreeSet::new();
    let mut recipes = data.recipes.clone();
    for r in recipes.values_mut() {
        let made: HashSet<&str> =
            r.products.iter().filter(|p| p.expected_amount() > 0.0).map(|p| p.name.as_str()).collect();
        if made.len() < 2 {
            continue;
        }
        let taken: HashSet<&str> = r.ingredients.iter().map(|i| i.name.as_str()).collect();
        let leave: HashSet<String> = made
            .iter()
            .filter(|m| raw.contains(**m) && !taken.contains(**m) && !targets.contains(**m))
            .map(|m| m.to_string())
            .collect();
        if leave.is_empty() || leave.len() == made.len() {
            continue;
        }
        for p in r.products.iter_mut().filter(|p| leave.contains(&p.name)) {
            p.name.push_str(BYPRODUCT_SUFFIX);
        }
        if let Some(m) = r.main_product.as_mut().filter(|m| leave.contains(&m.name)) {
            m.name.push_str(BYPRODUCT_SUFFIX);
        }
        renamed.extend(leave);
    }
    if renamed.is_empty() {
        return data;
    }
    let mut items = data.items.clone();
    let mut fluids = data.fluids.clone();
    for n in &renamed {
        let name = format!("{}{}", n, BYPRODUCT_SUFFIX);
        if let Some(i) = data.items.get(n) {
            let mut i = i.clone();
            i.name = name.clone();
            items.insert(name.clone(), i);
        }
        if let Some(f) = data.fluids.get(n) {
            let mut f = f.clone();
            f.name = name.clone();
            fluids.insert(name, f);
        }
    }
    // sinks.burn: such a by-product is destroyed by the void recipe of the resource it is, under its own name here.
    let voids: Vec<_> = recipes
        .values()
        .filter(|r| {
            burn_allowed(r, config)
                && renamed.contains(&r.ingredients[0].name)
                && items.contains_key(&format!("{}{}", r.ingredients[0].name, BYPRODUCT_SUFFIX))
        })
        .map(|r| {
            let mut v = r.clone();
            v.name = format!("{}{}", r.name, BYPRODUCT_SUFFIX);
            v.ingredients = vec![r.ingredients[0].clone()];
            v.ingredients[0].name = format!("{}{}", r.ingredients[0].name, BYPRODUCT_SUFFIX);
            v
        })
        .collect();
    for v in voids {
        recipes.insert(v.name.clone(), v);
    }
    RootData { recipes, items, fluids, ..data }
}
