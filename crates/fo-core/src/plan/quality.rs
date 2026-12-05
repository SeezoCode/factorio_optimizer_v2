//! Quality production ([crate::config::QualityProductionConfig]); port of src/main/kotlin/plan/Quality.kt. Items of
//! a better quality are items of their own, named "name@quality" ("iron-gear-wheel@rare"; normal keeps the plain
//! name), and so are recipes ("iron-gear-wheel@rare" takes rare plates and makes rare gears, or better). Every recipe
//! that makes what the targets need gets a variant per quality; its machine's quality modules ([quality_chance])
//! spread each item product over that quality and the ones above it: one tier up with the chance, each further tier
//! with that tier's chain probability (10 %; in 2.0 data, its next probability). Recyclers (with their own quality
//! modules) take what is not wanted back to a quarter of its ingredients, of the same quality or better: the planner
//! may loop items through them to climb (upcycling). Fluids have no quality.
//!
//! Everything after this sees plain recipes and items: the planner, the router (a machine with several products gets
//! an inserter per product it hands on), the validator, and the blueprint (recipe "x@rare" is recipe x of quality
//! rare, a filter "x@rare" matches rare x only). What the plan sends out of the block that is not a target (the other
//! qualities) leaves together on one mixed belt on [crate::config::QualityProductionConfig::leftovers].
//!
//! Known difference: the Kotlin version kept recipes and items in a hash map here (Java hash order); this keeps the
//! data's order with the variants after it. Only the order of the planner's columns depends on it.

use crate::config::{MixedOutput, RunConfiguration};
use crate::data::data_model::{Recipe, RootData};
use crate::data::QUALITIES;
use crate::emit::{split_quality, with_quality};
use crate::plan::lp::{default_raw, effective_machines, self_recycling, RECYCLING_CATEGORIES};
use crate::plan::modules::{
    checked_beacon_spec, job_module_multiplier, machine_modules, planned_beacons, quality_effect,
};
use indexmap::IndexSet;
use std::collections::{HashSet, VecDeque};

