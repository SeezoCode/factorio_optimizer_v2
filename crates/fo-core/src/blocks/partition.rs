//! Which machines go into which block (port of Partition.kt). A block trades an item with the rest of the factory when
//! what its machines make and use of it does not balance; every such (block, item) pair is a port on the block's edge
//! and a belt (or pipe) through the corridors, so the split pays for each of them:
//!
//! cost = sum over blocks b and items i with balance B(b, i) != 0 of w(i) * (L(i) + |B(b, i)| / C(i))
//!      + D * (distinct items each block touches) + O * (blocks used) + sum over blocks of overflow(W(b))
//!
//! where L is [BlocksConfig::link_cost] for a belt and [BlocksConfig::fluid_link_cost] for a pipe, C a belt's share
//! ([BlocksConfig::link_belt_share] of the tier) or a pipe's, w is [BlocksConfig::split_at_weight] for items in
//! [BlocksConfig::split_at] (cheap places to cut) and 1 otherwise, D a small price on blocks that touch many items
//! (they are harder to route inside), and O [BlocksConfig::block_cost]. Raw inputs and products count too: a block
//! that uses iron plate needs a belt of it whoever makes it.
//!
//! W(b) is the block's weight ([machine_weights]): how hard its machines are to connect. overflow is 0 up to the
//! target ([BlockSize::target], max_machines machines of a typical recipe) and k ((W - target) / target)^2 beyond it
//! ([BlocksConfig::overflow_cost] ports for 20 % over), and no block may weigh more than [BlockSize::hard]. With
//! size_by machines every machine weighs 1, the target is max_machines and also the hard limit.

use crate::config::BlocksConfig;
use crate::plan::{ProductionPlan, Role};
use crate::util::random::SplittableRandom;
use indexmap::IndexMap;
use std::collections::HashMap;

/// How hard each machine is to connect: half its belt inserters plus [BlocksConfig::fluid_weight] per pipe
/// connection, at least 1. A furnace (ore in, plate out) weighs 1, an assembler with three inputs about 2, more with
/// fast machines that need several inserters per item. With size_by machines, 1 each.
pub fn machine_weights(plan: &ProductionPlan, cfg: &BlocksConfig, belt_throughput: f64) -> Vec<f64> {
    let mut w = vec![0.0; plan.machines.len()];
    if cfg.size_by == "machines" {
        w.fill(1.0);
        return w;
    }
    for t in &plan.terminals {
        let Some(m) = t.machine else { continue };
        if matches!(t.role, Role::Source | Role::Output) {
            continue;
        }
        let m = m as usize;
        w[m] += if t.fluid { cfg.fluid_weight } else { 0.5 * t.k as f64 };
        // Belts' worth of items in and out: a foundry casting cable fills a belt and more, however few inserters.
        if !t.fluid && belt_throughput > 0.0 {
            w[m] += cfg.belt_weight * t.rate / belt_throughput;
        }
    }
    for x in &mut w {
        *x = x.max(1.0);
    }
    w
}

/// A block's target and largest weight, and the price of going over the target.
#[derive(Clone, Debug)]
pub struct BlockSize {
    pub target: f64,
    pub hard: f64,
    k: f64,
}

impl BlockSize {
    pub fn overflow(&self, w: f64) -> f64 {
        if w <= self.target {
            0.0
        } else {
            let r = (w - self.target) / self.target;
            self.k * (r * r)
        }
    }

    /// The target is max_machines machines of a typical recipe: the mean weight over recipes, each counted once, so
    /// that a job with hundreds of furnaces does not make the typical machine a furnace (which would shrink every
    /// mixed block).
    pub fn of(plan: &ProductionPlan, weights: &[f64], cfg: &BlocksConfig) -> BlockSize {
        if cfg.size_by == "machines" {
            let m = cfg.max_machines as f64;
            return BlockSize { target: m, hard: m, k: 0.0 };
        }
        let mut by_recipe: IndexMap<&str, Vec<usize>> = IndexMap::new();
        for i in 0..weights.len() {
            by_recipe.entry(plan.machines[i].recipe.as_str()).or_default().push(i);
        }
        let per_recipe: Vec<f64> =
            by_recipe.values().map(|ms| ms.iter().fold(0.0, |a, &m| a + weights[m]) / ms.len() as f64).collect();
        let avg = if per_recipe.is_empty() {
            1.0
        } else {
            per_recipe.iter().fold(0.0, |a, &x| a + x) / per_recipe.len() as f64
        };
        let target = cfg.max_machines as f64 * avg;
        BlockSize { target, hard: target * cfg.hard_max, k: cfg.overflow_cost / (0.2 * 0.2) }
    }
}

