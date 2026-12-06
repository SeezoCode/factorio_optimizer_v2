//! Port of src/main/kotlin/route/Access.kt: how inserters connect terminals to belts (access options), direct
//! insertion between machines (I5, I6), and terminal rates after direct insertion took its share.

use crate::config::RunConfiguration;
use crate::data::GameTables;
use crate::geom::{Dir, Rect, Tile};
use crate::place::Placement;
use crate::plan::{belt_drop_rate, best_inserter_rate, inserter_count, inserter_rate, ProductionPlan, Role, Terminal};
use crate::route::spoilage::spoil_prone;
use crate::util::{jmax, jmin, ksum};
use serde::Serialize;
use std::collections::HashMap;

/// How one inserter connects a terminal to a belt (or a chest, for sinks). Tiles are box coordinates. [ins_dir] is
/// the inserter's blueprint direction (its pickup side).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessOption {
    pub terminal: i32,
    pub belt_tile: Tile,
    pub ins_tile: Tile,
    pub ins_dir: Dir,
    pub long: bool,
    pub trick: &'static str,
    pub side: Dir,
}

/// A direct-insertion link: inserters in the gap between two machines (I5, or I6 with long-handed).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiLink {
    pub producer: i32,
    pub consumer: i32,
    pub item: String,
    pub flow: f64,
    pub tiles: Vec<Tile>,
    pub long: bool,
    /// Pickup side, pointing at the producer.
    pub ins_dir: Dir,
}

/// Rates and inserter counts per terminal after direct insertion took its share. [base] is the plan terminal's id
/// (its index in the plan's terminals).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectiveTerminal {
    pub base: usize,
    pub rate: f64,
    pub k: i32,
}

const LONG: &str = "long-handed-inserter";

/// Access options of a machine terminal for a placement (tricks I1, I2, I3; I7 for sinks). [free] says whether a tile
/// may hold an inserter or belt (in the box, not a machine or obstacle).
pub fn access_options(
    g: &GameTables,
    t: &Terminal,
    k: i32,
    rate: f64,
    rect: &Rect,
    config: &RunConfiguration,
    free: &dyn Fn(Tile) -> bool,
) -> Vec<AccessOption> {
    let mut out = Vec::new();
    let consumer = t.role == Role::Consumer;
    let sink = t.role == Role::Sink;
    // With belt stacking a producer drops through a stack inserter (a long-handed one would not stack).
    let long_allowed = !sink
        && config.trick("I3")
        && config.inserters.allowed.iter().any(|i| i == LONG)
        && !(config.belt_stack_size > 1 && t.role == Role::Producer)
        && inserter_rate(g, LONG, config, consumer, false) * k as f64 >= rate - 1e-9;
    let normal_allowed = config.inserters.allowed.iter().any(|i| i != LONG);
    for side in Dir::ALL {
        let d1 = rect.side_tiles(side, 1);
        let d2 = rect.side_tiles(side, 2);
        let d3 = rect.side_tiles(side, 3);
        // A consumer's inserter picks from the belt (outward); a producer's or sink's picks from the machine.
        let ins_dir = if consumer { side } else { side.opposite() };
        for i in 0..d1.len() {
            if !free(d1[i]) {
                continue;
            }
            if normal_allowed && free(d2[i]) {
                let trick = if sink {
                    "I7"
                } else if consumer {
                    "I1"
                } else {
                    "I2"
                };
                out.push(AccessOption {
                    terminal: t.id,
                    belt_tile: d2[i],
                    ins_tile: d1[i],
                    ins_dir,
                    long: false,
                    trick,
                    side,
                });
            }
            if long_allowed && free(d3[i]) {
                out.push(AccessOption {
                    terminal: t.id,
                    belt_tile: d3[i],
                    ins_tile: d1[i],
                    ins_dir,
                    long: true,
                    trick: "I3",
                    side,
                });
            }
        }
    }
    out
}

/// The fastest allowed inserter but the long-handed one, machine to machine (0 without one).
fn normal_di_rate(g: &GameTables, config: &RunConfiguration) -> f64 {
    config
        .inserters
        .allowed
        .iter()
        .filter(|i| *i != LONG)
        .map(|i| inserter_rate(g, i, config, false, false))
        .reduce(jmax)
        .unwrap_or(0.0)
}

fn long_di_rate(g: &GameTables, config: &RunConfiguration) -> f64 {
    if config.inserters.allowed.iter().any(|i| i == LONG) {
        inserter_rate(g, LONG, config, false, false)
    } else {
        0.0
    }
}

