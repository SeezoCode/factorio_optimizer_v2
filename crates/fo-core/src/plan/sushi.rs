//! The sushi loop (config SushiConfig) folded into a plan. The planner picks the items ([ProductionPlan::sushi_items])
//! and plans them like any item, a net each; [pack_sushi] then puts on one loop those a box (or a block of a factory)
//! makes and uses all of: their terminals become one maker terminal and one user terminal per machine on the loop's
//! net ("sushi-1"). A factory of blocks folds each block's own after the split ([with_block_loops], then
//! split::block_plan), so the split sees every item's flow between blocks.

use crate::config::RunConfiguration;
use crate::plan::model::{Net, ProductionPlan, Role, Terminal, SUSHI_BELT};
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeMap, HashMap};

/// [plan] with [items] on the sushi loop, those of them that only machines make and use here (no port, sink or
/// source of theirs). The plan's [ProductionPlan::sushi] becomes exactly those; terminals and nets are numbered
/// afresh, the loop's net last. A machine's terminal on the loop moves what its terminals of those items did, with
/// as many inserters as the largest of them (one: what goes on a loop is made slowly).
pub fn pack_sushi(plan: &ProductionPlan, items: &[String]) -> ProductionPlan {
    let mut out = plan.clone();
    out.sushi = IndexMap::new();
    let of = |i: &'_ str| plan.terminals.iter().filter(move |t| t.item == i).collect::<Vec<&Terminal>>();
    let packable: IndexSet<&str> = items
        .iter()
        .map(|s| s.as_str())
        .filter(|&i| {
            !plan.ports.iter().any(|p| p.item == i)
                && of(i).iter().all(|t| t.machine.is_some() && matches!(t.role, Role::Producer | Role::Consumer))
                && of(i).iter().any(|t| t.role == Role::Producer)
                && of(i).iter().any(|t| t.role == Role::Consumer)
                && !plan.nets.iter().any(|n| n.item == i && n.lane_pair.is_some())
        })
        .collect();
    if packable.is_empty() {
        return out;
    }
    // Per machine (by id), what it puts on and takes off: rate and inserters.
    let mut puts: BTreeMap<i32, (f64, i32)> = BTreeMap::new();
    let mut takes: BTreeMap<i32, (f64, i32)> = BTreeMap::new();
    let mut terminals: Vec<Terminal> = Vec::new();
    let mut renumber: HashMap<i32, i32> = HashMap::new();
    for t in &plan.terminals {
        if packable.contains(t.item.as_str()) {
            let m = t.machine.expect("a machine's terminal");
            let e = if t.role == Role::Producer { puts.entry(m) } else { takes.entry(m) }.or_insert((0.0, 0));
            e.0 += t.rate;
            e.1 = e.1.max(t.k);
            continue;
        }
        renumber.insert(t.id, terminals.len() as i32);
        terminals.push(Terminal { id: terminals.len() as i32, ..t.clone() });
    }
    let mut nets = Vec::new();
    for n in plan.nets.iter().filter(|n| !packable.contains(n.item.as_str()) && n.item != SUSHI_BELT) {
        let mut c = n.clone();
        c.id = nets.len() as i32;
        c.terminals = n.terminals.iter().filter_map(|t| renumber.get(t).copied()).collect();
        nets.push(c);
    }
    let mut on_loop = Vec::new();
    let mut flow = 0.0;
    for (role, by) in [(Role::Producer, &puts), (Role::Consumer, &takes)] {
        for (&m, &(rate, k)) in by {
            if role == Role::Consumer {
                flow += rate;
            }
            on_loop.push(terminals.len() as i32);
            terminals.push(Terminal {
                id: terminals.len() as i32,
                role,
                item: SUSHI_BELT.to_string(),
                rate,
                k: k.max(1),
                machine: Some(m),
                port: None,
                fluid: false,
            });
        }
    }
    nets.push(Net {
        id: nets.len() as i32,
        item: SUSHI_BELT.to_string(),
        flow,
        terminals: on_loop,
        belt_count: 1,
        lane_pair: None,
        fluid: false,
    });
    out.terminals = terminals;
    out.nets = nets;
    out.sushi = packable.iter().map(|i| (i.to_string(), SUSHI_BELT.to_string())).collect();
    out
}

/// The plan of one box ([pack_sushi] of all its sushi items).
pub fn one_box(plan: ProductionPlan) -> ProductionPlan {
    if plan.sushi_items.is_empty() {
        return plan;
    }
    let items = plan.sushi_items.clone();
    pack_sushi(&plan, &items)
}

/// [plan] as the job builds it: one box folds its sushi items into the loop ([one_box]); a factory of blocks
/// (config.blocks, more machines than a block takes) does so block by block after the split ([with_block_loops]).
pub fn for_job(plan: ProductionPlan, config: &RunConfiguration) -> ProductionPlan {
    if config.blocks.as_ref().is_some_and(|b| plan.machines.len() > b.max_machines as usize) {
        plan
    } else {
        one_box(plan)
    }
}

/// The sushi items a factory of blocks puts on loops: those only machines of one block make and use ([blocks]: each
/// block's machine ids). What crosses blocks keeps its belts.
pub fn sushi_split_items(plan: &ProductionPlan, blocks: &[Vec<usize>]) -> Vec<String> {
    let block_of: HashMap<usize, usize> =
        blocks.iter().enumerate().flat_map(|(b, ms)| ms.iter().map(move |&m| (m, b))).collect();
    plan.sushi_items
        .iter()
        .filter(|i| {
            let ts: Vec<&Terminal> = plan.terminals.iter().filter(|t| &t.item == *i).collect();
            let bs: IndexSet<Option<usize>> =
                ts.iter().map(|t| t.machine.and_then(|m| block_of.get(&(m as usize)).copied())).collect();
            ts.iter().all(|t| matches!(t.role, Role::Producer | Role::Consumer))
                && !plan.ports.iter().any(|p| &p.item == *i)
                && bs.len() == 1
                && bs[0].is_some()
        })
        .cloned()
        .collect()
}

/// A factory's plan with its blocks' sushi loops ([sushi_split_items]): listed in [ProductionPlan::sushi], and the
/// loop's net (no terminals: each block plan folds its own, split::block_plan) so the stitch numbers loop belts by it
/// and the finish gates them (route::sushi_gates).
pub fn with_block_loops(plan: &ProductionPlan, blocks: &[Vec<usize>]) -> ProductionPlan {
    let mut out = plan.clone();
    out.sushi = sushi_split_items(plan, blocks).into_iter().map(|i| (i, SUSHI_BELT.to_string())).collect();
    out.nets.retain(|n| n.item != SUSHI_BELT);
    if !out.sushi.is_empty() {
        out.nets.push(Net {
            id: out.nets.len() as i32,
            item: SUSHI_BELT.to_string(),
            flow: 0.0,
            terminals: vec![],
            belt_count: 1,
            lane_pair: None,
            fluid: false,
        });
    }
    out
}
