//! The plan split into blocks and the links between them (port of Split.kt): the partition ([partition_plan]), its
//! rates rebalanced ([rebalance]), a preliminary floorplan, the links on it ([links_for]), machines added where a
//! block's belts out cannot be fed ([whole_machines]), and each block as a plan of its own ([block_plan]).
//!
//! A set of factory edges is tried in the order the edges were added; the first that fits is taken.

use super::floorplan::{soft_shapes, DirSet, FpBlock, FpNet, FpParams, FpShape, FpState, Floorplanner};
use super::partition::{partition_plan, Partition, PartitionModel};
use super::rebalance::{block_of, rebalance, rebalance_with, BalanceBound};
use crate::config::{BlocksConfig, ConfigSource, ReservedArea, Tuning, RESERVED_CORNERS};
use crate::data::game;
use crate::geom::{Dir, Rect};
use crate::plan::{pack_sushi, with_block_loops, MachineInstance, Net, Port, ProductionPlan, Role, Terminal};
use crate::util::fmt::fixed;
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Link end that is the factory's outer edge (raw inputs, products).
pub const EDGE: i32 = -1;
/// Link end that is a fluid's pipe tree through the corridors, which joins every block trading that fluid.
pub const HUB: i32 = -2;

/// [rate] of [item] going from block [from] to block [to] ([EDGE]: the factory's edge, [HUB]: the fluid's pipe tree
/// between blocks). [routed]: an edge link that runs through the corridors to the factory's edge instead of leaving
/// its block straight out of the factory. [from_side], [to_side]: the side of each block its port is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub id: usize,
    pub item: String,
    pub rate: f64,
    pub from: i32,
    pub to: i32,
    pub fluid: bool,
    pub routed: bool,
    pub from_side: Option<Dir>,
    pub to_side: Option<Dir>,
    /// The link sharing this one's belt, one item per lane.
    pub pair: Option<usize>,
    /// An output that ends in a chest just outside its block's port (blocks.local_sinks), not at the factory's edge.
    pub local: bool,
    /// A small item between two blocks that logistic robots carry (blocks.bot_links): chests at both ports, no belt.
    pub bot: bool,
}

impl Link {
    pub fn new(item: &str, rate: f64, from: i32, to: i32, fluid: bool) -> Link {
        Link {
            id: 0,
            item: item.to_string(),
            rate,
            from,
            to,
            fluid,
            routed: false,
            from_side: None,
            to_side: None,
            pair: None,
            local: false,
            bot: false,
        }
    }
    fn routed(mut self) -> Link {
        self.routed = true;
        self
    }
    fn from_side(mut self, d: Dir) -> Link {
        self.from_side = Some(d);
        self
    }
    fn to_side(mut self, d: Dir) -> Link {
        self.to_side = Some(d);
        self
    }
    /// Between two blocks: one belt, routed through the corridors.
    pub fn inner(&self) -> bool {
        self.from >= 0 && self.to >= 0
    }
    /// Part of a fluid's pipe tree between blocks.
    pub fn hub(&self) -> bool {
        self.from == HUB || self.to == HUB
    }
    /// One belt (or pipe) through the corridors; the other links leave their block straight out of the factory.
    pub fn through_corridor(&self) -> bool {
        self.inner() || self.routed || self.hub()
    }
    pub fn side(&self, b: i32) -> Option<Dir> {
        if self.from == b {
            self.from_side
        } else if self.to == b {
            self.to_side
        } else {
            None
        }
    }
}

/// Where blocks are (or are planned to be) in a [w] x [h] factory, which factory edges each touches, and the
/// floorplan's sequence pair if it came from one (the final floorplan starts from it).
#[derive(Clone, Debug, PartialEq)]
pub struct BlockGeometry {
    pub boxes: Vec<Rect>,
    pub w: i32,
    pub h: i32,
    pub touches: Vec<DirSet>,
    pub state: Option<FpState>,
}

/// The plan split into blocks (machine ids of the full plan, upstream first) and the links between them, with the
/// preliminary floorplan the links' sides were chosen on ([geometry]: each block's planned box, whose aspect it is
/// searched at). [plan] is the full plan with machine rates rebalanced for this split (see [rebalance]); [ports]
/// counts the (block, item) pairs that trade after that.
#[derive(Clone, Debug)]
pub struct Split {
    pub blocks: Vec<Vec<usize>>,
    pub links: Vec<Link>,
    pub warnings: Vec<String>,
    pub geometry: BlockGeometry,
    pub plan: ProductionPlan,
    pub partition: Option<Partition>,
    pub ports: usize,
}

impl Split {
    /// The factory edges each block must stay on (its ports that leave the factory straight out).
    pub fn touch(&self) -> Vec<DirSet> {
        touch_of(self.blocks.len(), &self.links)
    }
}

fn touch_of(blocks: usize, links: &[Link]) -> Vec<DirSet> {
    (0..blocks as i32)
        .map(|b| {
            links
                .iter()
                .filter(|l| !l.through_corridor() && (l.from == b || l.to == b))
                .filter_map(|l| l.side(b))
                .collect()
        })
        .collect()
}

/// Estimated box area of a block of these machines (blocks get sparser as they grow).
pub fn estimated_area(plan: &ProductionPlan, ms: &[usize]) -> f64 {
    let area: i32 = ms.iter().map(|&m| plan.machines[m].w * plan.machines[m].h).sum();
    area as f64 * (2.5 + ms.len() as f64 / 20.0).min(7.0)
}

/// Production depth of each machine: the longest chain from raw inputs to it (capped for loops).
pub fn machine_depth(plan: &ProductionPlan) -> Vec<f64> {
    let mut depth = vec![0.0; plan.machines.len()];
    for _ in 0..40 {
        let mut item_depth: HashMap<&str, f64> = HashMap::new();
        for m in &plan.machines {
            for p in m.products.keys() {
                let d = depth[m.id as usize];
                item_depth.entry(p.as_str()).and_modify(|x: &mut f64| *x = x.max(d)).or_insert(d);
            }
        }
        for m in &plan.machines {
            let deepest = m
                .demand
                .keys()
                .chain(m.fluid_demand.keys())
                .map(|i| item_depth.get(i.as_str()).copied().unwrap_or(0.0))
                .fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
            depth[m.id as usize] = 1.0 + deepest.unwrap_or(0.0).min(60.0);
        }
    }
    depth
}

fn push_dir(v: &mut Vec<Dir>, d: Dir) {
    if !v.contains(&d) {
        v.push(d);
    }
}

/// The factory edges an input ([output] false) or output of [item] may use, and those a block can use directly, each
/// in the order the port's specs name them.
fn edges_of(plan: &ProductionPlan, item: &str, output: bool) -> (Vec<Dir>, Vec<Dir>) {
    let Some(p) = plan.ports.iter().find(|p| p.item == item && p.output == output) else {
        return (vec![], vec![]);
    };
    let (mut all, mut direct) = (Vec::new(), Vec::new());
    for s in &p.specs {
        let Some(e) = s.edge.as_deref() else { continue };
        let ds: Vec<Dir> = if e == "any" { Dir::ALL.to_vec() } else { vec![Dir::from_name(e)] };
        for &d in &ds {
            push_dir(&mut all, d);
        }
        if e == "any" || (s.from.is_none() && s.to.is_none()) {
            for &d in &ds {
                push_dir(&mut direct, d);
            }
        }
    }
    (all, direct)
}

/// Distance from [b] to factory edge [d] of a [w] x [h] factory.
fn edge_distance(b: &Rect, d: Dir, w: i32, h: i32) -> i32 {
    match d {
        Dir::N => b.y,
        Dir::S => h - 1 - b.y2(),
        Dir::W => b.x,
        Dir::E => w - 1 - b.x2(),
    }
}

