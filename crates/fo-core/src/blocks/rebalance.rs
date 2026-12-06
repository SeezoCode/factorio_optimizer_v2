//! The plan with each machine's crafting rate chosen so blocks trade as little as possible (port of Rebalance.kt).
//!
//! The planner gives every machine of a recipe the same share, but machine counts are rounded up, so most machines
//! have room to spare: a block with two of nine cable assemblers can make exactly the cable it uses instead of a
//! sliver more, which would otherwise cost a belt and two ports for 0.06 cable/s. A linear program keeps each
//! recipe's total, keeps every machine between a quarter of its planned rate and what its crafting speed and planned
//! inserters allow ([crate::plan::MachineInstance::max_crafts], times the recipe's utilization), and minimises the sum
//! over blocks and items of |made - used| (each item relative to its total flow). Solutions of such programs sit on
//! vertices, so most balances come out exactly zero.
//!
//! The Kotlin version solved with GLOP, this one with HiGHS. Where several splits of the rates are optimal the two
//! may pick different ones: compared by objective, not machine by machine (docs/RUST_PORT.md).

use crate::plan::solver::{Options, Program, Status};
use crate::plan::{ProductionPlan, Role};
use indexmap::IndexMap;
use std::collections::BTreeMap;

/// [rebalance_with] without bounds; [plan] itself (cloned) when there is one block or nothing changes.
pub fn rebalance(plan: &ProductionPlan, blocks: &[Vec<usize>], max_utilization: f64) -> ProductionPlan {
    if blocks.len() < 2 {
        return plan.clone();
    }
    rebalance_with(plan, blocks, max_utilization, &[]).unwrap_or_else(|| plan.clone())
}

/// What one block makes of one net (made minus used, items/s) must be at least [min] and at most [max].
#[derive(Clone, Debug, PartialEq)]
pub struct BalanceBound {
    pub net: usize,
    pub block: usize,
    pub min: f64,
    pub max: f64,
}

impl BalanceBound {
    pub fn at_least(net: usize, block: usize, min: f64) -> Self {
        BalanceBound { net, block, min, max: f64::INFINITY }
    }
    pub fn at_most(net: usize, block: usize, max: f64) -> Self {
        BalanceBound { net, block, min: f64::NEG_INFINITY, max }
    }
}

/// The objective of the rebalancing program at [plan]'s rates: the sum over nets and blocks of each block's
/// |made - used| over the net's flow. For comparing two solutions of one program.
pub fn imbalance(plan: &ProductionPlan, blocks: &[Vec<usize>]) -> f64 {
    let mut block_of = vec![0usize; plan.machines.len()];
    for (b, ms) in blocks.iter().enumerate() {
        for &m in ms {
            block_of[m] = b;
        }
    }
    let mut total = 0.0;
    for net in &plan.nets {
        let mut per_block: IndexMap<usize, f64> = IndexMap::new();
        for t in plan.net_terminals(net) {
            let Some(m) = t.machine else { continue };
            let sign = match t.role {
                Role::Producer => 1.0,
                Role::Consumer => -1.0,
                _ => continue,
            };
            *per_block.entry(block_of[m as usize]).or_insert(0.0) += sign * t.rate;
        }
        for v in per_block.values() {
            total += v.abs() / net.flow.max(1e-6);
        }
    }
    total
}