pub struct PartitionModel<'a> {
    pub plan: &'a ProductionPlan,
    pub cfg: &'a BlocksConfig,
    pub n: usize,
    pub weight: Vec<f64>,
    pub size: BlockSize,
    pub items: Vec<String>,
    /// Per item: price of a port, and price per unit of rate through it.
    pub link_cost: Vec<f64>,
    pub unit_cost: Vec<f64>,
    /// Per machine: the items it makes or uses, and its net rate of each (made minus used).
    pub m_items: Vec<Vec<usize>>,
    pub m_rates: Vec<Vec<f64>>,
    pub recipe_of: Vec<usize>,
    pub recipes: Vec<String>,
    pub diversity: f64,
    /// Recipes kept in blocks of their own (with [BlocksConfig::templates], those the column templates name): a
    /// block of only them gets a ready-made column layout, much denser than a searched mixed block.
    pub pure: Vec<bool>,
    /// Per recipe: the most machines of it one block holds (a pure recipe's column carries no more).
    pub pure_cap: Vec<i64>,
}

impl<'a> PartitionModel<'a> {
    pub const EPS: f64 = 1e-6;
    /// Units/s one pipe between blocks is counted to carry, for the rate part of a fluid link's price.
    pub const PIPE_RATE: f64 = 1000.0;

    /// [pure_recipes]: recipes kept in blocks of their own (see [PartitionModel::pure]), each with the most machines
    /// one such block holds.
    pub fn new(
        plan: &'a ProductionPlan,
        cfg: &'a BlocksConfig,
        belt_throughput: f64,
        pure_recipes: &IndexMap<String, i32>,
    ) -> Self {
        let n = plan.machines.len();
        let weight = machine_weights(plan, cfg, belt_throughput);
        let size = BlockSize::of(plan, &weight, cfg);
        let mut item_idx: IndexMap<String, usize> = IndexMap::new();
        let mut fluid: Vec<String> = Vec::new();
        let mut rates: Vec<HashMap<usize, f64>> = vec![HashMap::new(); n];
        for net in &plan.nets {
            let len = item_idx.len();
            let i = *item_idx.entry(net.item.clone()).or_insert(len);
            if net.fluid && !fluid.contains(&net.item) {
                fluid.push(net.item.clone());
            }
            for t in plan.net_terminals(net) {
                let Some(m) = t.machine else { continue };
                let r = match t.role {
                    Role::Producer => t.rate,
                    Role::Consumer => -t.rate,
                    _ => continue,
                };
                *rates[m as usize].entry(i).or_insert(0.0) += r;
            }
        }
        let items: Vec<String> = item_idx.keys().cloned().collect();
        let belt_cap = cfg.link_belt_share * belt_throughput;
        let split_w = |s: &str| if cfg.split_at.iter().any(|x| x == s) { cfg.split_at_weight } else { 1.0 };
        let is_fluid = |s: &str| fluid.iter().any(|x| x == s);
        let link_cost: Vec<f64> = items
            .iter()
            .map(|s| split_w(s) * if is_fluid(s) { cfg.fluid_link_cost } else { cfg.link_cost })
            .collect();
        let unit_cost: Vec<f64> = items
            .iter()
            .map(|s| split_w(s) * cfg.link_cost / if is_fluid(s) { Self::PIPE_RATE } else { belt_cap })
            .collect();
        let m_items: Vec<Vec<usize>> = rates
            .iter()
            .map(|r| {
                let mut ks: Vec<usize> = r.keys().copied().collect();
                ks.sort_unstable();
                ks
            })
            .collect();
        let m_rates: Vec<Vec<f64>> = (0..n).map(|m| m_items[m].iter().map(|i| rates[m][i]).collect()).collect();
        let mut recipes: Vec<String> = Vec::new();
        let mut r_idx: HashMap<&str, usize> = HashMap::new();
        for m in &plan.machines {
            if !r_idx.contains_key(m.recipe.as_str()) {
                r_idx.insert(m.recipe.as_str(), recipes.len());
                recipes.push(m.recipe.clone());
            }
        }
        let recipe_of: Vec<usize> = plan.machines.iter().map(|m| r_idx[m.recipe.as_str()]).collect();
        let pure: Vec<bool> = recipes.iter().map(|r| cfg.templates && pure_recipes.contains_key(r)).collect();
        let pure_cap: Vec<i64> = recipes
            .iter()
            .zip(&pure)
            .map(|(r, &p)| if p { pure_recipes[r] as i64 } else { i32::MAX as i64 })
            .collect();
        PartitionModel {
            plan,
            cfg,
            n,
            weight,
            size,
            items,
            link_cost,
            unit_cost,
            m_items,
            m_rates,
            recipe_of,
            recipes,
            diversity: 0.15,
            pure,
            pure_cap,
        }
    }