/// Sides of [a] in order of preference for a port towards [b]: the axis they are further apart on first.
fn sides_toward(a: &Rect, b: &Rect) -> Vec<Dir> {
    let dx = (b.x as f64 + b.w as f64 / 2.0) - (a.x as f64 + a.w as f64 / 2.0);
    let dy = (b.y as f64 + b.h as f64 / 2.0) - (a.y as f64 + a.h as f64 / 2.0);
    let sx = dx.abs() - (a.w + b.w) as f64 / 2.0;
    let sy = dy.abs() - (a.h + b.h) as f64 / 2.0;
    let hx = if dx >= 0.0 { Dir::E } else { Dir::W };
    let hy = if dy >= 0.0 { Dir::S } else { Dir::N };
    if sx >= sy {
        vec![hx, hy, hy.opposite(), hx.opposite()]
    } else {
        vec![hy, hx, hx.opposite(), hy.opposite()]
    }
}

fn centre_distance(a: &Rect, b: &Rect) -> f64 {
    ((a.x as f64 + a.w as f64 / 2.0) - (b.x as f64 + b.w as f64 / 2.0)).abs()
        + ((a.y as f64 + a.h as f64 / 2.0) - (b.y as f64 + b.h as f64 / 2.0)).abs()
}

/// The first of [xs] with the least [f].
fn min_by<T: Copy>(xs: impl IntoIterator<Item = T>, f: impl Fn(T) -> f64) -> Option<T> {
    let mut best: Option<(T, f64)> = None;
    for x in xs {
        let v = f(x);
        if best.is_none_or(|(_, b)| v < b) {
            best = Some((x, v));
        }
    }
    best.map(|(x, _)| x)
}

/// What [split_plan] needs besides the plan and the blocks settings.
pub struct SplitOptions<'a> {
    pub belt_throughput: f64,
    pub seed: i64,
    /// The factory's aspect the floorplan aims at.
    pub aspect: f64,
    pub reserved: &'a [ReservedArea],
    /// Recipes kept in blocks of their own (machine columns, see the templates), each with the most machines per block.
    pub pure: &'a IndexMap<String, i32>,
    /// How far rebalancing may push a machine toward full speed (planner.max_utilization).
    pub max_utilization: f64,
}

/// Splits [input] into blocks (see [partition_plan]), orders them upstream first, plans where they go (see
/// [Floorplanner]; shapes estimated from machine area) and derives the links between them on that floorplan (see
/// [links_for]).
pub fn split_plan(input: &ProductionPlan, cfg: &BlocksConfig, o: &SplitOptions) -> Split {
    let mut warnings: Vec<String> = Vec::new();
    let part = partition_plan(input, cfg, o.belt_throughput, o.seed, o.pure);
    // Each candidate split with its machine rates rebalanced (see [rebalance]); the cheapest after that wins.
    let depth = machine_depth(input);
    let mut distinct: Vec<&Vec<Vec<usize>>> = Vec::new();
    for c in &part.candidates {
        if !distinct.contains(&c) {
            distinct.push(c);
        }
    }
    struct Candidate {
        blocks: Vec<Vec<usize>>,
        block_of: Vec<usize>,
        plan: ProductionPlan,
        ports: usize,
        cost: f64,
    }
    let mut chosen: Option<Candidate> = None;
    for c in distinct {
        let mut bl: Vec<Vec<usize>> = c
            .iter()
            .map(|ms| {
                let mut v = ms.clone();
                v.sort_unstable();
                v
            })
            .collect();
        let avg = |ms: &Vec<usize>| ms.iter().fold(0.0, |a, &m| a + depth[m]) / ms.len() as f64;
        bl.sort_by(|a, b| avg(a).total_cmp(&avg(b)));
        let bo = block_of(input.machines.len(), &bl);
        let p = rebalance(input, &bl, o.max_utilization);
        let model = PartitionModel::new(&p, cfg, o.belt_throughput, o.pure);
        let (ports, cost) = (model.ports(&bo, bl.len()), model.cost(&bo, bl.len()));
        if chosen.as_ref().is_none_or(|ch| cost < ch.cost) {
            chosen = Some(Candidate { blocks: bl, block_of: bo, plan: p, ports, cost });
        }
    }
    let chosen = chosen.expect("a candidate split");
    let blocks = chosen.blocks;
    let k = blocks.len();
    let block_of = chosen.block_of;
    let plan = chosen.plan;
    let trade_ports = chosen.ports;

    // Preliminary floorplan: soft shapes of the estimated area; one net per item between the blocks trading it,
    // and one per block and raw input or product towards the edges it may use.
    let bal = balances(&plan, &blocks, &block_of);
    let mut fp_nets: Vec<FpNet> = Vec::new();
    for net in &plan.nets {
        let inner: Vec<usize> = (0..k).filter(|&b| bal[net.id as usize][b].abs() > PartitionModel::EPS).collect();
        let w = if net.fluid { 2.0 } else { 1.0 };
        let (in_edges, _) = edges_of(&plan, &net.item, false);
        let (out_edges, _) = edges_of(&plan, &net.item, true);
        let external = plan.net_terminals(net).any(|t| matches!(t.role, Role::Source | Role::Output));
        if inner.len() >= 2 {
            fp_nets.push(FpNet { pins: inner.iter().map(|&b| (b, -1)).collect(), edges: DirSet::new(), weight: w });
        }
        if external {
            let edges: DirSet = in_edges.iter().chain(&out_edges).copied().collect();
            for &b in &inner {
                fp_nets.push(FpNet { pins: vec![(b, -1)], edges, weight: w });
            }
        }
    }
    let ports: Vec<i32> = (0..k)
        .map(|b| plan.nets.iter().filter(|n| bal[n.id as usize][b].abs() > PartitionModel::EPS).count() as i32)
        .collect();
    let mut fp_blocks: Vec<FpBlock> = Vec::new();
    for (b, ms) in blocks.iter().enumerate() {
        let p = (cfg.corridor + 1) / 2 + ports[b] / 8;
        fp_blocks.push(FpBlock::new(soft_shapes(estimated_area(&plan, ms)), [p; 4], DirSet::new()));
    }
    for (i, r) in o.reserved.iter().enumerate() {
        fp_blocks.push(reserved_block(r, i, cfg.corridor));
    }
    let params = FpParams {
        aspect: o.aspect,
        aspect_weight: cfg.aspect_weight,
        wire_weight: cfg.wire_weight,
        seed: o.seed,
        ..FpParams::default()
    };
    let fp = Floorplanner::new(fp_blocks, fp_nets, params).optimise(None);
    let geometry = BlockGeometry {
        boxes: fp.boxes[..k].to_vec(),
        w: fp.w,
        h: fp.h,
        touches: fp.touches[..k].to_vec(),
        state: Some(fp.state.clone()),
    };
    let mut proposed: Vec<SliverMove> = Vec::new();
    let mut links = links_for(&plan, cfg, o.belt_throughput, &blocks, &geometry, &mut warnings, None, Some(&mut proposed));
    let mut link_plan = plan.clone();
    if !proposed.is_empty() {
        if let Some((moved, kept)) = sliver_plan(input, &plan, &blocks, &block_of, &proposed, o.max_utilization) {
            link_plan = moved;
            links = links_for(&link_plan, cfg, o.belt_throughput, &blocks, &geometry, &mut warnings, Some(&kept), None);
            warnings.push(format!("{} of {} sliver links handed to the consumer's main supplier", kept.len(), proposed.len()));
        }
    }
    let (plan2, blocks2) = whole_machines(&link_plan, &blocks, &links, &mut warnings, cfg.bot_links);
    for m in link_mismatches(&plan2, &blocks2, &links) {
        warnings.push(format!("SPLIT MISMATCH {}", m));
    }
    Split { blocks: blocks2, links, warnings, geometry, plan: plan2, partition: Some(part), ports: trade_ports }
}

