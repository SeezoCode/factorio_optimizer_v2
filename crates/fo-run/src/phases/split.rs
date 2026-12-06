//! The split phase (the start of Factory.kt runFactory): the plan split into blocks and floorplanned, the links between
//! them. Saved in the Kotlin resume format (split/split.json), so old runs' splits load; the plan rebalanced for the
//! split, with local sinks, robot links and sushi loops as the blocks are searched with them, as
//! split/plan_rebalanced.json.

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use anyhow::{bail, Result};
use fo_core::blocks::split::{SplitOptions, EDGE};
use fo_core::blocks::{split_json, split_plan, with_bot_links, with_local_sinks, with_sushi_loops, Split};
use fo_core::data::game_constants::game;
use fo_core::data::loader::fluid_void;
use fo_core::plan::ProductionPlan;
use fo_core::power::harness::has_overflow_valve;
use fo_core::util::fmt::fixed;
use indexmap::IndexMap;
use std::collections::HashSet;

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    let Some(cfg) = config.blocks.clone() else { bail!("the job has no blocks section") };
    let input = ctx.plan()?;
    if input.ports.iter().any(|p| p.specs.iter().any(|s| s.edge.is_none())) {
        bail!("a factory of blocks takes its inputs and outputs by edge (with from and to), not by x and y");
    }
    let tier = game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
    // Recipes kept in blocks of their own (machine columns): the templates' choice.
    let pure: IndexMap<String, i32> =
        if cfg.templates { super::templates::column_recipes(ctx, &input, &config, &cfg) } else { IndexMap::new() };
    let split = split_plan(
        &input,
        &cfg,
        &SplitOptions {
            belt_throughput: tier.throughput,
            seed: config.search.seed,
            aspect: config.box_.aspect,
            reserved: &config.reserved,
            pure: &pure,
            max_utilization: tuning.planner.max_utilization,
        },
    );
    let dir = ctx.run.dir(Phase::Split);
    std::fs::write(dir.join("split.json"), split_json(&split)?)?;
    // What the blocks are searched with: local sinks and robot links added.
    let valves = has_overflow_valve(&data);
    let targets: HashSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let with = with_local_sinks(&split, cfg.local_sinks, &targets, &|f: &str| valves && fluid_void(f).is_some());
    let with = with_sushi_loops(&with_bot_links(&with, cfg.bot_links));
    with.plan.write(&dir.join("plan_rebalanced.json"))?;
    for w in &with.warnings {
        ctx.say(&format!("WARNING: {w}"));
    }
    say_plan(&with, &with.plan, &|l| ctx.say(l));
    let p = &with.plan;
    if !p.sushi_items.is_empty() {
        let on: Vec<&str> = p.sushi.keys().map(|s| s.as_str()).collect();
        let crossing: Vec<&str> =
            p.sushi_items.iter().filter(|i| !p.sushi.contains_key(*i)).map(|s| s.as_str()).collect();
        let crossing = if crossing.is_empty() {
            String::new()
        } else {
            format!("; between blocks on belts: {}", crossing.join(", "))
        };
        let on = if on.is_empty() { "none".to_string() } else { on.join(", ") };
        ctx.say(&format!("on their block's sushi loop: {on}{crossing}"));
    }
    Ok(Outcome::done(format!(
        "{} machines in {} blocks ({}), {} links",
        with.plan.machines.len(),
        with.blocks.len(),
        with.blocks.iter().map(|b| b.len().to_string()).collect::<Vec<_>>().join(", "),
        with.links.len()
    )))
}