    /// No block mixes a [PartitionModel::pure] recipe with any other, or holds more of it than its cap.
    pub fn pure_ok(&self, assign: &[usize], blocks: usize) -> bool {
        (0..blocks).all(|b| {
            let rs: Vec<usize> = (0..self.n).filter(|&m| assign[m] == b).map(|m| self.recipe_of[m]).collect();
            let mut set: Vec<usize> = rs.clone();
            set.sort_unstable();
            set.dedup();
            (set.len() <= 1 || set.iter().all(|&r| !self.pure[r]))
                && set.iter().all(|&r| rs.iter().filter(|&&x| x == r).count() as i64 <= self.pure_cap[r])
        })
    }

    /// Price of one (block, item) balance [b] with [count] machines of the block touching the item.
    pub fn term(&self, i: usize, b: f64, count: i32) -> f64 {
        (if b.abs() > Self::EPS { self.link_cost[i] + b.abs() * self.unit_cost[i] } else { 0.0 })
            + if count > 0 { self.diversity } else { 0.0 }
    }

    /// The cost of an assignment of machines to blocks, as defined in the module comment.
    pub fn cost(&self, assign: &[usize], blocks: usize) -> f64 {
        let ni = self.items.len();
        let mut bal = vec![vec![0.0; ni]; blocks];
        let mut cnt = vec![vec![0i32; ni]; blocks];
        let mut count = vec![0usize; blocks];
        let mut wsum = vec![0.0; blocks];
        for m in 0..self.n {
            let b = assign[m];
            count[b] += 1;
            wsum[b] += self.weight[m];
            for (k, &i) in self.m_items[m].iter().enumerate() {
                bal[b][i] += self.m_rates[m][k];
                cnt[b][i] += 1;
            }
        }
        let mut c = 0.0;
        for b in 0..blocks {
            if count[b] > 0 {
                c += self.cfg.block_cost + self.size.overflow(wsum[b]);
            }
            for i in 0..ni {
                c += self.term(i, bal[b][i], cnt[b][i]);
            }
        }
        c
    }

    /// Ports the assignment needs: (block, item) pairs that do not balance.
    pub fn ports(&self, assign: &[usize], blocks: usize) -> usize {
        let mut bal = vec![vec![0.0; self.items.len()]; blocks];
        for m in 0..self.n {
            for (k, &i) in self.m_items[m].iter().enumerate() {
                bal[assign[m]][i] += self.m_rates[m][k];
            }
        }
        bal.iter().map(|row| row.iter().filter(|x| x.abs() > Self::EPS).count()).sum()
    }
}