/// Where a block's links disagree with what its machines make: per block and item, what leaves on links minus what
/// arrives must equal what the block's machines make minus what they use. Empty when the split is consistent (a block
/// that must send more than it makes can never get a valid layout).
pub fn link_mismatches(plan: &ProductionPlan, blocks: &[Vec<usize>], links: &[Link]) -> Vec<String> {
    let bo = block_of(plan.machines.len(), blocks);
    let bal = balances(plan, blocks, &bo);
    let mut out = Vec::new();
    for net in plan.nets.iter().filter(|n| !n.fluid) {
        for b in 0..blocks.len() {
            let mine = |l: &&Link| l.item == net.item && !l.fluid;
            let sent = links.iter().filter(mine).filter(|l| l.from == b as i32).fold(0.0, |a, l| a + l.rate)
                - links.iter().filter(mine).filter(|l| l.to == b as i32).fold(0.0, |a, l| a + l.rate);
            let made = bal[net.id as usize][b];
            if (sent - made).abs() > 1e-6 + 1e-6 * made.abs() {
                out.push(format!(
                    "block {} {}: links send {}/s, machines make {}/s",
                    b + 1,
                    net.item,
                    fixed(sent, 4),
                    fixed(made, 4)
                ));
            }
        }
    }
    out
}

/// The plan rebalanced so that [proposed] sliver moves hold (each move's supplier makes its rate more, the first
/// supplier that much less), with the moves that could be kept: all if the rebalancing can meet them together, else
/// those it can meet one at a time (largest first, a bounded number of tries). None if none can.
fn sliver_plan(
    input: &ProductionPlan,
    plan: &ProductionPlan,
    blocks: &[Vec<usize>],
    block_of: &[usize],
    proposed: &[SliverMove],
    max_utilization: f64,
) -> Option<(ProductionPlan, Vec<SliverMove>)> {
    let bal = balances(plan, blocks, block_of);
    let bounds = |ms: &[SliverMove]| -> Vec<BalanceBound> {
        // Per (net, block): the rate it moves. The program's rows go in that key order.
        let mut shift: BTreeMap<(i32, i32), f64> = BTreeMap::new();
        let mut add = |k: (i32, i32), v: f64| match shift.get_mut(&k) {
            Some(x) => *x += v,
            None => {
                shift.insert(k, v);
            }
        };
        for m in ms {
            add((m.net as i32, m.via as i32), m.rate);
            add((m.net as i32, m.from as i32), -m.rate);
        }
        shift
            .iter()
            .map(|(&(n, b), &d)| {
                let (n, b) = (n as usize, b as usize);
                if d > 0.0 {
                    BalanceBound::at_least(n, b, bal[n][b] + d - 1e-9)
                } else {
                    BalanceBound::at_most(n, b, bal[n][b] + d + 1e-9)
                }
            })
            .collect()
    };
    if let Some(p) = rebalance_with(input, blocks, max_utilization, &bounds(proposed)) {
        return Some((p, proposed.to_vec()));
    }
    let mut kept: Vec<SliverMove> = Vec::new();
    let mut best: Option<ProductionPlan> = None;
    let mut order: Vec<&SliverMove> = proposed.iter().collect();
    order.sort_by(|a, b| b.rate.total_cmp(&a.rate));
    for m in order.into_iter().take(40) {
        let mut tried = kept.clone();
        tried.push(m.clone());
        let Some(p) = rebalance_with(input, blocks, max_utilization, &bounds(&tried)) else { continue };
        kept = tried;
        best = Some(p);
    }
    best.map(|p| (p, kept))
}

/// Machines enough to feed each belt an item leaves a block on. A machine putting its output on two belts divides it
/// by inserter speed (see the validator's split producers), about half each, so a belt gets whole or half machines:
/// 5 circuit assemblers of 8.82/s at most cannot fill belts of 19.36, 19.93 and 3.51/s (5 + 5 + 1 halves, 6 machines).
/// Where a block's machines of an item fall short of that (per belt: its rate over half a machine's most, rounded up;
/// plus what the block itself uses, where the belts' spare cannot cover it), copies of its producer join the block
/// and the block's machines of that recipe share its work equally: the block makes the same, each machine a little
/// slower. Items made by more than one recipe in a block are left as they are. [bot_below]: blocks.bot_links (an
/// item's links below this leave a block through one provider chest, so count as one belt).
pub fn whole_machines(
    plan: &ProductionPlan,
    blocks: &[Vec<usize>],
    links: &[Link],
    warnings: &mut Vec<String>,
    bot_below: Option<f64>,
) -> (ProductionPlan, Vec<Vec<usize>>) {
    let mut machines = plan.machines.clone();
    let mut terminals = plan.terminals.clone();
    let mut net_terms: Vec<Vec<i32>> = plan.nets.iter().map(|n| n.terminals.clone()).collect();
    let mut net_of: HashMap<i32, usize> = HashMap::new();
    for n in &plan.nets {
        for &t in &n.terminals {
            net_of.insert(t, n.id as usize);
        }
    }
    let mut new_blocks: Vec<Vec<usize>> = blocks.to_vec();
    let mut changed = false;
    // A recipe with several products (Py's sodium hydroxide gives limestone too) is sized once per block: sized again
    // for its next product, the copies already added were missed and the block made half again what its links take.
    let mut sized: HashSet<(usize, String)> = HashSet::new();
    let mixed: Vec<&String> = plan.mixed.values().collect();
    for (b, ms) in blocks.iter().enumerate() {
        let mut items: Vec<String> = Vec::new();
        for &m in ms {
            for p in plan.machines[m].item_products().keys() {
                if !items.contains(p) {
                    items.push(p.clone());
                }
            }
        }
        for item in &items {
            let leaving: Vec<&Link> =
                links.iter().filter(|l| l.from == b as i32 && &l.item == item && !l.fluid).collect();
            let by_bot: Vec<&Link> = match bot_below {
                Some(below) if !mixed.contains(&item) => leaving
                    .iter()
                    .copied()
                    .filter(|l| l.inner() && !l.local && l.pair.is_none() && l.rate < below)
                    .collect(),
                _ => vec![],
            };
            let mut out: Vec<Link> = leaving.iter().filter(|l| !by_bot.contains(l)).map(|&l| l.clone()).collect();
            if let Some(first) = by_bot.first() {
                let mut l = (*first).clone();
                l.rate = by_bot.iter().fold(0.0, |a, l| a + l.rate);
                out.push(l);
            }
            if out.len() < 2 {
                continue;
            }
            let made = |m: usize| plan.machines[m].item_products().get(item).copied().unwrap_or(0.0);
            let producers: Vec<usize> = ms.iter().copied().filter(|&m| made(m) > 1e-12).collect();
            let mut recipes: Vec<&str> = producers.iter().map(|&m| plan.machines[m].recipe.as_str()).collect();
            recipes.sort_unstable();
            recipes.dedup();
            if recipes.len() != 1 {
                continue;
            }
            let m0 = &plan.machines[producers[0]];
            if sized.contains(&(b, m0.recipe.clone())) {
                continue;
            }
            // One machine's most of the item: at full speed (as the validator allows), or held to the plan's headroom.
            let per = m0.item_products()[item.as_str()] / m0.crafts;
            let top = m0.crafts.max(plan.headroom * m0.max_crafts) * per;
            if top <= 1e-12 {
                continue;
            }
            let inside = plan
                .terminals
                .iter()
                .filter(|t| {
                    t.role == Role::Consumer && &t.item == item && t.machine.is_some_and(|m| ms.contains(&(m as usize)))
                })
                .fold(0.0, |a, t| a + t.rate);
            // In halves: a machine whose inserters drop on two belts gives each about half (equal inserters).
            let half = top / 2.0;
            let per_belt: Vec<i32> = out.iter().map(|l| (l.rate / half - 1e-6).ceil() as i32).collect();
            let spare = (0..out.len()).fold(0.0, |a, i| a + (per_belt[i] as f64 * half - out[i].rate));
            let halves = per_belt.iter().sum::<i32>() + ((inside - spare).max(0.0) / half - 1e-6).ceil() as i32;
            let need = (halves + 1) / 2;
            let extra = need - producers.len() as i32;
            if extra <= 0 {
                continue;
            }
            // The block's machines of the recipe (and the copies) share its crafts equally.
            let all: Vec<usize> = ms.iter().copied().filter(|&m| plan.machines[m].recipe == m0.recipe).collect();
            let total = all.iter().fold(0.0, |a, &m| a + plan.machines[m].crafts);
            let share = total / (all.len() as i32 + extra) as f64;
            let scaled = |m: &MachineInstance, id: i32| -> MachineInstance {
                let f = share / m.crafts;
                let scale = |r: &crate::plan::Rates| r.iter().map(|(k, v)| (k.clone(), v * f)).collect();
                let mut n = m.clone();
                n.id = id;
                n.output_rate = m.output_rate * f;
                n.demand = scale(&m.demand);
                n.products = scale(&m.products);
                n.fluid_demand = scale(&m.fluid_demand);
                n.crafts = share;
                n.max_crafts = m.max_crafts.max(share);
                n
            };
            for &id in &all {
                let f = share / machines[id].crafts;
                machines[id] = scaled(&machines[id], id as i32);
                for t in terminals.iter_mut().filter(|t| t.machine == Some(id as i32)) {
                    t.rate *= f;
                }
            }
            let first = &plan.machines[all[0]];
            for _ in 0..extra {
                let id = machines.len();
                machines.push(scaled(first, id as i32));
                for t in plan.terminals.iter().filter(|t| t.machine == Some(all[0] as i32)) {
                    let nt = terminals.len() as i32;
                    let mut c = t.clone();
                    c.id = nt;
                    c.machine = Some(id as i32);
                    c.rate = t.rate * share / first.crafts;
                    terminals.push(c);
                    if let Some(&n) = net_of.get(&t.id) {
                        net_terms[n].push(nt);
                    }
                }
                new_blocks[b].push(id);
            }
            changed = true;
            sized.insert((b, m0.recipe.clone()));
            warnings.push(format!(
                "block {}: {} more {} ({}) so that its {} belts of {} can be fed",
                b + 1,
                extra,
                m0.machine,
                m0.recipe,
                out.len(),
                item
            ));
        }
    }
    if !changed {
        return (plan.clone(), blocks.to_vec());
    }
    let mut p = plan.clone();
    p.machines = machines;
    p.terminals = terminals;
    for (n, ts) in p.nets.iter_mut().zip(net_terms) {
        n.terminals = ts;
    }
    (p, new_blocks)
}