/// The split, its links and the preliminary floorplan, in a few lines (Factory.kt sayPlan).
pub fn say_plan(split: &Split, plan: &ProductionPlan, say: &dyn Fn(&str)) {
    let blocks: Vec<String> =
        split.blocks.iter().enumerate().map(|(b, ms)| format!("block {}: {}", b + 1, ms.len())).collect();
    let part = split.partition.as_ref().map_or_else(String::new, |p| {
        format!(
            "; {} ports between blocks and edges (greedy split: {}; {} with machine rates rebalanced), cost {} (greedy {})",
            p.ports,
            p.greedy_ports,
            split.ports,
            fixed(p.cost, 1),
            fixed(p.greedy_cost, 1)
        )
    });
    say(&format!("{} machines in {} blocks: {}{}", plan.machines.len(), split.blocks.len(), blocks.join(", "), part));
    for (b, ms) in split.blocks.iter().enumerate() {
        let bx = split.geometry.boxes[b];
        let mut counts: IndexMap<&str, usize> = IndexMap::new();
        for &m in ms {
            *counts.entry(plan.machines[m].recipe.as_str()).or_default() += 1;
        }
        let mut cs: Vec<(&str, usize)> = counts.into_iter().collect();
        // (sortedByDescending: stable, ties in first-seen order.)
        cs.sort_by_key(|c| std::cmp::Reverse(c.1));
        say(&format!(
            "  block {}: {}; planned at ({},{}) {} x {}",
            b + 1,
            cs.iter().map(|(r, n)| format!("{n}x {r}")).collect::<Vec<_>>().join(", "),
            bx.x,
            bx.y,
            bx.w,
            bx.h
        ));
    }
    let mut inner: IndexMap<(i32, i32), Vec<&fo_core::blocks::split::Link>> = IndexMap::new();
    for l in split.links.iter().filter(|l| l.inner()) {
        inner.entry((l.from, l.to)).or_default().push(l);
    }
    for ((a, b), ls) in inner {
        let mut by_item: IndexMap<&str, Vec<&fo_core::blocks::split::Link>> = IndexMap::new();
        for l in ls {
            by_item.entry(l.item.as_str()).or_default().push(l);
        }
        let parts: Vec<String> = by_item
            .iter()
            .map(|(i, l)| {
                format!("{i} {}/s ({} belt(s))", fixed(fo_core::util::ksum(l.iter().map(|x| x.rate)), 2), l.len())
            })
            .collect();
        say(&format!("  block {} -> block {}: {}", a + 1, b + 1, parts.join(", ")));
    }
    let mut hubs: IndexMap<&str, Vec<&fo_core::blocks::split::Link>> = IndexMap::new();
    for l in split.links.iter().filter(|l| l.hub()) {
        hubs.entry(l.item.as_str()).or_default().push(l);
    }
    for (item, ls) in hubs {
        let parts: Vec<String> = ls
            .iter()
            .map(|l| {
                if l.from >= 0 {
                    format!("block {} gives {}/s", l.from + 1, fixed(l.rate, 1))
                } else if l.to >= 0 {
                    format!("block {} takes {}/s", l.to + 1, fixed(l.rate, 1))
                } else if l.from == EDGE {
                    format!("edge gives {}/s", fixed(l.rate, 1))
                } else {
                    format!("edge takes {}/s", fixed(l.rate, 1))
                }
            })
            .collect();
        say(&format!("  {item} pipes: {}", parts.join(", ")));
    }
    let edge: Vec<&fo_core::blocks::split::Link> =
        split.links.iter().filter(|l| (l.from == EDGE || l.to == EDGE) && !l.hub()).collect();
    let local_items = edge.iter().filter(|l| l.local && !l.fluid).count();
    let local_fluids = edge.iter().filter(|l| l.local && l.fluid).count();
    say(&format!(
        "  {} inputs and outputs leave their block straight out of the factory, {} run through the corridors to its edge{}{}",
        edge.iter().filter(|l| !l.routed).count(),
        edge.iter().filter(|l| l.routed && !l.local).count(),
        if local_items > 0 { format!(", {local_items} small by-products end in a chest beside their block") } else { String::new() },
        if local_fluids > 0 { format!(", {local_fluids} small fluid by-products in a void beside it") } else { String::new() }
    ));
    let bots = split.links.iter().filter(|l| l.bot).count();
    if bots > 0 {
        say(&format!(
            "  {bots} small links between blocks go by logistic robots (of {} item links between blocks)",
            split.links.iter().filter(|l| l.inner() && !l.fluid).count()
        ));
    }
}