/// A split of the machines into blocks: machine ids per block, and the cost under [PartitionModel].
#[derive(Clone, Debug, PartialEq)]
pub struct Partition {
    pub blocks: Vec<Vec<usize>>,
    pub cost: f64,
    pub ports: usize,
    pub greedy_cost: f64,
    pub greedy_ports: usize,
    /// Every split the search ended with (the greedy one first, then each annealing run's best), cheapest first.
    pub candidates: Vec<Vec<Vec<usize>>>,
}

/// Same-recipe machines of the greedy start, merged along the largest saving.
struct Cluster {
    ms: Vec<usize>,
    bal: Vec<f64>,
    cnt: Vec<i32>,
    w: f64,
}

/// Machines grouped by recipe, groups in the order their recipes first appear (Kotlin's `groupBy`).
fn by_recipe(model: &PartitionModel) -> Vec<Vec<usize>> {
    let mut g: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for m in 0..model.n {
        g.entry(model.recipe_of[m]).or_default().push(m);
    }
    g.into_values().collect()
}

/// Splits [plan] into blocks no heavier than [BlockSize::hard], minimising [PartitionModel]'s cost: first greedily,
/// merging groups of same-recipe machines along the largest saving, then by simulated annealing over single machines
/// (move one to another block, swap two) and whole recipe groups (move every machine of a recipe in a block to another
/// block). Several annealing runs; the cheapest split wins.
pub fn partition_plan(
    plan: &ProductionPlan,
    cfg: &BlocksConfig,
    belt_throughput: f64,
    seed: i64,
    pure: &IndexMap<String, i32>,
) -> Partition {
    let model = PartitionModel::new(plan, cfg, belt_throughput, pure);
    let n = model.n;
    let sz = &model.size;
    let ni = model.items.len();

    // 1. Greedy: same-recipe groups (cut into pieces of at most half a target), merged along the largest saving.
    let cluster_of = |ms: &[usize]| {
        let mut c = Cluster {
            ms: ms.to_vec(),
            bal: vec![0.0; ni],
            cnt: vec![0; ni],
            w: ms.iter().fold(0.0, |a, &m| a + model.weight[m]),
        };
        for &m in ms {
            for (k, &i) in model.m_items[m].iter().enumerate() {
                c.bal[i] += model.m_rates[m][k];
                c.cnt[i] += 1;
            }
        }
        c
    };
    let mut clusters: Vec<Cluster> = Vec::new();
    for ms in by_recipe(&model) {
        let half = if cfg.size_by == "machines" {
            (cfg.max_machines / 2).max(1) as f64
        } else {
            model.weight[ms[0]].max(sz.target / 2.0)
        };
        let total = ms.iter().fold(0.0, |a, &m| a + model.weight[m]);
        let pieces = ((total / half - 1e-9).ceil() as i64).max(1) as usize;
        // (A pure recipe's pieces hold no more than its column carries.)
        let per = (ms.len().div_ceil(pieces) as i64).min(model.pure_cap[model.recipe_of[ms[0]]]) as usize;
        for chunk in ms.chunks(per) {
            clusters.push(cluster_of(chunk));
        }
    }
    let cluster_cost = |c: &Cluster| {
        cfg.block_cost + sz.overflow(c.w) + (0..ni).fold(0.0, |a, i| a + model.term(i, c.bal[i], c.cnt[i]))
    };
    let merged_cost = |a: &Cluster, b: &Cluster| {
        cfg.block_cost
            + sz.overflow(a.w + b.w)
            + (0..ni).fold(0.0, |s, i| s + model.term(i, a.bal[i] + b.bal[i], a.cnt[i] + b.cnt[i]))
    };
    let recipes_of = |c: &Cluster| {
        let mut rs: Vec<usize> = Vec::new();
        for &m in &c.ms {
            let r = model.recipe_of[m];
            if !rs.contains(&r) {
                rs.push(r);
            }
        }
        rs
    };
    loop {
        let mut best = -1.0;
        let (mut bi, mut bj) = (usize::MAX, usize::MAX);
        let costs: Vec<f64> = clusters.iter().map(cluster_cost).collect();
        let rs: Vec<Vec<usize>> = clusters.iter().map(recipes_of).collect();
        for i in 0..clusters.len() {
            for j in i + 1..clusters.len() {
                if clusters[i].w + clusters[j].w > sz.hard + 1e-9 {
                    continue;
                }
                let mut union = rs[i].clone();
                for &r in &rs[j] {
                    if !union.contains(&r) {
                        union.push(r);
                    }
                }
                if union.len() > 1 && union.iter().any(|&r| model.pure[r]) {
                    continue;
                }
                if union.len() == 1
                    && (clusters[i].ms.len() + clusters[j].ms.len()) as i64 > model.pure_cap[rs[i][0]]
                {
                    continue;
                }
                let saving = costs[i] + costs[j] - merged_cost(&clusters[i], &clusters[j]);
                if saving > best {
                    best = saving;
                    bi = i;
                    bj = j;
                }
            }
        }
        if bi == usize::MAX {
            break;
        }
        let b = clusters.remove(bj);
        let a = &mut clusters[bi];
        a.ms.extend(b.ms);
        a.w += b.w;
        for i in 0..ni {
            a.bal[i] += b.bal[i];
            a.cnt[i] += b.cnt[i];
        }
    }
    let k = clusters.len() + 1; // one spare block the annealer may open
    let mut start = vec![0usize; n];
    for (b, c) in clusters.iter().enumerate() {
        for &m in &c.ms {
            start[m] = b;
        }
    }
    let greedy_cost = model.cost(&start, k);
    let greedy_ports = model.ports(&start, k);

    // 2. Annealing from the greedy split.
    let mut found: Vec<(Vec<usize>, f64)> = vec![(start.clone(), greedy_cost)];
    for run in 0..3i64 {
        found.push(anneal(&model, &start, k, SplittableRandom::new(seed.wrapping_mul(7919).wrapping_add(run))));
    }
    let blocks_of = |a: &[usize]| -> Vec<Vec<usize>> {
        (0..k).map(|b| (0..n).filter(|&m| a[m] == b).collect::<Vec<_>>()).filter(|v| !v.is_empty()).collect()
    };
    // Stable, as Kotlin's sortedBy.
    found.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (best_assign, best_cost) = &found[0];
    Partition {
        blocks: blocks_of(best_assign),
        cost: *best_cost,
        ports: model.ports(best_assign, k),
        greedy_cost,
        greedy_ports,
        candidates: found.iter().map(|(a, _)| blocks_of(a)).collect(),
    }
}