/// A reserved area as a floorplan block: fixed size, on its corner (by default the corners in turn).
pub fn reserved_block(r: &ReservedArea, i: usize, corridor: i32) -> FpBlock {
    let corner = r.corner.as_deref().unwrap_or(RESERVED_CORNERS[i % 4]);
    let touch = DirSet::of(&[
        if corner.starts_with("north") { Dir::N } else { Dir::S },
        if corner.ends_with("west") { Dir::W } else { Dir::E },
    ]);
    let pad = Dir::ALL.map(|d| if touch.contains(d) { 0 } else { (corridor + 1) / 2 });
    FpBlock::new(vec![FpShape::new(r.w, r.h)], pad, touch)
}

/// Per net (by id) and block: what the block's machines make of it minus what they use.
pub fn balances(plan: &ProductionPlan, blocks: &[Vec<usize>], block_of: &[usize]) -> Vec<Vec<f64>> {
    let mut bal = vec![vec![0.0; blocks.len()]; plan.nets.len()];
    for net in &plan.nets {
        for t in plan.net_terminals(net) {
            let Some(m) = t.machine else { continue };
            let b = block_of[m as usize];
            match t.role {
                Role::Producer => bal[net.id as usize][b] += t.rate,
                Role::Consumer => bal[net.id as usize][b] -= t.rate,
                _ => {}
            }
        }
    }
    bal
}

/// A sliver link ([rate] of net [net] from block [from] to block [to]) handed to [via], the consumer's main supplier:
/// [via] makes that much more and [from] that much less. Only applied to a plan rebalanced with that move built in
/// ([rebalance_with]), so every block's machines make what its links say.
#[derive(Clone, Debug, PartialEq)]
pub struct SliverMove {
    pub net: usize,
    pub from: usize,
    pub to: usize,
    pub via: usize,
    pub rate: f64,
}

