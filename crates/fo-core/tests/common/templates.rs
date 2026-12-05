//! What a machine column template must be, whatever the Kotlin version made (tests/templates.rs and
//! tests/template_parity.rs check every layout and recipe map with these).

use fo_core::blocks::column_capacity;
use fo_core::blocks::column_machine;
use fo_core::config::RunConfiguration;
use fo_core::data::game_constants::game;
use fo_core::data::RootData;
use fo_core::geom::{Kind, Tile};
use fo_core::plan::{MachineInstance, ProductionPlan};
use fo_core::route::spoilage::spoil_prone;
use fo_core::search::trial::validation_spec;
use fo_core::search::TrialResult;
use fo_core::validate::validate;
use indexmap::IndexMap;
use std::collections::HashSet;

/// What is wrong with template layout [t] of [plan], or none: it validates on its own (power included, only its
/// port tiles outside the box), holds every machine of the plan once, has a source or output for every port of the
/// plan, and is the size it claims (machines inside the box, everything else inside or on the ring around it but the
/// ends the block builds for its ports; ports on the ring).
pub fn template_faults(data: &RootData, config: &RunConfiguration, plan: &ProductionPlan, t: &TrialResult) -> Option<String> {
    let Some(layout) = t.layout.as_ref() else { return Some("no layout".into()) };
    let Some(placement) = t.placement.as_ref() else { return Some("no placement".into()) };
    if !t.success || t.stage != "ok" {
        return Some(format!("not a success (stage {})", t.stage));
    }
    let (w, h) = (t.w, t.h);
    if (layout.w, layout.h) != (w, h) || (placement.w, placement.h) != (w, h) {
        return Some(format!(
            "claims {w} x {h}, its layout is {} x {}, its placement {} x {}",
            layout.w, layout.h, placement.w, placement.h
        ));
    }
    let n = plan.machines.len();
    let machines = layout.entities.iter().filter(|e| e.kind == Kind::Machine).count();
    let ids: HashSet<i32> = placement.machines.iter().map(|m| m.id).collect();
    if machines != n || placement.machines.len() != n || ids != (0..n as i32).collect() {
        return Some(format!("{machines} machines in the layout, {} placed, for {n} in the plan", placement.machines.len()));
    }
    let have: HashSet<i32> = t.sources.iter().map(|s| s.port).chain(t.outputs.iter().map(|o| o.port)).collect();
    if let Some(p) = plan.ports.iter().find(|p| !have.contains(&p.id)) {
        return Some(format!("no end for port {} ({}{})", p.id, if p.output { "out " } else { "in " }, p.item));
    }
    let inside = |t: &Tile| t.x >= 0 && t.y >= 0 && t.x < w && t.y < h;
    let on_ring = |t: &Tile| t.x >= -1 && t.y >= -1 && t.x <= w && t.y <= h && !inside(t);
    // Ports whose end the block builds (a chest, provider, requester or fluid void: route::with_port_ends) have it
    // just outside the box, beyond their ring tile, with a pole beside it.
    let built_end = |port: i32| plan.ports.iter().any(|p| p.id == port && p.end != "edge");
    let ends: Vec<Tile> = t
        .sources
        .iter()
        .filter(|s| built_end(s.port))
        .map(|s| s.tile)
        .chain(t.outputs.iter().filter(|o| built_end(o.port)).map(|o| o.tile))
        .collect();
    let by_end = |t: &Tile| ends.iter().any(|e| (e.x - t.x).abs().max((e.y - t.y).abs()) <= 6);
    let mut beyond: HashSet<Tile> = HashSet::new();
    for e in &layout.entities {
        let r = e.rect();
        let ok = if e.kind == Kind::Machine {
            r.tiles().iter().all(inside)
        } else {
            r.tiles().iter().all(|t| inside(t) || on_ring(t) || (by_end(t) && beyond.insert(*t)) || beyond.contains(t))
        };
        if !ok {
            return Some(format!("{} at ({}, {}) is outside the {w} x {h} box", e.name, e.x, e.y));
        }
    }
    if config.ports_on_ring {
        if let Some(s) = t.sources.iter().map(|s| s.tile).chain(t.outputs.iter().map(|o| o.tile)).find(|p| !on_ring(p)) {
            return Some(format!("port end at ({}, {}) is not on the ring", s.x, s.y));
        }
    }
    let mut outside: HashSet<Tile> = t.sources.iter().map(|s| s.tile).chain(t.outputs.iter().map(|o| o.tile)).collect();
    outside.extend(beyond);
    let spec = validation_spec(data, plan, config, placement, &t.sources, true, &outside, &t.outputs);
    let errors = validate(layout, &spec);
    if !errors.is_empty() {
        return Some(format!("{} validation errors, the first: {:?}", errors.len(), errors[0]));
    }
    None
}