/// Direct insertion (I5, I6), decided per placement: for each producer-consumer pair of the same item whose footprints
/// leave a 1-tile gap (or a 3-tile gap for a long-handed) with at least one tile of overlap, assign flow greedily,
/// largest first, up to the consumer's demand and the producer's spare output.
pub fn assign_direct_insertion(
    g: &GameTables,
    plan: &ProductionPlan,
    placement: &Placement,
    config: &RunConfiguration,
    free: &dyn Fn(Tile) -> bool,
) -> Vec<DiLink> {
    if !config.trick("I5") && !config.trick("I6") {
        return vec![];
    }
    let rect_of: HashMap<i32, Rect> = placement.machines.iter().map(|m| (m.id, placement.rect(plan, m))).collect();
    let mut producer_rate: HashMap<i32, f64> = HashMap::new(); // terminal id -> spare
    let mut consumer_need: HashMap<i32, f64> = HashMap::new();
    let spoil_drain = config.spoilage.mode == "drain";
    for t in &plan.terminals {
        // (A sushi belt's terminals name the belt, not an item: what one machine puts on it another may not take.)
        if t.fluid || plan.sushi.values().any(|s| *s == t.item) {
            continue;
        }
        // A machine holding something that spoils hands its spoilage out with its products: not into another machine.
        if spoil_drain && t.machine.is_some_and(|m| spoil_prone(&plan.machines[m as usize])) {
            continue;
        }
        match t.role {
            Role::Producer => {
                producer_rate.insert(t.id, t.rate);
            }
            Role::Consumer => {
                consumer_need.insert(t.id, t.rate);
            }
            _ => {}
        }
    }
    let normal_rate = normal_di_rate(g, config);
    let long_rate = long_di_rate(g, config);

    struct Cand<'p> {
        p: &'p Terminal,
        c: &'p Terminal,
        tiles: Vec<Tile>,
        long: bool,
        dir: Dir,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let producers: Vec<&Terminal> = plan
        .terminals
        .iter()
        .filter(|t| t.role == Role::Producer && !t.fluid && producer_rate.contains_key(&t.id))
        .collect();
    let consumers: Vec<&Terminal> = plan
        .terminals
        .iter()
        .filter(|t| t.role == Role::Consumer && t.machine.is_some() && !t.fluid && consumer_need.contains_key(&t.id))
        .collect();
    for p in &producers {
        for c in &consumers {
            if p.item != c.item || p.machine == c.machine {
                continue;
            }
            let a = &rect_of[&p.machine.unwrap()];
            let b = &rect_of[&c.machine.unwrap()];
            for (gap, long) in [(1, false), (3, true)] {
                if long && (!config.trick("I6") || long_rate == 0.0) {
                    continue;
                }
                if !long && (!config.trick("I5") || normal_rate == 0.0) {
                    continue;
                }
                if let Some((tiles, dir)) = gap_tiles(a, b, gap) {
                    let usable: Vec<Tile> = tiles.into_iter().filter(|t| free(*t)).collect();
                    if !usable.is_empty() {
                        cands.push(Cand { p, c, tiles: usable, long, dir });
                    }
                }
            }
        }
    }
    let mut used: std::collections::HashSet<Tile> = std::collections::HashSet::new();
    let mut links = Vec::new();
    loop {
        // The first of the largest (Kotlin's maxByOrNull).
        let mut best: Option<(usize, f64)> = None;
        for (i, cd) in cands.iter().enumerate() {
            let rate = if cd.long { long_rate } else { normal_rate };
            let v = jmin(
                jmin(producer_rate[&cd.p.id], consumer_need[&cd.c.id]),
                cd.tiles.iter().filter(|t| !used.contains(t)).count() as f64 * rate,
            );
            if best.is_none_or(|(_, b)| b < v) {
                best = Some((i, v));
            }
        }
        let Some((bi, _)) = best else { break };
        let cd = cands.remove(bi);
        let tiles: Vec<Tile> = cd.tiles.iter().copied().filter(|t| !used.contains(t)).collect();
        let rate = if cd.long { long_rate } else { normal_rate };
        let f = jmin(jmin(producer_rate[&cd.p.id], consumer_need[&cd.c.id]), tiles.len() as f64 * rate);
        if f < 1e-9 {
            continue;
        }
        let k = inserter_count(f, rate) as usize;
        // Prefer tiles near the middle of the overlap.
        let mid = ksum(tiles.iter().map(|t| (t.x + t.y) as f64)) / tiles.len() as f64;
        let mut sorted = tiles.clone();
        sorted.sort_by(|a, b| ((a.x + a.y) as f64 - mid).abs().total_cmp(&((b.x + b.y) as f64 - mid).abs()));
        let chosen: Vec<Tile> = sorted.into_iter().take(k).collect();
        used.extend(chosen.iter().copied());
        *producer_rate.get_mut(&cd.p.id).unwrap() -= f;
        *consumer_need.get_mut(&cd.c.id).unwrap() -= f;
        links.push(DiLink {
            producer: cd.p.machine.unwrap(),
            consumer: cd.c.machine.unwrap(),
            item: cd.p.item.clone(),
            flow: f,
            tiles: chosen,
            long: cd.long,
            ins_dir: cd.dir,
        });
    }
    settle_di_flows(g, plan, links, config)
}