/// How to take back a proposed move.
enum Undo {
    One { m: usize, from: usize },
    Swap { a: usize, fa: usize, b: usize, ta: usize },
    Group { ms: Vec<usize>, from: usize },
}

/// The annealer's state: an assignment with each block's balances, counts and weights kept up to date.
struct Annealer<'m, 'a> {
    model: &'m PartitionModel<'a>,
    k: usize,
    assign: Vec<usize>,
    bal: Vec<Vec<f64>>,
    cnt: Vec<Vec<i32>>,
    size: Vec<usize>,
    wsum: Vec<f64>,
    /// Machines per block and recipe, distinct recipes per block and machines of pure recipes per block.
    rcnt: Vec<Vec<i64>>,
    distinct: Vec<usize>,
    pure_in: Vec<usize>,
    by_recipe: Vec<Vec<usize>>,
    rnd: SplittableRandom,
}

impl Annealer<'_, '_> {
    /// A block holding a pure recipe holds nothing else, and no more of it than its column carries ([r]: the recipe
    /// moved in).
    fn pure_ok(&self, b: usize, r: usize) -> bool {
        (self.pure_in[b] == 0 || self.distinct[b] <= 1) && self.rcnt[b][r] <= self.model.pure_cap[r]
    }

    fn delta(&self, m: usize, to: usize) -> f64 {
        let (model, sz) = (self.model, &self.model.size);
        let wt = &model.weight;
        let from = self.assign[m];
        if from == to {
            return 0.0;
        }
        let mut d = 0.0;
        if self.size[from] == 1 {
            d -= model.cfg.block_cost;
        }
        if self.size[to] == 0 {
            d += model.cfg.block_cost;
        }
        d += sz.overflow(self.wsum[from] - wt[m]) - sz.overflow(self.wsum[from]) + sz.overflow(self.wsum[to] + wt[m])
            - sz.overflow(self.wsum[to]);
        let (its, rs) = (&model.m_items[m], &model.m_rates[m]);
        for j in 0..its.len() {
            let (i, r) = (its[j], rs[j]);
            d += model.term(i, self.bal[from][i] - r, self.cnt[from][i] - 1)
                - model.term(i, self.bal[from][i], self.cnt[from][i]);
            d += model.term(i, self.bal[to][i] + r, self.cnt[to][i] + 1) - model.term(i, self.bal[to][i], self.cnt[to][i]);
        }
        d
    }