/// The links of a split on a floorplan. Per item, the blocks with a surplus (and the edge for raw inputs) supply the
/// blocks with a deficit (and the edge for products), nearest first; links between blocks are cut into belts of at
/// most [BlocksConfig::link_belt_share] of a belt. A raw input or product goes straight out of a block that touches an
/// edge the job allows for it, else through the corridors. Every fluid traded between blocks gets one pipe tree
/// through the corridors that joins one port on each block trading it (and the factory edge, if it enters or leaves
/// there), so any number of blocks can make and use the same fluid. Each port faces what it connects to.
///
/// [moves]: the sliver moves the plan was rebalanced for (see [SliverMove]); none: none applied. [proposed]
/// collects the sliver moves worth rebalancing for (when [moves] is none).
#[allow(clippy::too_many_arguments)]
pub fn links_for(
    plan: &ProductionPlan,
    cfg: &BlocksConfig,
    belt_throughput: f64,
    blocks: &[Vec<usize>],
    g: &BlockGeometry,
    warnings: &mut Vec<String>,
    moves: Option<&[SliverMove]>,
    mut proposed: Option<&mut Vec<SliverMove>>,
) -> Vec<Link> {
    let k = blocks.len();
    let bo = block_of(plan.machines.len(), blocks);
    let bal = balances(plan, blocks, &bo);
    // Per net and block: how much more of it the block's producers could make at full speed (for slivers, below).
    let spare: Vec<HashMap<usize, f64>> = plan
        .nets
        .iter()
        .map(|net| {
            let mut m: HashMap<usize, f64> = HashMap::new();
            for t in plan.net_terminals(net).filter(|t| t.role == Role::Producer && t.machine.is_some()) {
                let mi = &plan.machines[t.machine.unwrap() as usize];
                *m.entry(bo[t.machine.unwrap() as usize]).or_insert(0.0) +=
                    t.rate * (mi.crafts.max(plan.headroom * mi.max_crafts) / mi.crafts - 1.0);
            }
            m
        })
        .collect();
    let mut raw: Vec<Link> = Vec::new();
    let pieces = |r: f64| ((r / (cfg.link_belt_share * belt_throughput) - 1e-9).ceil() as i32).max(1);
    let boxes = &g.boxes;

    for net in &plan.nets {
        let ts: Vec<&Terminal> = plan.net_terminals(net).collect();
        let source = ts.iter().filter(|t| t.role == Role::Source).fold(0.0, |a, t| a + t.rate);
        let output = ts.iter().filter(|t| t.role == Role::Output).fold(0.0, |a, t| a + t.rate);
        let (in_all, in_direct) = edges_of(plan, &net.item, false);
        let (out_all, out_direct) = edges_of(plan, &net.item, true);
        let edge_dist = |b: usize, edges: &[Dir]| {
            edges.iter().map(|&d| edge_distance(&boxes[b], d, g.w, g.h)).min().map_or(1e6, |d| d as f64)
        };
        let direct_side = |b: usize, direct: &[Dir]| direct.iter().copied().find(|&d| g.touches[b].contains(d));
        // An overflow (a 0/s output, see plan.overflow_items): what its users leave goes out of the factory.
        let overflow = ts.iter().any(|t| t.role == Role::Output && t.rate <= 1e-12);
        let mut makers: Vec<usize> = Vec::new();
        for t in ts.iter().filter(|t| t.role == Role::Producer && t.machine.is_some()) {
            let b = bo[t.machine.unwrap() as usize];
            if !makers.contains(&b) {
                makers.push(b);
            }
        }
        let item = net.item.as_str();
        let nid = net.id as usize;

        if net.fluid {
            let members: Vec<usize> = (0..k).filter(|&b| bal[nid][b].abs() > PartitionModel::EPS).collect();
            if members.is_empty() {
                // Made and used inside one block: its overflow leaves that block for the edge.
                if overflow {
                    for &b in &makers {
                        raw.push(match direct_side(b, &out_direct) {
                            Some(ds) => Link::new(item, 0.0, b as i32, EDGE, true).from_side(ds),
                            None => Link::new(item, 0.0, b as i32, EDGE, true).routed(),
                        });
                    }
                }
                continue;
            }
            let b0 = members[0];
            // One block and the edge, and the block touches it: straight out, as for a single block.
            if members.len() == 1 && (source > 1e-9) != (output > 1e-9) {
                if let Some(ds) = direct_side(b0, if source > 1e-9 { &in_direct } else { &out_direct }) {
                    raw.push(if source > 1e-9 {
                        Link::new(item, source, EDGE, b0 as i32, true).to_side(ds)
                    } else {
                        Link::new(item, output, b0 as i32, EDGE, true).from_side(ds)
                    });
                    continue;
                }
            }
            for &b in &members {
                let r = bal[nid][b];
                raw.push(if r > 0.0 {
                    Link::new(item, r, b as i32, HUB, true)
                } else {
                    Link::new(item, -r, HUB, b as i32, true)
                });
            }
            if source > 1e-9 {
                raw.push(Link::new(item, source, EDGE, HUB, true).routed());
            }
            if output > 1e-9 || overflow {
                raw.push(Link::new(item, output, HUB, EDGE, true).routed());
            }
            continue;
        }

        let dist = |a: i32, b: i32| -> f64 {
            if a == EDGE && b == EDGE {
                1e9
            } else if a == EDGE {
                edge_dist(b as usize, &in_all) - if direct_side(b as usize, &in_direct).is_some() { 0.5 } else { 0.0 }
            } else if b == EDGE {
                edge_dist(a as usize, &out_all) - if direct_side(a as usize, &out_direct).is_some() { 0.5 } else { 0.0 }
            } else {
                centre_distance(&boxes[a as usize], &boxes[b as usize])
            }
        };
        // Suppliers and takers paired nearest first, from each block's balance of the item.
        let pair_up = |row: &[f64]| -> IndexMap<(i32, i32), f64> {
            let mut give: Vec<(i32, f64)> = Vec::new();
            let mut take: Vec<(i32, f64)> = Vec::new();
            for (b, &r) in row.iter().enumerate() {
                if r > PartitionModel::EPS {
                    give.push((b as i32, r));
                } else if r < -PartitionModel::EPS {
                    take.push((b as i32, -r));
                }
            }
            if source > 1e-9 {
                give.push((EDGE, source));
            }
            if output > 1e-9 {
                take.push((EDGE, output));
            }
            let mut give_left: HashMap<i32, f64> = give.iter().copied().collect();
            let mut take_left: HashMap<i32, f64> = take.iter().copied().collect();
            let mut pairs: Vec<(i32, i32)> = Vec::new();
            for gv in &give {
                for t in &take {
                    if gv.0 != t.0 {
                        pairs.push((gv.0, t.0));
                    }
                }
            }
            pairs.sort_by(|x, y| dist(x.0, x.1).total_cmp(&dist(y.0, y.1)));
            let mut flows: IndexMap<(i32, i32), f64> = IndexMap::new();
            for (a, b) in pairs {
                let r = give_left[&a].min(take_left[&b]);
                if r < 1e-9 {
                    continue;
                }
                *give_left.get_mut(&a).unwrap() -= r;
                *take_left.get_mut(&b).unwrap() -= r;
                *flows.entry((a, b)).or_insert(0.0) += r;
            }
            flows
        };
        // Slivers: a flow of a few hundredths of a belt from a supplier whose output goes mostly elsewhere goes instead
        // with the consumer's largest other supplier, if that one can make it. A sliver link gets a belt of its own,
        // and in game a hungry consumer takes from it whatever the machines feeding that belt make (block 19's 0.15/s
        // link to block 29 took half a furnace column, and the block it was planned for starved). Moving a link
        // changes what both suppliers make, so a move is only proposed here; the plan is rebalanced with it built in
        // ([rebalance_with]) and the links made again with [moves]. Pairing the moved plan's balances with each move
        // undone gives the same flows, and the move then hands the sliver over.
        let net_moves: Vec<&SliverMove> = moves.unwrap_or(&[]).iter().filter(|m| m.net == nid).collect();
        let mut flows = pair_up(&bal[nid]);
        if !net_moves.is_empty() {
            let mut undone = bal[nid].clone();
            for m in &net_moves {
                undone[m.via] -= m.rate;
                undone[m.from] += m.rate;
            }
            let mut f = pair_up(&undone);
            let mut by_pair: IndexMap<(i32, i32), f64> = IndexMap::new();
            for m in &net_moves {
                *by_pair.entry((m.from as i32, m.to as i32)).or_insert(0.0) += m.rate;
            }
            let fits = by_pair.iter().all(|(ab, r)| f.get(ab).copied().unwrap_or(0.0) >= r - 1e-9);
            if fits {
                for m in &net_moves {
                    let key = (m.from as i32, m.to as i32);
                    let left = f[&key] - m.rate;
                    if left > 1e-9 {
                        f.insert(key, left);
                    } else {
                        f.shift_remove(&key);
                    }
                    *f.entry((m.via as i32, m.to as i32)).or_insert(0.0) += m.rate;
                }
                flows = f;
            } else {
                warnings.push(format!("{}: sliver links kept (the rebalanced plan pairs its blocks differently)", item));
            }
        } else if let Some(proposed) = proposed.as_deref_mut() {
            let sliver = (0.03 * belt_throughput).min(1.0);
            let mut spare_left = spare[nid].clone();
            let mut small: Vec<((i32, i32), f64)> =
                flows.iter().filter(|(ab, &r)| r < sliver && ab.0 >= 0 && ab.1 >= 0).map(|(&ab, &r)| (ab, r)).collect();
            small.sort_by(|x, y| x.1.total_cmp(&y.1));
            for ((a, b), r) in small {
                // a's main output is this one
                let elsewhere = flows.iter().filter(|(ab, _)| ab.0 == a && ab.1 != b).fold(0.0, |s, (_, v)| s + v);
                if elsewhere < r {
                    continue;
                }
                let mut s: Option<(i32, f64)> = None;
                for (ab, &v) in flows.iter().filter(|(ab, _)| ab.1 == b && ab.0 != a && ab.0 >= 0) {
                    if spare_left.get(&(ab.0 as usize)).copied().unwrap_or(0.0) < r {
                        continue;
                    }
                    if s.is_none_or(|(_, best)| v > best) {
                        s = Some((ab.0, v));
                    }
                }
                let Some((s, _)) = s else { continue };
                proposed.push(SliverMove { net: nid, from: a as usize, to: b as usize, via: s as usize, rate: r });
                *spare_left.get_mut(&(s as usize)).unwrap() -= r;
            }
        }
        let emit = |raw: &mut Vec<Link>, a: i32, b: i32, r: f64| {
            if a == EDGE {
                match direct_side(b as usize, &in_direct) {
                    Some(ds) => raw.push(Link::new(item, r, EDGE, b, false).to_side(ds)),
                    None => {
                        let n = pieces(r);
                        for _ in 0..n {
                            raw.push(Link::new(item, r / n as f64, EDGE, b, false).routed());
                        }
                    }
                }
            } else if b == EDGE {
                match direct_side(a as usize, &out_direct) {
                    Some(ds) => raw.push(Link::new(item, r, a, EDGE, false).from_side(ds)),
                    None => {
                        let n = pieces(r);
                        for _ in 0..n {
                            raw.push(Link::new(item, r / n as f64, a, EDGE, false).routed());
                        }
                    }
                }
            } else {
                let n = pieces(r);
                for _ in 0..n {
                    raw.push(Link::new(item, r / n as f64, a, b, false));
                }
            }
        };
        // Pass-through chains: what one supplier sends to several blocks goes to the nearest, which keeps its share and
        // passes the rest on to the next block, and so on, as long as the chain fits one belt and each next block is
        // nearer the chain's end than the supplier. Hand-built factories run a bus through their blocks the same way.
        let cap = cfg.link_belt_share * belt_throughput;
        let mut by_src: IndexMap<i32, Vec<(i32, f64)>> = IndexMap::new();
        for (&(a, b), &r) in &flows {
            by_src.entry(a).or_default().push((b, r));
        }
        for (&src, es) in &by_src {
            let mut left: Vec<(i32, f64)> =
                es.iter().copied().filter(|&(b, r)| cfg.pass_through && b >= 0 && r <= cap).collect();
            for &(b, r) in es {
                if !left.contains(&(b, r)) {
                    emit(&mut raw, src, b, r);
                }
            }
            while !left.is_empty() {
                let first = min_by(0..left.len(), |i| dist(src, left[i].0)).unwrap();
                let first = left.remove(first);
                let mut chain = vec![first];
                let mut total = first.1;
                loop {
                    let end = chain.last().unwrap().0 as usize;
                    let fits: Vec<usize> = (0..left.len())
                        .filter(|&i| {
                            total + left[i].1 <= cap
                                && centre_distance(&boxes[end], &boxes[left[i].0 as usize]) < dist(src, left[i].0)
                        })
                        .collect();
                    let Some(next) = min_by(fits, |i| centre_distance(&boxes[end], &boxes[left[i].0 as usize])) else {
                        break;
                    };
                    let next = left.remove(next);
                    chain.push(next);
                    total += next.1;
                }
                let (mut from, mut rest) = (src, total);
                for (b, r) in chain {
                    emit(&mut raw, from, b, rest);
                    rest -= r;
                    from = b;
                }
            }
        }
        // Overflow: from each block making it whose users are all inside it (a second output beside a link to another
        // block would take half of what goes there). Not into a block that also receives it: there the overflow would
        // drain the supply.
        if overflow {
            for &b in &makers {
                let b = b as i32;
                if flows.keys().all(|ab| ab.0 != b && ab.1 != b) && raw.iter().all(|l| l.item != item || (l.from != b && l.to != b)) {
                    emit(&mut raw, b, EDGE, 0.0);
                }
            }
        }
        // And from each block that receives it, after its own users (Py's logistic science: ash went from three blocks to
        // one whose users stood still; with no way out, the burners' ash boxes filled and they stopped. 57 of its 222
        // overflows had no way out of the factory). Also when the block makes some itself: gravel came from three blocks'
        // crushers into one that makes gravel too, its one user stood, and the crushers stopped with it.
        // One for each link coming in: each link is a belt of its own, and the router ends each at one overflow (gravel
        // came into one block on three links, and the two without an overflow backed up into block 1's crushers).
        if overflow {
            let mut receivers: Vec<i32> = Vec::new();
            for ab in flows.keys() {
                if ab.1 >= 0 && !receivers.contains(&ab.1) {
                    receivers.push(ab.1);
                }
            }
            for b in receivers {
                if raw.iter().all(|l| l.item != item || l.from != b) {
                    let n = raw.iter().filter(|l| l.item == item && l.to == b).count().max(1);
                    for _ in 0..n {
                        emit(&mut raw, b, EDGE, 0.0);
                    }
                }
            }
        }
    }

    // Sides: a port faces what it connects to; sides whose ports leave the factory straight out take nothing else.
    let mut direct_sides: Vec<DirSet> = vec![DirSet::new(); k];
    for l in raw.iter().filter(|l| !l.through_corridor()) {
        if l.from >= 0 {
            direct_sides[l.from as usize].insert(l.from_side.expect("a direct link's side"));
        }
        if l.to >= 0 {
            direct_sides[l.to as usize].insert(l.to_side.expect("a direct link's side"));
        }
    }
    // When every side toward the other end leaves the factory straight out (a corner block of Py science 2 sent pitch
    // to its pipe tree from its top side, flush with the factory's edge, where the corridor would start outside),
    // any side that does not.
    let pick = |b: usize, prefs: &[Dir]| -> Dir {
        prefs
            .iter()
            .copied()
            .find(|&d| !direct_sides[b].contains(d))
            .or_else(|| prefs.iter().chain(Dir::ALL.iter()).copied().find(|&d| !direct_sides[b].contains(d)))
            .unwrap_or(prefs[0])
    };
    let toward_edges = |b: usize, edges: &[Dir]| -> Vec<Dir> {
        let es: Vec<Dir> = if edges.is_empty() { Dir::ALL.to_vec() } else { edges.to_vec() };
        let mut ds = Dir::ALL.to_vec();
        ds.sort_by_key(|&d| {
            let e = edge_distance(&boxes[b], d, g.w, g.h);
            if es.contains(&d) {
                e
            } else {
                1_000_000 + e
            }
        });
        ds
    };
    let mut hub_members: IndexMap<&str, Vec<&Link>> = IndexMap::new();
    for l in raw.iter().filter(|l| l.hub()) {
        hub_members.entry(l.item.as_str()).or_default().push(l);
    }
    let side_for = |l: &Link, b: i32, other: i32| -> Dir {
        if let Some(s) = l.side(b) {
            return s;
        }
        let bu = b as usize;
        if other >= 0 {
            pick(bu, &sides_toward(&boxes[bu], &boxes[other as usize]))
        } else if other == EDGE {
            let edges = if l.from == b { edges_of(plan, &l.item, true).0 } else { edges_of(plan, &l.item, false).0 };
            pick(bu, &toward_edges(bu, &edges))
        } else {
            // The fluid's tree: towards the nearest other block in it, or the edge if that is nearer.
            let members = &hub_members[l.item.as_str()];
            let mut others: Vec<i32> = Vec::new();
            for m in members {
                for e in [m.from, m.to] {
                    if e >= 0 && e != b && !others.contains(&e) {
                        others.push(e);
                    }
                }
            }
            let mut edges: Vec<Dir> = Vec::new();
            for e in members.iter().filter(|m| m.from == EDGE || m.to == EDGE) {
                for d in edges_of(plan, &l.item, e.to == EDGE).0 {
                    push_dir(&mut edges, d);
                }
            }
            let nearest = min_by(others.iter().copied(), |o| centre_distance(&boxes[bu], &boxes[o as usize]));
            let edge_d = edges.iter().map(|&d| edge_distance(&boxes[bu], d, g.w, g.h)).min().map(|d| d as f64);
            match nearest {
                Some(nb) if edge_d.is_none_or(|e| centre_distance(&boxes[bu], &boxes[nb as usize]) / 2.0 <= e) => {
                    pick(bu, &sides_toward(&boxes[bu], &boxes[nb as usize]))
                }
                _ => pick(bu, &toward_edges(bu, &edges)),
            }
        }
    };
    let out: Vec<Link> = raw
        .iter()
        .enumerate()
        .map(|(id, l)| {
            let mut c = l.clone();
            c.id = id;
            c.from_side = if l.from >= 0 { Some(side_for(l, l.from, l.to)) } else { None };
            c.to_side = if l.to >= 0 { Some(side_for(l, l.to, l.from)) } else { None };
            c
        })
        .collect();
    // A corridor link on a side that leaves the factory straight out: that side is flush with the factory's edge, and
    // the corridor would start outside it.
    for l in out.iter().filter(|l| l.through_corridor()) {
        for (b, sd) in [(l.from, l.from_side), (l.to, l.to_side)] {
            if let (true, Some(sd)) = (b >= 0, sd) {
                if direct_sides[b as usize].contains(sd) {
                    warnings.push(format!(
                        "{}: block {}'s corridor port is on its side {}, which also leaves the factory straight out",
                        l.item,
                        b + 1,
                        sd
                    ));
                }
            }
        }
    }
    if cfg.lane_pairs {
        pair_lanes(out, cfg.link_belt_share * belt_throughput / 2.0)
    } else {
        out
    }
}