/// What each link really delivers in game, as the validator models it: a consumer draws an item evenly through all
/// its direct-insertion inserters (each capped by its rate), and a producer that cannot keep up is scaled down to its
/// spare output. The greedy choice above only decides where inserters go.
pub fn settle_di_flows(
    g: &GameTables,
    plan: &ProductionPlan,
    links: Vec<DiLink>,
    config: &RunConfiguration,
) -> Vec<DiLink> {
    let normal_rate = normal_di_rate(g, config);
    let long_rate = long_di_rate(g, config);
    let mut n_in: HashMap<(i32, &str), usize> = HashMap::new();
    for l in &links {
        *n_in.entry((l.consumer, l.item.as_str())).or_insert(0) += l.tiles.len();
    }
    let want: Vec<f64> = links
        .iter()
        .map(|l| {
            let need = plan.machines[l.consumer as usize].demand.get(&l.item).copied().unwrap_or(0.0);
            let per =
                jmin(if l.long { long_rate } else { normal_rate }, need / n_in[&(l.consumer, l.item.as_str())] as f64);
            per * l.tiles.len() as f64
        })
        .collect();
    // Per machine and item: a machine with several products has a spare output of each.
    let mut spare: HashMap<(i32, &str), f64> = HashMap::new();
    for t in &plan.terminals {
        if t.role == Role::Producer && !t.fluid {
            *spare.entry((t.machine.unwrap(), t.item.as_str())).or_insert(0.0) += t.rate;
        }
    }
    let mut total: HashMap<(i32, &str), f64> = HashMap::new();
    for (i, l) in links.iter().enumerate() {
        *total.entry((l.producer, l.item.as_str())).or_insert(0.0) += want[i];
    }
    let scaled: Vec<f64> = links
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let s = spare.get(&(l.producer, l.item.as_str())).copied().unwrap_or(0.0);
            let tot = total[&(l.producer, l.item.as_str())];
            let scale = if tot > s && tot > 0.0 { s / tot } else { 1.0 };
            want[i] * scale
        })
        .collect();
    links.into_iter().zip(scaled).map(|(l, f)| DiLink { flow: f, ..l }).collect()
}

/// Gap tiles where an inserter reaches from [a] into [b] across [gap] free tiles, with the pickup direction.
fn gap_tiles(a: &Rect, b: &Rect, gap: i32) -> Option<(Vec<Tile>, Dir)> {
    let mid = gap / 2 + 1; // tile index into the gap holding the inserter (1 for gap 1, 2 for gap 3)
    let (y_lo, y_hi) = (a.y.max(b.y), a.y2().min(b.y2()));
    let (x_lo, x_hi) = (a.x.max(b.x), a.x2().min(b.x2()));
    if y_lo <= y_hi && b.x - a.x2() - 1 == gap {
        Some(((y_lo..=y_hi).map(|y| Tile::new(a.x2() + mid, y)).collect(), Dir::W))
    } else if y_lo <= y_hi && a.x - b.x2() - 1 == gap {
        Some(((y_lo..=y_hi).map(|y| Tile::new(a.x - mid, y)).collect(), Dir::E))
    } else if x_lo <= x_hi && b.y - a.y2() - 1 == gap {
        Some(((x_lo..=x_hi).map(|x| Tile::new(x, a.y2() + mid)).collect(), Dir::N))
    } else if x_lo <= x_hi && a.y - b.y2() - 1 == gap {
        Some(((x_lo..=x_hi).map(|x| Tile::new(x, a.y - mid)).collect(), Dir::S))
    } else {
        None
    }
}

/// Terminal rates after direct insertion; terminals fully served by it are dropped.
pub fn effective_terminals(
    g: &GameTables,
    plan: &ProductionPlan,
    links: &[DiLink],
    config: &RunConfiguration,
) -> HashMap<i32, EffectiveTerminal> {
    let drop = belt_drop_rate(g, config);
    let pick = best_inserter_rate(g, config, true, false);
    let mut out = HashMap::new();
    for t in &plan.terminals {
        if t.fluid {
            continue;
        }
        let di = match t.role {
            Role::Producer => {
                ksum(links.iter().filter(|l| Some(l.producer) == t.machine && l.item == t.item).map(|l| l.flow))
            }
            Role::Consumer => {
                ksum(links.iter().filter(|l| Some(l.consumer) == t.machine && l.item == t.item).map(|l| l.flow))
            }
            _ => 0.0,
        };
        let rate = t.rate - di;
        // An overflow (a 0/s output, plan.overflowItems) stays: it takes what the consumers leave. So does a link's 0/s
        // input port (a block's overflow coming into the corridors): without it the router built no belt from it,
        // another net's belt ran over its first tile, and the block's port belt fed that one.
        let keep_idle = t.port.is_some_and(|p| {
            t.role == Role::Output
                || (t.role == Role::Source && plan.ports.get(p as usize).is_some_and(|port| port.single))
        });
        if rate < 1e-6 && !keep_idle {
            continue;
        }
        let k = match t.role {
            Role::Consumer => inserter_count(rate, pick),
            Role::Producer | Role::Sink => inserter_count(rate, drop),
            Role::Source | Role::Output => 1,
        };
        out.insert(t.id, EffectiveTerminal { base: t.id as usize, rate, k });
    }
    out
}