    fn apply(&mut self, m: usize, to: usize) {
        let model = self.model;
        let from = self.assign[m];
        let (its, rs) = (&model.m_items[m], &model.m_rates[m]);
        for j in 0..its.len() {
            let i = its[j];
            self.bal[from][i] -= rs[j];
            self.cnt[from][i] -= 1;
            self.bal[to][i] += rs[j];
            self.cnt[to][i] += 1;
        }
        self.size[from] -= 1;
        self.size[to] += 1;
        self.wsum[from] -= model.weight[m];
        self.wsum[to] += model.weight[m];
        let r = model.recipe_of[m];
        self.rcnt[from][r] -= 1;
        if self.rcnt[from][r] == 0 {
            self.distinct[from] -= 1;
        }
        if self.rcnt[to][r] == 0 {
            self.distinct[to] += 1;
        }
        self.rcnt[to][r] += 1;
        if model.pure[r] {
            self.pure_in[from] -= 1;
            self.pure_in[to] += 1;
        }
        self.assign[m] = to;
    }

    fn undo(&mut self, u: Undo) {
        match u {
            Undo::One { m, from } => self.apply(m, from),
            Undo::Swap { a, fa, b, ta } => {
                self.apply(b, ta);
                self.apply(a, fa);
            }
            Undo::Group { ms, from } => {
                for m in ms {
                    self.apply(m, from);
                }
            }
        }
    }

    /// A block to move [m] to: mostly one that already trades in one of its items.
    fn target(&mut self, m: usize) -> usize {
        let k = self.k as i32;
        if self.rnd.next_int_bound(10) < 3 || self.model.m_items[m].is_empty() {
            return self.rnd.next_int_bound(k) as usize;
        }
        let its = &self.model.m_items[m];
        let i = its[self.rnd.index(its.len())];
        let holders: Vec<usize> = (0..self.k).filter(|&b| b != self.assign[m] && self.cnt[b][i] > 0).collect();
        if holders.is_empty() {
            self.rnd.next_int_bound(k) as usize
        } else {
            holders[self.rnd.index(holders.len())]
        }
    }