/// Pairs of links between the same two blocks whose items each fit a lane ([lane_cap]) share one belt, one item per
/// lane: the consuming block takes both on one input belt, and next to the supplying block the two items' belts
/// side-load onto it from either side. Only items the consumer takes from this one link and does not pass on.
fn pair_lanes(links: Vec<Link>, lane_cap: f64) -> Vec<Link> {
    let single = |l: &Link| {
        links.iter().filter(|o| o.to == l.to && o.item == l.item).count() == 1
            && links.iter().all(|o| o.from != l.to || o.item != l.item)
    };
    let mut pairs: HashMap<usize, usize> = HashMap::new();
    let mut groups: IndexMap<(i32, i32), Vec<&Link>> = IndexMap::new();
    for l in links.iter().filter(|l| l.inner() && !l.fluid && l.rate <= lane_cap && single(l)) {
        groups.entry((l.from, l.to)).or_default().push(l);
    }
    for group in groups.values() {
        let mut g = group.clone();
        g.sort_by(|a, b| a.rate.total_cmp(&b.rate));
        for c in g.chunks(2).filter(|c| c.len() == 2) {
            pairs.insert(c[0].id, c[1].id);
            pairs.insert(c[1].id, c[0].id);
        }
    }
    links
        .iter()
        .map(|l| match pairs.get(&l.id) {
            None => l.clone(),
            Some(&p) => {
                // Both arrive on one port: the side of the lower id.
                let first = l.id.min(p);
                let mut c = l.clone();
                c.pair = Some(p);
                c.to_side = links[first].to_side;
                c
            }
        })
        .collect()
}