/// [rebalance] with [bounds] on some blocks' balances (a sliver link handed to another supplier: that block makes
/// that much more, the first supplier that much less). Every machine's rate, and with it what it takes in, follows.
/// None if the bounds cannot be met (or the solver fails).
pub fn rebalance_with(
    plan: &ProductionPlan,
    blocks: &[Vec<usize>],
    max_utilization: f64,
    bounds: &[BalanceBound],
) -> Option<ProductionPlan> {
    let ms = &plan.machines;
    let mut p = Program::new();
    let c: Vec<usize> = ms
        .iter()
        .map(|m| {
            let u = plan.utilization.get(&m.recipe).copied().unwrap_or(max_utilization);
            p.add_col(0.25 * m.crafts, m.crafts.max(u * m.max_crafts), 0.0)
        })
        .collect();
    let mut by_recipe: IndexMap<&str, Vec<usize>> = IndexMap::new();
    for (i, m) in ms.iter().enumerate() {
        by_recipe.entry(m.recipe.as_str()).or_default().push(i);
    }
    for group in by_recipe.values() {
        let total = group.iter().fold(0.0, |a, &i| a + ms[i].crafts);
        p.add_row(total, total, group.iter().map(|&i| (c[i], 1.0)).collect());
    }
    let mut block_of = vec![0usize; ms.len()];
    for (b, ids) in blocks.iter().enumerate() {
        for &m in ids {
            block_of[m] = b;
        }
    }
    for net in &plan.nets {
        // Net rate per craft of each machine on this item, by machine (the order of the program's columns).
        let mut per_craft: BTreeMap<i32, f64> = BTreeMap::new();
        for t in plan.net_terminals(net) {
            let Some(m) = t.machine else { continue };
            let sign = match t.role {
                Role::Producer => 1.0,
                Role::Consumer => -1.0,
                _ => continue,
            };
            let v = sign * t.rate / ms[m as usize].crafts;
            match per_craft.get_mut(&m) {
                Some(x) => *x += v,
                None => {
                    per_craft.insert(m, v);
                }
            }
        }
        let mut in_block: IndexMap<usize, Vec<i32>> = IndexMap::new();
        for &m in per_craft.keys() {
            in_block.entry(block_of[m as usize]).or_default().push(m);
        }
        for ids in in_block.values() {
            let t = p.add_col(0.0, f64::INFINITY, 1.0 / net.flow.max(1e-6));
            let mut up = vec![(t, 1.0)];
            let mut down = vec![(t, 1.0)];
            for m in ids {
                let r = per_craft.get(m).copied().unwrap_or(0.0);
                up.push((c[*m as usize], -r));
                down.push((c[*m as usize], r));
            }
            p.add_row(0.0, f64::INFINITY, up);
            p.add_row(0.0, f64::INFINITY, down);
        }
    }
    for bd in bounds {
        let net = &plan.nets[bd.net];
        let mut coef: IndexMap<usize, f64> = IndexMap::new();
        for t in plan.net_terminals(net) {
            let Some(m) = t.machine else { continue };
            let m = m as usize;
            if block_of[m] != bd.block {
                continue;
            }
            let sign = match t.role {
                Role::Producer => 1.0,
                Role::Consumer => -1.0,
                _ => continue,
            };
            *coef.entry(c[m]).or_insert(0.0) += sign * t.rate / ms[m].crafts;
        }
        p.add_row(bd.min, bd.max, coef.into_iter().collect());
    }
    let sol = p.solve(&Options::default());
    if sol.status != Status::Optimal {
        return None;
    }
    let factor: Vec<f64> = (0..ms.len()).map(|i| sol.value(c[i]) / ms[i].crafts).collect();
    if factor.iter().all(|f| (f - 1.0).abs() < 1e-9) {
        return Some(plan.clone());
    }
    let scale = |r: &crate::plan::Rates, f: f64| r.iter().map(|(k, v)| (k.clone(), v * f)).collect();
    let machines = ms
        .iter()
        .map(|m| {
            let f = factor[m.id as usize];
            let mut n = m.clone();
            n.output_rate = m.output_rate * f;
            n.demand = scale(&m.demand, f);
            n.products = scale(&m.products, f);
            n.fluid_demand = scale(&m.fluid_demand, f);
            n.crafts = m.crafts * f;
            n
        })
        .collect();
    // Inserter counts stay: every machine runs at most at what its planned inserters move.
    let terminals: Vec<_> = plan
        .terminals
        .iter()
        .map(|t| {
            let mut t = t.clone();
            if let Some(m) = t.machine {
                t.rate *= factor[m as usize];
            }
            t
        })
        .collect();
    let nets = plan
        .nets
        .iter()
        .map(|n| {
            let mut n = n.clone();
            n.flow = n
                .terminals
                .iter()
                .map(|&t| &terminals[t as usize])
                .filter(|t| matches!(t.role, Role::Consumer | Role::Output))
                .fold(0.0, |a, t| a + t.rate);
            n
        })
        .collect();
    let mut out = plan.clone();
    out.machines = machines;
    out.terminals = terminals;
    out.nets = nets;
    Some(out)
}

/// Each machine's block, from the blocks' machine lists.
pub fn block_of(machines: usize, blocks: &[Vec<usize>]) -> Vec<usize> {
    let mut a = vec![0usize; machines];
    for (b, ms) in blocks.iter().enumerate() {
        for &m in ms {
            a[m] = b;
        }
    }
    a
}