    /// One random move: applied and its cost change returned, with how to undo it; none if not allowed.
    fn propose(&mut self) -> Option<(f64, Undo)> {
        let model = self.model;
        let (n, hard) = (model.n, model.size.hard);
        let wt = &model.weight;
        match self.rnd.next_int_bound(10) {
            0..=4 => {
                // Move one machine.
                let m = self.rnd.index(n);
                let to = self.target(m);
                let from = self.assign[m];
                if to == from || self.wsum[to] + wt[m] > hard + 1e-9 {
                    return None;
                }
                let d = self.delta(m, to);
                self.apply(m, to);
                if !self.pure_ok(to, model.recipe_of[m]) {
                    self.apply(m, from);
                    return None;
                }
                Some((d, Undo::One { m, from }))
            }
            5..=7 => {
                // Swap two machines of different recipes.
                let a = self.rnd.index(n);
                let ta = self.target(a);
                if ta == self.assign[a] || self.size[ta] == 0 {
                    return None;
                }
                let tries: Vec<usize> = (0..8).map(|_| self.rnd.index(n)).collect();
                let b = *tries.iter().find(|&&x| self.assign[x] == ta && model.recipe_of[x] != model.recipe_of[a])?;
                let fa = self.assign[a];
                if self.wsum[ta] + wt[a] - wt[b] > hard + 1e-9 || self.wsum[fa] - wt[a] + wt[b] > hard + 1e-9 {
                    return None;
                }
                let d1 = self.delta(a, ta);
                self.apply(a, ta);
                let d2 = self.delta(b, fa);
                self.apply(b, fa);
                if !self.pure_ok(ta, model.recipe_of[a]) || !self.pure_ok(fa, model.recipe_of[b]) {
                    self.apply(b, ta);
                    self.apply(a, fa);
                    return None;
                }
                Some((d1 + d2, Undo::Swap { a, fa, b, ta }))
            }
            _ => {
                // Move a block's machines of one recipe.
                let g = self.rnd.index(self.by_recipe.len());
                let grp = &self.by_recipe[g];
                let m0 = grp[self.rnd.index(grp.len())];
                let from = self.assign[m0];
                let to = self.target(m0);
                if to == from {
                    return None;
                }
                let ms: Vec<usize> = self.by_recipe[g].iter().copied().filter(|&m| self.assign[m] == from).collect();
                if self.wsum[to] + ms.iter().fold(0.0, |s, &m| s + wt[m]) > hard + 1e-9 {
                    return None;
                }
                let mut d = 0.0;
                for &m in &ms {
                    d += self.delta(m, to);
                    self.apply(m, to);
                }
                if !self.pure_ok(to, model.recipe_of[m0]) {
                    for &m in &ms {
                        self.apply(m, from);
                    }
                    return None;
                }
                Some((d, Undo::Group { ms, from }))
            }
        }
    }
}

/// Simulated annealing over the assignment; the best assignment seen and its cost.
fn anneal(model: &PartitionModel, start: &[usize], k: usize, rnd: SplittableRandom) -> (Vec<usize>, f64) {
    let (n, ni) = (model.n, model.items.len());
    let mut s = Annealer {
        model,
        k,
        assign: start.to_vec(),
        bal: vec![vec![0.0; ni]; k],
        cnt: vec![vec![0; ni]; k],
        size: vec![0; k],
        wsum: vec![0.0; k],
        rcnt: vec![vec![0; model.recipes.len()]; k],
        distinct: vec![0; k],
        pure_in: vec![0; k],
        by_recipe: by_recipe(model),
        rnd,
    };
    for m in 0..n {
        let b = s.assign[m];
        s.size[b] += 1;
        s.wsum[b] += model.weight[m];
        for (j, &i) in model.m_items[m].iter().enumerate() {
            s.bal[b][i] += model.m_rates[m][j];
            s.cnt[b][i] += 1;
        }
        let r = model.recipe_of[m];
        if s.rcnt[b][r] == 0 {
            s.distinct[b] += 1;
        }
        s.rcnt[b][r] += 1;
        if model.pure[r] {
            s.pure_in[b] += 1;
        }
    }
    let mut cost = model.cost(&s.assign, k);
    // Starting temperature: the mean uphill step of a few random moves.
    let (mut up, mut ups) = (0.0, 0);
    for _ in 0..300 {
        if let Some((d, u)) = s.propose() {
            if d > 0.0 {
                up += d;
                ups += 1;
            }
            s.undo(u);
        }
    }
    let t0 = if ups > 0 { up / ups as f64 } else { 1.0 };
    let t_end = t0 * 1e-3;
    let steps = (n as i64 * 400).clamp(30_000, 600_000);
    let alpha = ((t_end / t0).ln() / steps as f64).exp();
    let mut t = t0;
    let mut best = s.assign.clone();
    let mut best_cost = cost;
    for _ in 0..steps {
        if let Some((d, u)) = s.propose() {
            if d <= 0.0 || s.rnd.next_double() < (-d / t).exp() {
                cost += d;
                if cost < best_cost - 1e-9 {
                    best_cost = cost;
                    best = s.assign.clone();
                }
            } else {
                s.undo(u);
            }
        }
        t *= alpha;
    }
    let c = model.cost(&best, k);
    (best, c)
}