/// One block as a plan of its own: local machine ids, a port per link, and which link each port serves.
#[derive(Clone, Debug)]
pub struct BlockPlan {
    pub index: usize,
    pub plan: ProductionPlan,
    pub global_ids: Vec<usize>,
    /// The link of each port (of a shared output port, its first link).
    pub link_of_port: IndexMap<usize, usize>,
    /// Every link of each port: more than one where links share an output port ([block_plan]'s shared).
    pub links_of_port: IndexMap<usize, Vec<usize>>,
}

/// [split] with the output links of small by-products local ([BlocksConfig::local_sinks]): items, not targets, that the
/// whole factory makes less than [below] of per second (a mixed belt counts what all of its items make). They keep
/// their block port, need no factory edge, and run through no corridor: the stitch ends each in a chest. A fluid does
/// too where [voids] has a building that destroys it (Py's sinkhole and exhaust pipe), which the stitch puts there.
pub fn with_local_sinks(split: &Split, below: Option<f64>, targets: &HashSet<String>, voids: &dyn Fn(&str) -> bool) -> Split {
    let Some(below) = below else { return split.clone() };
    let plan = &split.plan;
    let mut mixed_rate: IndexMap<&str, f64> = IndexMap::new();
    for (item, belt) in &plan.mixed {
        *mixed_rate.entry(belt.as_str()).or_insert(0.0) += plan.outputs.get(item).copied().unwrap_or(0.0);
    }
    let rate = |item: &str| mixed_rate.get(item).copied().or_else(|| plan.outputs.get(item).copied()).unwrap_or(0.0);
    let by_id: HashMap<usize, &Link> = split.links.iter().map(|l| (l.id, l)).collect();
    let small = |l: &Link| {
        l.from >= 0 && l.to == EDGE && (!l.fluid || voids(&l.item)) && !targets.contains(&l.item) && rate(&l.item) < below
    };
    // (Two items sharing a belt, one a lane: both end in the chest, or neither does.)
    let local = |l: &Link| small(l) && l.pair.is_none_or(|p| by_id.get(&p).is_some_and(|o| small(o)));
    let marked: Vec<Link> = split
        .links
        .iter()
        .map(|l| {
            let mut c = l.clone();
            if local(l) {
                c.local = true;
                c.routed = true;
            }
            c
        })
        .collect();
    // A block keeps to the factory's edges its other outputs leave straight out of: a chest on such a side would stand
    // outside the factory (Py production science: block 6's sodium carbonate on the north edge). Its port moves to
    // the opposite side, or else a side across.
    let touch = touch_of(split.blocks.len(), &marked);
    let links = marked
        .iter()
        .map(|l| match l.from_side {
            Some(side) if l.local && touch[l.from as usize].contains(side) => {
                match [side.opposite(), side.cw(), side.ccw()].into_iter().find(|&d| !touch[l.from as usize].contains(d)) {
                    Some(d) => {
                        let mut c = l.clone();
                        c.from_side = Some(d);
                        c
                    }
                    None => l.clone(),
                }
            }
            _ => l.clone(),
        })
        .collect();
    Split { links, ..split.clone() }
}

/// [split] with its small links between blocks carried by logistic robots ([BlocksConfig::bot_links]): every item link
/// (not a fluid, not sharing a belt with another item) between two blocks carrying less than [below] per second. Each
/// keeps its two block ports; the stitch puts a provider chest at one and a requester chest at the other, and no belt
/// through the corridors. A port on a side its block keeps to the factory's edge moves off it (its chest would stand
/// outside the factory).
pub fn with_bot_links(split: &Split, below: Option<f64>) -> Split {
    let Some(below) = below else { return split.clone() };
    let mixed: Vec<&String> = split.plan.mixed.values().collect();
    let marked: Vec<Link> = split
        .links
        .iter()
        .map(|l| {
            let mut c = l.clone();
            if l.inner() && !l.fluid && !l.local && l.pair.is_none() && !mixed.contains(&&l.item) && l.rate < below {
                c.bot = true;
            }
            c
        })
        .collect();
    let touch = touch_of(split.blocks.len(), &marked);
    let off = |b: i32, s: Option<Dir>| -> Option<Dir> {
        let side = s?;
        if !touch[b as usize].contains(side) {
            return s;
        }
        [side.opposite(), side.cw(), side.ccw()].into_iter().find(|&d| !touch[b as usize].contains(d)).or(s)
    };
    let links = marked
        .iter()
        .map(|l| {
            if !l.bot {
                return l.clone();
            }
            let mut c = l.clone();
            c.from_side = off(l.from, l.from_side);
            c.to_side = off(l.to, l.to_side);
            c
        })
        .collect();
    Split { links, ..split.clone() }
}

/// Belt links leaving block [b] that share one output port: those to other blocks of one item on one side, packed into
/// groups of two or three of at most a belt's worth (largest first). Splitters right outside the port give each its
/// own belt.
pub fn shared_outputs<'l>(full: &ProductionPlan, links: &'l [Link], b: usize, tuning: &Tuning) -> Vec<Vec<&'l Link>> {
    let cap = tuning.net.belt_utilisation * game().belt_tier_stacked(&full.belt_tier, full.belt_stack).throughput;
    let mut by_side: IndexMap<(&str, Option<Dir>), Vec<&Link>> = IndexMap::new();
    for l in links.iter().filter(|l| l.from == b as i32 && l.inner() && !l.fluid && l.pair.is_none() && !l.bot) {
        by_side.entry((l.item.as_str(), l.from_side)).or_default().push(l);
    }
    let mut out = Vec::new();
    for ls in by_side.values() {
        let mut sorted = ls.clone();
        sorted.sort_by(|a, b| b.rate.total_cmp(&a.rate));
        let mut groups: Vec<Vec<&Link>> = Vec::new();
        for l in sorted {
            match groups
                .iter_mut()
                .find(|g| g.len() < 3 && g.iter().fold(0.0, |a, x| a + x.rate) + l.rate <= cap + 1e-9)
            {
                Some(g) => g.push(l),
                None => groups.push(vec![l]),
            }
        }
        out.extend(groups);
    }
    out.retain(|g| g.len() > 1);
    out
}