/// The data and job with quality production's variants (both unchanged without quality production).
pub fn with_quality_production(data: &RootData, config: &RunConfiguration) -> (RootData, RunConfiguration) {
    let Some(qp) = &config.quality_production else { return (data.clone(), config.clone()) };
    let tiers = QUALITIES;
    let chain_prob: Vec<f64> = tiers.iter().map(|t| data.quality.get(*t).map(|q| q.chain()).unwrap_or(0.0)).collect();
    let machines = effective_machines(config, Some(data));
    let machine_for =
        |r: &Recipe| -> Option<String> { machines.iter().find(|m| r.in_any(data.crafting_categories(m))).cloned() };
    let mut raw: HashSet<String> = match &config.raw_resources {
        Some(r) => r.iter().cloned().collect(),
        None => default_raw(data),
    };
    raw.extend(config.sources.iter().map(|s| s.name.clone()));

    // The recipes that make what the targets need, down to raw resources (recycling apart, added below).
    let mut needed: VecDeque<String> = config.targets.iter().map(|t| split_quality(&t.name).0).collect();
    let mut seen: HashSet<String> = needed.iter().cloned().collect();
    let mut chain: IndexSet<String> = IndexSet::new();
    while let Some(item) = needed.pop_front() {
        if raw.contains(&item) {
            continue;
        }
        for r in data.recipes.values() {
            let ok = !r.in_any(&RECYCLING_CATEGORIES)
                && r.products.iter().any(|p| p.name == item)
                && !config.forbidden_recipes.contains(&r.name)
                && config.recipe_overrides.get(&item).is_none_or(|o| *o == r.name)
                && machine_for(r).is_some();
            if ok && chain.insert(r.name.clone()) {
                for i in r.ingredients.iter().filter(|i| !i.is_fluid()) {
                    if seen.insert(i.name.clone()) {
                        needed.push_back(i.name.clone());
                    }
                }
            }
        }
    }
    let chain: Vec<&Recipe> = chain.iter().map(|n| &data.recipes[n]).collect();
    let mut chain_items: IndexSet<String> = IndexSet::new();
    for r in &chain {
        for i in r.ingredients.iter().filter(|i| !i.is_fluid()) {
            chain_items.insert(i.name.clone());
        }
        for p in r.products.iter().filter(|p| p.type_ != "fluid") {
            chain_items.insert(p.name.clone());
        }
    }
    let recycling: Vec<&Recipe> = if !qp.recycle {
        Vec::new()
    } else {
        data.recipes
            .values()
            .filter(|r| {
                r.in_any(&RECYCLING_CATEGORIES)
                    && !self_recycling(r)
                    && r.ingredients.len() == 1
                    && chain_items.contains(&r.ingredients[0].name)
            })
            .collect()
    };

    // Shares of tiers [i] and up a product of tier [i] lands in, with quality chance [q].
    let spread = |i: usize, q: f64| -> Vec<(usize, f64)> {
        if q <= 0.0 || i == tiers.len() - 1 {
            return vec![(i, 1.0)];
        }
        let mut out = vec![(i, 1.0 - q)];
        let mut reach = q; // chance of getting to tier j at least
        for (j, &cp) in chain_prob.iter().enumerate().skip(i + 1) {
            let further = if j == tiers.len() - 1 { 0.0 } else { cp };
            out.push((j, reach * (1.0 - further)));
            reach *= further;
        }
        out
    };
    let variant = |r: &Recipe, i: usize| -> Recipe {
        let machine = machine_for(r).unwrap_or_else(|| "recycler".into());
        let q = quality_chance(data, config, r, &machine, tiers[i]);
        let item = |name: &str| with_quality(name, Some(tiers[i]));
        let mut v = r.clone();
        v.name = with_quality(&r.name, Some(tiers[i]));
        for ing in v.ingredients.iter_mut().filter(|i| !i.is_fluid()) {
            ing.name = item(&ing.name);
        }
        v.products = r
            .products
            .iter()
            .flat_map(|p| {
                if p.type_ == "fluid" {
                    vec![p.clone()]
                } else {
                    spread(i, q)
                        .into_iter()
                        .map(|(j, share)| {
                            let mut c = p.clone();
                            c.name = with_quality(&p.name, Some(tiers[j]));
                            c.probability = Some(p.chance() * share);
                            c.independent_probability = None;
                            c.shared_probability = None;
                            c.extra_count_fraction = p.extra_count_fraction.map(|e| e * share);
                            c
                        })
                        .collect()
                }
            })
            .collect();
        if let Some(mp) = v.main_product.as_mut() {
            if mp.type_ != "fluid" {
                mp.name = item(&mp.name);
            }
        }
        v
    };
    let mut recipes = data.recipes.clone();
    for r in chain.iter().chain(recycling.iter()) {
        for i in 0..tiers.len() {
            let v = variant(r, i);
            recipes.insert(v.name.clone(), v);
        }
    }
    let mut items = data.items.clone();
    let mut variant_items: Vec<String> = Vec::new();
    let mut all: IndexSet<String> = chain_items.clone();
    for r in &recycling {
        for p in r.products.iter().filter(|p| p.type_ != "fluid") {
            all.insert(p.name.clone());
        }
    }
    for name in &all {
        let Some(base) = data.items.get(name) else { continue };
        for t in &tiers[1..] {
            let n = with_quality(name, Some(t));
            let mut it = base.clone();
            it.name = n.clone();
            items.insert(n.clone(), it);
            variant_items.push(n);
        }
    }
    // What leaves that is not a target (other qualities, normal included) shares one mixed belt.
    let mut leftovers: IndexSet<String> = IndexSet::new();
    for n in variant_items.iter().chain(chain_items.iter()) {
        leftovers.insert(n.clone());
    }
    let leftovers: Vec<String> =
        leftovers.into_iter().filter(|n| config.targets.iter().all(|t| t.name != *n) && !raw.contains(n)).collect();
    let mixed = MixedOutput {
        items: leftovers.into_iter().filter(|n| config.mixed_outputs.iter().all(|m| !m.items.contains(n))).collect(),
        edge: qp.leftovers.clone(),
    };
    let mut cfg = config.clone();
    cfg.mixed_outputs.push(mixed);
    // Recyclers do the climbing: allowed (only the recipes here), and in the machines.
    if qp.recycle {
        if let Some(ms) = cfg.machines.as_mut() {
            if !ms.iter().any(|m| m == "recycler") {
                ms.push("recycler".into());
            }
        }
    }
    let mut out = data.clone();
    out.recipes = recipes;
    out.items = items;
    (out, cfg)
}

/// Chance a craft of [recipe] in [machine] comes out one tier better: the quality effects of its modules (quality
/// modules add, speed modules take away; bonuses times the module quality's multiplier) and of planned beacons, times
/// the next probability of the craft's quality [tier]. 2.0 data has effects ten times larger and a next probability
/// of 10 % (0.25 x 0.1); 2.1 data has the effect itself and 100 % (0.025 x 1): 2.5 % either way. [W] VERIFY (v28)
pub fn quality_chance(data: &RootData, config: &RunConfiguration, recipe: &Recipe, machine: &str, tier: &str) -> f64 {
    if !recipe.allowed_effects.quality {
        return 0.0;
    }
    let mult = job_module_multiplier(data, config);
    let own: f64 = machine_modules(data, config, recipe, machine).iter().map(|m| quality_effect(data, m, mult)).sum();
    let beacons = planned_beacons(data, config, recipe, machine);
    let from_beacons = match checked_beacon_spec(data, config) {
        Some(b) if beacons > 0 => {
            b.effectivity
                * (beacons as f64).sqrt()
                * b.modules.iter().map(|m| quality_effect(data, m, mult)).sum::<f64>()
        }
        _ => 0.0,
    };
    ((own + from_beacons) * data.quality.get(tier).map(|q| q.next_probability).unwrap_or(0.0)).clamp(0.0, 1.0)
}