/// What is wrong with columnRecipes' [result] for [plan] with [max_ingredients], [min_machines], [min_cap] and
/// [columns], or none: a recipe it keeps has machines of one kind that a column takes, not too few of them, and a cap
/// whose machines one block's columns hold (their belts carry what they take and make); a recipe it leaves out could
/// not be kept.
pub fn column_recipes_faults(
    plan: &ProductionPlan,
    config: &RunConfiguration,
    max_ingredients: i32,
    min_machines: i32,
    min_cap: i32,
    columns: i32,
    result: &IndexMap<String, i32>,
) -> Option<String> {
    if !config.ports_on_ring || config.heat.mode != "off" {
        return (!result.is_empty()).then(|| "recipes kept without ports on the ring or with heating".to_string());
    }
    let mut groups: IndexMap<&str, Vec<MachineInstance>> = IndexMap::new();
    for m in &plan.machines {
        groups.entry(m.recipe.as_str()).or_default().push(m.clone());
    }
    let modules = columns.clamp(1, 2);
    let belt = game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size).throughput;
    let lane = belt / 2.0 * 0.95;
    for (r, ms) in &groups {
        let eligible = ms.len() as i32 >= min_machines
            && ms.iter().all(column_machine)
            && ms.iter().all(|m| m.machine == ms[0].machine)
            && ms[0].demand.len() as i32 <= max_ingredients
            && !(config.spoilage.mode != "off" && ms.iter().any(spoil_prone));
        let Some(&cap) = result.get(*r) else {
            if eligible {
                let c = column_capacity(ms, config, 0.95, modules);
                if c >= ms.len() as i32 || c >= min_machines.max(min_cap) {
                    return Some(format!("{r} left out, though a column holds {c} of its {} machines", ms.len()));
                }
            }
            continue;
        };
        if !eligible {
            return Some(format!("{r} kept, but its machines do not all fit a column (or are too few)"));
        }
        let held = if cap == i32::MAX { ms.len() } else { cap as usize };
        if cap != i32::MAX && (cap < min_machines.max(min_cap) || held >= ms.len()) {
            return Some(format!("{r}: cap {cap} for {} machines", ms.len()));
        }
        let k = &ms[..held];
        if column_capacity(k, config, 0.95, modules) != held as i32 {
            return Some(format!("{r}: no column holds the {held} machines its cap allows"));
        }
        // Each ingredient: at most a belt a column; the product: at most a lane a side of a column.
        for i in ms[0].demand.keys() {
            let t: f64 = k.iter().map(|m| m.demand[i]).sum();
            if t > modules as f64 * 2.0 * lane + 1e-6 {
                return Some(format!("{r}: {held} machines take {t:.2}/s of {i}, more than {modules} belt(s)"));
            }
        }
        let p: f64 = k.iter().map(|m| m.item_products().values().sum::<f64>()).sum();
        if p > modules as f64 * 2.0 * 0.98 * lane + 1e-6 {
            return Some(format!("{r}: {held} machines make {p:.2}/s, more than their product lanes take"));
        }
    }
    if let Some(r) = result.keys().find(|r| !groups.contains_key(r.as_str())) {
        return Some(format!("{r} kept, but the plan has no machine of it"));
    }
    None
}