/// The plan of block [b] of [split]: its machines, their terminals, and an input or output port per link it is part
/// of (with [shared], links of one item to other blocks may share an output port, see [shared_outputs]).
pub fn block_plan_of(full: &ProductionPlan, split: &Split, b: usize, tuning: &Tuning, shared: bool) -> BlockPlan {
    block_plan(full, &split.blocks[b], &split.links, b, tuning, shared)
}

/// The plan of block [b] (the machines [ids] of [full]): its machines, their terminals, and an input or output port
/// per link it is part of.
pub fn block_plan(full: &ProductionPlan, ids: &[usize], links: &[Link], b: usize, tuning: &Tuning, shared: bool) -> BlockPlan {
    let local: HashMap<usize, usize> = ids.iter().enumerate().map(|(i, &g)| (g, i)).collect();
    let machines: Vec<MachineInstance> = ids
        .iter()
        .map(|&g| {
            let mut m = full.machines[g].clone();
            m.id = local[&g] as i32;
            m
        })
        .collect();
    let mut terminals: Vec<Terminal> = Vec::new();
    for t in &full.terminals {
        let Some(&lm) = t.machine.and_then(|m| local.get(&(m as usize))) else { continue };
        let mut c = t.clone();
        c.id = terminals.len() as i32;
        c.machine = Some(lm as i32);
        c.port = None;
        terminals.push(c);
    }
    let bi = b as i32;
    let mut ports: Vec<Port> = Vec::new();
    let mut link_of_port: IndexMap<usize, usize> = IndexMap::new();
    let mut links_of_port: IndexMap<usize, Vec<usize>> = IndexMap::new();
    let mut port_of_link: HashMap<usize, usize> = HashMap::new();
    // Robot links (blocks.bot_links) of one item share one chest at each end: a block's provider serves every block
    // that asks for the item, its requester takes from whoever provides it. (A port per link gave a maker of one item
    // for nine blocks nine belts to nine chests, its output dealt out between them by turns.)
    let mut bot_groups: IndexMap<(&str, bool), Vec<&Link>> = IndexMap::new();
    for l in links.iter().filter(|l| l.bot && (l.from == bi || l.to == bi)) {
        bot_groups.entry((l.item.as_str(), l.from == bi)).or_default().push(l);
    }
    let mut group_of: HashMap<usize, Vec<&Link>> = HashMap::new();
    let shared_groups = if shared { shared_outputs(full, links, b, tuning) } else { vec![] };
    for g in shared_groups.into_iter().chain(bot_groups.into_values().filter(|g| g.len() > 1)) {
        for l in &g {
            group_of.insert(l.id, g.clone());
        }
    }
    for l in links.iter().filter(|l| l.from == bi || l.to == bi) {
        if port_of_link.contains_key(&l.id) {
            continue;
        }
        let out = l.from == bi;
        let side = l.side(bi).unwrap_or_else(|| panic!("link {} has no side on block {}", l.id, b));
        let edge = match side {
            Dir::N => "north",
            Dir::E => "east",
            Dir::S => "south",
            Dir::W => "west",
        };
        let end = if l.local && l.fluid {
            "void"
        } else if l.local {
            "chest"
        } else if l.bot {
            if out {
                "provider"
            } else {
                "requester"
            }
        } else {
            "edge"
        };
        let mut spec = ConfigSource::new(l.item.clone());
        spec.edge = Some(edge.to_string());
        let mut port = Port::new(ports.len() as i32, l.item.clone(), vec![spec]);
        port.fluid = l.fluid;
        port.output = out;
        port.single = l.through_corridor();
        port.end = end.to_string();
        let pid = port.id as usize;
        ports.push(port);
        let group: Vec<&Link> = group_of.get(&l.id).cloned().unwrap_or_else(|| vec![l]);
        link_of_port.insert(pid, l.id);
        links_of_port.insert(pid, group.iter().map(|x| x.id).collect());
        for x in &group {
            port_of_link.insert(x.id, pid);
        }
        terminals.push(Terminal {
            id: terminals.len() as i32,
            role: if out { Role::Output } else { Role::Source },
            item: l.item.clone(),
            rate: group.iter().fold(0.0, |a, x| a + x.rate),
            k: 1,
            machine: None,
            port: Some(pid as i32),
            fluid: l.fluid,
        });
    }
    // Input ports of a lane pair know each other.
    for p in ports.iter_mut() {
        let l = &links[link_of_port[&(p.id as usize)]];
        if !p.output {
            if let Some(&q) = l.pair.and_then(|pr| port_of_link.get(&pr)) {
                p.pair_with = q as i32;
            }
        }
    }
    let tier = game().belt_tier_stacked(&full.belt_tier, full.belt_stack);
    let mut nets: Vec<Net> = Vec::new();
    let mut by_item: IndexMap<&str, Vec<&Terminal>> = IndexMap::new();
    for t in terminals.iter().filter(|t| t.role != Role::Sink) {
        by_item.entry(t.item.as_str()).or_default().push(t);
    }
    for (item, ts) in &by_item {
        let takers: Vec<&&Terminal> = ts.iter().filter(|t| matches!(t.role, Role::Consumer | Role::Output)).collect();
        if ts.len() < 2 || takers.is_empty() {
            continue;
        }
        let fluid = ts[0].fluid;
        let flow = takers.iter().fold(0.0, |a, t| a + t.rate);
        let belts = if fluid {
            1
        } else {
            ((flow / (tuning.net.belt_utilisation * tier.throughput) - 1e-9).ceil() as i32).max(1)
        };
        nets.push(Net {
            id: nets.len() as i32,
            item: item.to_string(),
            flow,
            terminals: ts.iter().map(|t| t.id).collect(),
            belt_count: belts,
            lane_pair: None,
            fluid,
        });
    }
    let mine: Vec<&Link> = links.iter().filter(|l| l.from == bi || l.to == bi).collect();
    let mut inputs: IndexMap<String, f64> = IndexMap::new();
    let mut outputs: IndexMap<String, f64> = IndexMap::new();
    for l in &mine {
        let m = if l.to == bi { &mut inputs } else { &mut outputs };
        *m.entry(l.item.clone()).or_insert(0.0) += l.rate;
    }
    let fluid_rates = inputs.iter().filter(|(k, _)| mine.iter().any(|l| &&l.item == k && l.fluid)).map(|(k, v)| (k.clone(), *v)).collect();
    let mut plan = full.clone();
    plan.machines = machines;
    plan.ports = ports;
    plan.terminals = terminals;
    plan.nets = nets;
    plan.raw_rates = inputs;
    plan.fluid_rates = fluid_rates;
    plan.recipe_rates = IndexMap::new();
    plan.warnings = vec![];
    plan.outputs = outputs;
    // Leftovers sharing a mixed belt: the block hands its share on to the factory's edge like any item.
    plan.mixed = full
        .mixed
        .iter()
        .filter(|(item, _)| plan.machines.iter().any(|m| m.item_products().contains_key(*item)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    plan.utilization = full
        .utilization
        .iter()
        .filter(|(r, _)| plan.machines.iter().any(|m| &&m.recipe == r))
        .map(|(k, v)| (k.clone(), *v))
        .collect();
    plan.launched = IndexMap::new();
    plan.margin = 0.0;
    plan.rings = vec![];
    // The block's own sushi loop: the factory's sushi items its machines make ([with_sushi_loops]).
    let sushi: Vec<String> = full
        .sushi
        .keys()
        .filter(|i| plan.machines.iter().any(|m| m.products.get(*i).is_some_and(|r| *r > 1e-12)))
        .cloned()
        .collect();
    let plan = pack_sushi(&plan, &sushi);
    BlockPlan { index: b, plan, global_ids: ids.to_vec(), link_of_port, links_of_port }
}

/// [split] with its blocks' sushi loops (config SushiConfig): the planner's sushi items that one block makes and uses
/// all of go on a loop of that block (plan::with_block_loops; each [block_plan] folds its own).
pub fn with_sushi_loops(split: &Split) -> Split {
    Split { plan: with_block_loops(&split.plan, &split.blocks), ..split.clone() }
}
