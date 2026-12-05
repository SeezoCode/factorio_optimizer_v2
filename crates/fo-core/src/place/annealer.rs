//! Stage 2: simulated annealing over machine positions, VPR schedule (port of src/main/kotlin/place/Annealer.kt).
//! Every random choice comes from one seeded `SplittableRandom`, drawn in the Kotlin version's order, so a seed gives
//! the same placement in both.

use super::clusters::Cluster;
use super::place_model::PlaceModel;
use super::placement::Placement;
use crate::config::PlaceTuning;
use crate::plan::ProductionPlan;
use crate::util::random::SplittableRandom;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnealStats {
    pub initial_cost: f64,
    pub final_cost: f64,
    pub t0: f64,
    pub moves: i64,
    pub temperatures: i32,
}

/// Options of one anneal ([Annealer::anneal]).
#[derive(Clone, Debug)]
pub struct AnnealOpts {
    /// Starting temperature; none: [PlaceTuning::t0_factor] x the spread of the cost change over random moves.
    pub t0: Option<f64>,
    pub max_moves: i64,
    /// Starting move range; none: the box's larger side.
    pub start_range: Option<i32>,
    /// Refine the current placement: the sampled starting temperature is scaled by [AnnealOpts::t0_scale] and the
    /// sampling moves are taken back, so a structured start (columns) is kept.
    pub refine: bool,
    pub t0_scale: f64,
}

impl AnnealOpts {
    pub fn new(max_moves: i64) -> Self {
        AnnealOpts { t0: None, max_moves, start_range: None, refine: false, t0_scale: 1.0 }
    }
}

pub struct Annealer<'a> {
    pub model: PlaceModel<'a>,
    pub rnd: SplittableRandom,
    tun: &'a PlaceTuning,
    n_m: usize,
    ms1: [usize; 1],
    ms2: [usize; 2],
    nx: Vec<i32>,
    ny: Vec<i32>,
    nr: Vec<i32>,
    ox: Vec<i32>,
    oy: Vec<i32>,
    or: Vec<i32>,
    move_size: usize,
    /// Only moves that keep columns (set by a column start with [PlaceTuning::column_moves_only]).
    structured: bool,
    /// Machines of a column or cluster move (they move together); empty for single-machine moves.
    ms_n: Vec<usize>,
    /// Column of each machine from a column start (-1: none); a swap trades the two machines' columns.
    col_of: Vec<i32>,
    swap_cols: bool,
    fluid_machines: Vec<usize>,
    can_swap: bool,
    last_t0: f64,
    /// Cluster of each machine (-1: none); a clustered machine only moves with its whole cluster.
    group_of: Vec<i32>,
    groups: Vec<Cluster>,
}

impl<'a> Annealer<'a> {
    pub fn new(model: PlaceModel<'a>, rnd: SplittableRandom, tun: &'a PlaceTuning) -> Self {
        let n_m = model.n_m;
        let fluid_machines = (0..n_m).filter(|&m| model.fluid[m]).collect();
        let ms = &model.plan.machines;
        let can_swap = (0..n_m).any(|a| (0..n_m).any(|b| ms[a].recipe != ms[b].recipe));
        Annealer {
            model,
            rnd,
            tun,
            n_m,
            ms1: [0],
            ms2: [0, 0],
            nx: vec![0; n_m],
            ny: vec![0; n_m],
            nr: vec![0; n_m],
            ox: vec![0; n_m],
            oy: vec![0; n_m],
            or: vec![0; n_m],
            move_size: 0,
            structured: false,
            ms_n: vec![],
            col_of: vec![-1; n_m],
            swap_cols: false,
            fluid_machines,
            can_swap,
            last_t0: 0.0,
            group_of: vec![-1; n_m],
            groups: vec![],
        }
    }

    pub fn structured(&self) -> bool {
        self.structured
    }
    pub fn last_t0(&self) -> f64 {
        self.last_t0
    }

    // ---------------- direct-insertion clusters (see clusters.rs) ----------------
    /// Machines of each cluster move and turn as one from now on; the next initial placement places them whole.
    pub fn set_clusters(&mut self, cs: Vec<Cluster>) {
        self.group_of.fill(-1);
        for (g, c) in cs.iter().enumerate() {
            for &m in &c.members {
                self.group_of[m] = g as i32;
            }
        }
        self.groups = cs;
    }

    /// Places cluster [g] with its top-left at ([x], [y]) during an initial placement; false if it does not fit.
    fn place_group(&mut self, g: usize, x: i32, y: i32) -> bool {
        let c = &self.groups[g];
        let xs: Vec<i32> = c.dx.iter().map(|d| x + d).collect();
        let ys: Vec<i32> = c.dy.iter().map(|d| y + d).collect();
        let rs = vec![0; c.members.len()];
        if !self.model.legal(&c.members, &xs, &ys, &rs) {
            return false;
        }
        for (i, &m) in c.members.iter().enumerate() {
            self.model.place_one(m, xs[i], ys[i], 0);
        }
        true
    }

    // ---------------- initial placement ----------------
    /// Random legal positions; false if some machine finds no spot in [tries] draws.
    pub fn initial_random(&mut self, tries: i32) -> bool {
        self.model.clear();
        self.structured = false;
        self.col_of.fill(-1);
        let (w, h) = (self.model.w, self.model.h);
        // Clusters first, each whole, then the other machines one by one.
        for g in 0..self.groups.len() {
            let c = &self.groups[g];
            let gw = (0..c.members.len()).map(|i| c.dx[i] + self.model.mw[c.members[i]]).max().unwrap();
            let gh = (0..c.members.len()).map(|i| c.dy[i] + self.model.mh[c.members[i]]).max().unwrap();
            let mut ok = false;
            for _ in 0..tries {
                let x = self.rnd.next_int_range(0, 1.max(w - gw + 1));
                let y = self.rnd.next_int_range(0, 1.max(h - gh + 1));
                if self.place_group(g, x, y) {
                    ok = true;
                    break;
                }
            }
            if !ok {
                return false;
            }
        }
        let mut order: Vec<usize> = (0..self.n_m).filter(|&m| self.group_of[m] < 0).collect();
        self.shuffle(&mut order);
        for m in order {
            let mut ok = false;
            for _ in 0..tries {
                let x = self.rnd.next_int_range(0, 1.max(w - self.model.mw[m] + 1));
                let y = self.rnd.next_int_range(0, 1.max(h - self.model.mh[m] + 1));
                let r = if self.model.fluid[m] { self.rnd.next_int_bound(8) } else { 0 };
                if self.model.legal(&[m], &[x], &[y], &[r]) {
                    self.model.place_one(m, x, y, r);
                    ok = true;
                    break;
                }
            }
            if !ok {
                return false;
            }
        }
        self.model.finish_placing();
        true
    }

    /// Row by row in topological order of the recipe graph, one free tile between machines.
    pub fn initial_rows(&mut self, plan: &ProductionPlan) -> bool {
        self.model.clear();
        self.structured = false;
        self.col_of.fill(-1);
        let depth = recipe_depth(plan);
        let mut order: Vec<usize> = (0..self.n_m).collect();
        order.sort_by_key(|&m| (depth.get(&plan.machines[m].product).copied().unwrap_or(0), m));
        let (mut x, mut y, mut row_h) = (0, 0, 0);
        let (w, h) = (self.model.w, self.model.h);
        for m in order {
            let (mw, mh, fl) = (self.model.mw[m], self.model.mh[m], self.model.fluid[m]);
            let mut placed_here = false;
            while !placed_here {
                if x + mw > w {
                    x = 0;
                    y += row_h + 1;
                    row_h = 0;
                }
                if y + mh > h {
                    return false;
                }
                placed_here = self.place_at_first_rotation(m, x, y);
                if placed_here {
                    row_h = row_h.max(mh + if fl { 1 } else { 0 });
                    x += mw + 1;
                } else {
                    x += 1;
                }
            }
        }
        self.model.finish_placing();
        true
    }

    /// Places [m] at ([x], [y]) in its first legal orientation (only north for machines without fluids).
    fn place_at_first_rotation(&mut self, m: usize, x: i32, y: i32) -> bool {
        for r in 0..8 {
            if !self.model.fluid[m] && r > 0 {
                break;
            }
            if self.model.legal(&[m], &[x], &[y], &[r]) {
                self.model.place_one(m, x, y, r);
                return true;
            }
        }
        false
    }

    /// Columns: machines grouped by recipe (upstream recipes first), stacked from the top of the box with
    /// [PlaceTuning::column_spacing] free tiles between them, a new column when the box height is used up (a recipe
    /// never shares a column with one of another machine width). The corridor before a column is wide enough for an
    /// inserter on each side and about half the belts of the columns on both sides, and at least
    /// [PlaceTuning::column_gap]. A machine that does not fit (fluid stubs, obstacles) slides down. False if the
    /// columns run out of width or height.
    pub fn initial_columns(&mut self, plan: &ProductionPlan) -> bool {
        // Tighter and tighter until it fits: as configured, then without lanes, then narrow corridors with machines
        // of different widths sharing a column.
        self.try_columns(plan, self.tun.column_spacing, true, false)
            || (self.tun.column_spacing > 0 && self.try_columns(plan, 0, true, false))
            || self.try_columns(plan, 0, false, true)
    }

    fn try_columns(&mut self, plan: &ProductionPlan, spacing: i32, item_corridors: bool, mix_widths: bool) -> bool {
        self.model.clear();
        self.structured = false;
        self.col_of.fill(-1);
        let depth = recipe_depth(plan);
        let ms = &plan.machines;
        let mut by_recipe: indexmap::IndexMap<&str, Vec<usize>> = indexmap::IndexMap::new();
        for (m, inst) in ms.iter().enumerate().take(self.n_m) {
            by_recipe.entry(inst.recipe.as_str()).or_default().push(m);
        }
        let mut groups: Vec<Vec<usize>> = by_recipe.into_values().collect();
        groups.sort_by(|a, b| {
            let da = depth.get(&ms[a[0]].product).copied().unwrap_or(0);
            let db = depth.get(&ms[b[0]].product).copied().unwrap_or(0);
            da.cmp(&db).then((-(a.len() as i64)).cmp(&-(b.len() as i64))).then(ms[a[0]].recipe.cmp(&ms[b[0]].recipe))
        });
        // Items each machine moves by inserter (inputs, fuel and item products).
        let items: Vec<usize> = ms.iter().map(|m| m.demand.len() + m.item_products().len()).collect();
        // 1. Columns by height (a fluid machine counts a spare tile for its pipe stubs).
        let (w, h) = (self.model.w, self.model.h);
        let mut cols: Vec<Vec<usize>> = vec![];
        let mut used = h;
        let mut col_w = 0;
        for g in &groups {
            for &m in g {
                let need = self.model.mh[m] + spacing + if self.model.fluid[m] { 1 } else { 0 };
                if used + need > h || (!mix_widths && self.model.mw[m] != col_w) {
                    cols.push(vec![]);
                    used = 0;
                    col_w = self.model.mw[m];
                }
                cols.last_mut().unwrap().push(m);
                used += need;
            }
        }
        // 2. Corridors and placement.
        let busy: Vec<usize> = cols.iter().map(|c| c.iter().map(|&m| items[m]).max().unwrap()).collect();
        let corridor = |i: usize| -> i32 {
            if !item_corridors {
                return self.tun.column_gap;
            }
            let left = if i > 0 { busy[i - 1] } else { 0 } as i32;
            self.tun.column_gap.max(1 + (left + busy[i] as i32 + 1) / 2)
        };
        let corridors: Vec<i32> = (0..cols.len()).map(corridor).collect();
        let mut x = 0;
        for (i, c) in cols.iter().enumerate() {
            for &m in c {
                self.col_of[m] = i as i32;
            }
            x += corridors[i];
            let mut y = 0;
            for &m in c {
                let mut placed_here = false;
                while !placed_here {
                    if x + self.model.mw[m] > w || y + self.model.mh[m] > h {
                        self.model.clear();
                        self.col_of.fill(-1);
                        return false;
                    }
                    placed_here = self.place_at_first_rotation(m, x, y);
                    if placed_here {
                        y += self.model.mh[m] + spacing;
                    } else {
                        y += 1;
                    }
                }
            }
            x += c.iter().map(|&m| self.model.mw[m]).max().unwrap();
        }
        self.model.finish_placing();
        self.structured = self.tun.column_moves_only;
        true
    }

    /// Starts from [p] if it is legal for this model; false otherwise (the model is then empty).
    pub fn initial_from(&mut self, p: &Placement) -> bool {
        let mut ms = p.machines.clone();
        ms.sort_by_key(|pm| pm.id);
        let xs: Vec<i32> = ms.iter().map(|pm| pm.x).collect();
        let ys: Vec<i32> = ms.iter().map(|pm| pm.y).collect();
        let rs: Vec<i32> = ms.iter().map(|pm| pm.code()).collect();
        let ids: Vec<usize> = ms.iter().map(|pm| pm.id as usize).collect();
        self.initial_from_arrays(&ids, &xs, &ys, &rs)
    }

    fn initial_from_arrays(&mut self, ids: &[usize], xs: &[i32], ys: &[i32], rs: &[i32]) -> bool {
        self.model.clear();
        for i in 0..ids.len() {
            if !self.model.legal(&ids[i..=i], &xs[i..=i], &ys[i..=i], &rs[i..=i]) {
                self.model.clear();
                return false;
            }
            self.model.place_one(ids[i], xs[i], ys[i], rs[i]);
        }
        self.model.finish_placing();
        true
    }

    // ---------------- moves ----------------
    /// Proposes a move into the scratch arrays; false if the proposal is illegal.
    fn propose(&mut self, range: i32) -> bool {
        self.ms_n.clear();
        self.swap_cols = false;
        if self.structured {
            let u = self.rnd.next_double();
            return if u < 0.3 {
                self.shift_column(range)
            } else if u < 0.4 {
                self.swap_columns()
            } else if u < 0.7 && self.can_swap {
                if self.tun.column_swap_across {
                    self.swap()
                } else {
                    self.swap_in_column()
                }
            } else if u < 0.9 || self.fluid_machines.is_empty() {
                self.slide(range)
            } else {
                self.rotate()
            };
        }
        if self.tun.column_share > 0.0 && self.groups.is_empty() && self.rnd.next_double() < self.tun.column_share {
            return if self.rnd.next_boolean() { self.shift_column(range) } else { self.swap_columns() };
        }
        if self.tun.di_snap_share > 0.0 && self.model.di_pair_count() > 0 && self.rnd.next_double() < self.tun.di_snap_share
        {
            return self.snap();
        }
        let u = self.rnd.next_double();
        if u < self.tun.shift_share || (!self.can_swap && self.fluid_machines.is_empty()) {
            self.shift(range)
        } else if u < self.tun.shift_share + self.tun.swap_share && self.can_swap {
            self.swap()
        } else if !self.fluid_machines.is_empty() {
            self.rotate()
        } else {
            self.shift(range)
        }
    }

    fn legal1(&mut self) -> bool {
        self.model.legal(&self.ms1, &self.nx[..1], &self.ny[..1], &self.nr[..1])
    }

    fn shift(&mut self, range: i32) -> bool {
        let m = self.rnd.next_int_bound(self.n_m as i32) as usize;
        let (mut dx, mut dy);
        loop {
            dx = self.rnd.next_int_range(-range, range + 1);
            dy = self.rnd.next_int_range(-range, range + 1);
            if !(dx == 0 && dy == 0) {
                break;
            }
        }
        if self.group_of[m] >= 0 {
            let g = self.group_of[m] as usize;
            return if self.rnd.next_int_bound(5) == 0 { self.turn_group(g) } else { self.shift_group(g, dx, dy) };
        }
        self.move_size = 1;
        self.ms1[0] = m;
        self.nx[0] = self.model.px[m] + dx;
        self.ny[0] = self.model.py[m] + dy;
        self.nr[0] = self.model.rot[m];
        self.legal1()
    }

    /// One machine of a direct-insertion pair that does not fit yet goes right beside the other: on a random side, a
    /// 1-tile gap (or 3 for long-handed inserters), overlapping the partner's edge by at least one tile.
    fn snap(&mut self) -> bool {
        let n = self.model.di_pair_count() as i32;
        let mut i = self.rnd.next_int_bound(n) as usize;
        let mut guard = 0;
        while self.model.di_fits(i) && {
            let g = guard;
            guard += 1;
            g < 8
        } {
            i = self.rnd.next_int_bound(n) as usize;
        }
        if self.model.di_fits(i) {
            return false;
        }
        let move_consumer = self.rnd.next_boolean();
        let (m, p) = if move_consumer {
            (self.model.di_consumer(i), self.model.di_producer(i))
        } else {
            (self.model.di_producer(i), self.model.di_consumer(i))
        };
        let gap = if self.model.di_long() && self.rnd.next_int_bound(4) == 0 { 3 } else { 1 };
        let (pw, ph, w, h) = (self.model.mw[p], self.model.mh[p], self.model.mw[m], self.model.mh[m]);
        let (ppx, ppy) = (self.model.px[p], self.model.py[p]);
        let (x, y) = match self.rnd.next_int_bound(4) {
            0 => (ppx - gap - w, ppy - h + 1 + self.rnd.next_int_bound(ph + h - 1)),
            1 => (ppx + pw + gap, ppy - h + 1 + self.rnd.next_int_bound(ph + h - 1)),
            2 => {
                let y = ppy - gap - h;
                (ppx - w + 1 + self.rnd.next_int_bound(pw + w - 1), y)
            }
            _ => {
                let y = ppy + ph + gap;
                (ppx - w + 1 + self.rnd.next_int_bound(pw + w - 1), y)
            }
        };
        if self.group_of[m] >= 0 {
            let g = self.group_of[m] as usize;
            return self.shift_group(g, x - self.model.px[m], y - self.model.py[m]);
        }
        self.move_size = 1;
        self.ms1[0] = m;
        self.nx[0] = x;
        self.ny[0] = y;
        self.nr[0] = self.model.rot[m];
        self.legal1()
    }

    fn legal_n(&mut self) -> bool {
        let k = self.ms_n.len();
        self.model.legal(&self.ms_n, &self.nx[..k], &self.ny[..k], &self.nr[..k])
    }

    /// Cluster [g] moves by ([dx], [dy]).
    fn shift_group(&mut self, g: usize, dx: i32, dy: i32) -> bool {
        self.ms_n.clear();
        self.ms_n.extend_from_slice(&self.groups[g].members);
        self.move_size = self.ms_n.len();
        for (i, &m) in self.ms_n.iter().enumerate() {
            self.nx[i] = self.model.px[m] + dx;
            self.ny[i] = self.model.py[m] + dy;
            self.nr[i] = self.model.rot[m];
        }
        self.legal_n()
    }

    /// Cluster [g] turns a quarter clockwise within its bounding box's top-left corner (its machines are square).
    fn turn_group(&mut self, g: usize) -> bool {
        self.ms_n.clear();
        self.ms_n.extend_from_slice(&self.groups[g].members);
        let md = &self.model;
        let x0 = self.ms_n.iter().map(|&m| md.px[m]).min().unwrap();
        let y0 = self.ms_n.iter().map(|&m| md.py[m]).min().unwrap();
        let gh = self.ms_n.iter().map(|&m| md.py[m] + md.mh[m]).max().unwrap() - y0;
        self.move_size = self.ms_n.len();
        for (i, &m) in self.ms_n.iter().enumerate() {
            let (rx, ry) = (md.px[m] - x0, md.py[m] - y0);
            self.nx[i] = x0 + gh - ry - md.mh[m];
            self.ny[i] = y0 + rx;
            self.nr[i] = md.rot[m];
        }
        self.legal_n()
    }

    fn swap(&mut self) -> bool {
        let n = self.n_m as i32;
        let a = self.rnd.next_int_bound(n) as usize;
        let plan: &'a ProductionPlan = self.model.plan;
        let ms = &plan.machines;
        let mut b;
        let mut guard = 0;
        loop {
            b = self.rnd.next_int_bound(n) as usize;
            guard += 1;
            if !((b == a || ms[a].recipe == ms[b].recipe) && guard < 50) {
                break;
            }
        }
        if b == a || ms[a].recipe == ms[b].recipe {
            return false;
        }
        if self.group_of[a] >= 0 || self.group_of[b] >= 0 {
            return self.shift(4);
        }
        self.move_size = 2;
        self.ms2 = [a, b];
        self.swap_cols = self.col_of[a] != self.col_of[b];
        self.set_swap(a, b);
        self.model.legal(&self.ms2, &self.nx[..2], &self.ny[..2], &self.nr[..2])
    }

    fn set_swap(&mut self, a: usize, b: usize) {
        let md = &self.model;
        self.nx[0] = md.px[b];
        self.ny[0] = md.py[b];
        self.nr[0] = md.rot[a];
        self.nx[1] = md.px[a];
        self.ny[1] = md.py[a];
        self.nr[1] = md.rot[b];
    }

    /// The column machine [m] stands in: its column from the column start, else the machines with the same left edge
    /// and width whose vertical extents chain together with at most one free tile between neighbours.
    fn column_of(&self, m: usize) -> Vec<usize> {
        if self.col_of[m] >= 0 {
            return (0..self.n_m).filter(|&i| self.col_of[i] == self.col_of[m]).collect();
        }
        let md = &self.model;
        let (x, wd) = (md.px[m], md.mw[m]);
        let mut same: Vec<usize> = (0..self.n_m).filter(|&i| md.px[i] == x && md.mw[i] == wd).collect();
        same.sort_by_key(|&i| md.py[i]);
        let i = same.iter().position(|&s| s == m).unwrap();
        let (mut lo, mut hi) = (i, i);
        while lo > 0 && md.py[same[lo]] - (md.py[same[lo - 1]] + md.mh[same[lo - 1]]) <= 1 {
            lo -= 1;
        }
        while hi < same.len() - 1 && md.py[same[hi + 1]] - (md.py[same[hi]] + md.mh[same[hi]]) <= 1 {
            hi += 1;
        }
        same[lo..=hi].to_vec()
    }

    fn shift_column(&mut self, range: i32) -> bool {
        let pick = self.rnd.next_int_bound(self.n_m as i32) as usize;
        let col = self.column_of(pick);
        let (mut dx, mut dy);
        loop {
            dx = self.rnd.next_int_range(-range, range + 1);
            dy = self.rnd.next_int_range(-1, 2);
            if !(dx == 0 && dy == 0) {
                break;
            }
        }
        self.ms_n = col;
        self.move_size = self.ms_n.len();
        for (i, &m) in self.ms_n.iter().enumerate() {
            self.nx[i] = self.model.px[m] + dx;
            self.ny[i] = self.model.py[m] + dy;
            self.nr[i] = self.model.rot[m];
        }
        self.legal_n()
    }

    /// Two columns of equal width trade places (each keeps its own top).
    fn swap_columns(&mut self) -> bool {
        let pa = self.rnd.next_int_bound(self.n_m as i32) as usize;
        let a = self.column_of(pa);
        let pb = self.rnd.next_int_bound(self.n_m as i32) as usize;
        let b = self.column_of(pb);
        let md = &self.model;
        if a == b || md.mw[a[0]] != md.mw[b[0]] || a.iter().any(|m| b.contains(m)) {
            return false;
        }
        let ax = a.iter().map(|&m| md.px[m]).min().unwrap();
        let bx = b.iter().map(|&m| md.px[m]).min().unwrap();
        let ay = a.iter().map(|&m| md.py[m]).min().unwrap();
        let by = b.iter().map(|&m| md.py[m]).min().unwrap();
        for (i, &m) in a.iter().enumerate() {
            self.nx[i] = md.px[m] - ax + bx;
            self.ny[i] = md.py[m] - ay + by;
            self.nr[i] = md.rot[m];
        }
        for (j, &m) in b.iter().enumerate() {
            let i = a.len() + j;
            self.nx[i] = md.px[m] - bx + ax;
            self.ny[i] = md.py[m] - by + ay;
            self.nr[i] = md.rot[m];
        }
        self.ms_n.clear();
        self.ms_n.extend_from_slice(&a);
        self.ms_n.extend_from_slice(&b);
        self.move_size = self.ms_n.len();
        self.legal_n()
    }

    /// Two machines of one column trade places (the column keeps its recipes, their order changes).
    fn swap_in_column(&mut self) -> bool {
        let a = self.rnd.next_int_bound(self.n_m as i32) as usize;
        if self.col_of[a] < 0 {
            return self.swap();
        }
        let plan: &'a ProductionPlan = self.model.plan;
        let ms = &plan.machines;
        let mates: Vec<usize> = (0..self.n_m)
            .filter(|&i| i != a && self.col_of[i] == self.col_of[a] && ms[i].recipe != ms[a].recipe)
            .collect();
        if mates.is_empty() {
            return false;
        }
        let b = mates[self.rnd.index(mates.len())];
        self.move_size = 2;
        self.ms2 = [a, b];
        self.set_swap(a, b);
        self.model.legal(&self.ms2, &self.nx[..2], &self.ny[..2], &self.nr[..2])
    }

    /// One machine up or down its column.
    fn slide(&mut self, range: i32) -> bool {
        let m = self.rnd.next_int_bound(self.n_m as i32) as usize;
        let mut dy;
        loop {
            dy = self.rnd.next_int_range(-range, range + 1);
            if dy != 0 {
                break;
            }
        }
        self.move_size = 1;
        self.ms1[0] = m;
        self.nx[0] = self.model.px[m];
        self.ny[0] = self.model.py[m] + dy;
        self.nr[0] = self.model.rot[m];
        self.legal1()
    }

    fn rotate(&mut self) -> bool {
        let m = self.fluid_machines[self.rnd.index(self.fluid_machines.len())];
        self.move_size = 1;
        self.ms1[0] = m;
        self.nx[0] = self.model.px[m];
        self.ny[0] = self.model.py[m];
        self.nr[0] = (self.model.rot[m] + 1 + self.rnd.next_int_bound(7)) % 8;
        self.legal1()
    }

    fn apply(&mut self) {
        let ms: &[usize] = if !self.ms_n.is_empty() {
            &self.ms_n
        } else if self.move_size == 1 {
            &self.ms1
        } else {
            &self.ms2
        };
        for (i, &m) in ms.iter().enumerate().take(self.move_size) {
            self.ox[i] = self.model.px[m];
            self.oy[i] = self.model.py[m];
            self.or[i] = self.model.rot[m];
        }
        let k = self.move_size;
        self.model.move_to(ms, &self.nx[..k], &self.ny[..k], &self.nr[..k]);
        if self.swap_cols {
            self.trade_columns();
        }
    }

    fn revert(&mut self) {
        let ms: &[usize] = if !self.ms_n.is_empty() {
            &self.ms_n
        } else if self.move_size == 1 {
            &self.ms1
        } else {
            &self.ms2
        };
        let k = self.move_size;
        self.model.move_to(ms, &self.ox[..k], &self.oy[..k], &self.or[..k]);
        if self.swap_cols {
            self.trade_columns();
        }
    }

    fn trade_columns(&mut self) {
        self.col_of.swap(self.ms2[0], self.ms2[1]);
    }

    // ---------------- schedule ----------------
    /// Anneals from the current placement (VPR schedule, then a greedy quench at zero temperature). The model ends
    /// at the best placement seen.
    pub fn anneal(&mut self, o: &AnnealOpts) -> AnnealStats {
        let initial = self.model.cost();
        let mut moves: i64 = 0;
        let max_r = self.model.w.max(self.model.h);
        let mut range = o.start_range.unwrap_or(max_r).clamp(1, max_r);
        let n_sample = 10.max(self.n_m);
        let mut temp = match o.t0 {
            Some(t) => t,
            None => {
                let mut deltas: Vec<f64> = vec![];
                let mut guard = 0;
                while deltas.len() < n_sample && {
                    let g = guard;
                    guard += 1;
                    g < 100 * n_sample
                } {
                    if !self.propose(if o.refine { range } else { max_r }) {
                        continue;
                    }
                    let before = self.model.cost();
                    self.apply();
                    moves += 1;
                    deltas.push(self.model.cost() - before);
                    if o.refine {
                        self.revert();
                    }
                }
                // Kotlin's average() (NaN when empty) and sumOf, both from +0.0 in order.
                let mut sum = 0.0;
                for &d in &deltas {
                    sum += d;
                }
                let mean = if deltas.is_empty() { f64::NAN } else { sum / deltas.len() as f64 };
                let mut sq = 0.0;
                for &d in &deltas {
                    sq += (d - mean) * (d - mean);
                }
                let sd = (sq / 1.max(deltas.len() as i64 - 1) as f64).sqrt();
                self.tun.t0_factor * jmax(sd, 1e-6) * o.t0_scale
            }
        };
        self.last_t0 = temp;
        let per_temp = 50.max((self.tun.moves_per_temp_factor * (self.n_m as f64).powf(4.0 / 3.0)) as i32);
        let mut best = self.model.cost();
        let mut best_p = self.snapshot();
        let mut best_cols = self.col_of.clone();
        let mut temps = 0;
        let nets = 1.max(self.model.net_count()) as f64;
        while moves < o.max_moves {
            let (mut accepted, mut tried) = (0, 0);
            for _ in 0..per_temp {
                if !self.propose(range) {
                    tried += 1;
                    continue;
                }
                tried += 1;
                let before = self.model.cost();
                self.apply();
                moves += 1;
                let d = self.model.cost() - before;
                if d <= 0.0 || self.rnd.next_double() < (-d / temp).exp() {
                    accepted += 1;
                    if self.model.cost() < best - 1e-9 {
                        best = self.model.cost();
                        self.snapshot_into(&mut best_p);
                        best_cols.copy_from_slice(&self.col_of);
                    }
                } else {
                    self.revert();
                }
            }
            temps += 1;
            let a = accepted as f64 / 1.max(tried) as f64;
            temp *= if a > 0.96 {
                0.5
            } else if a > 0.8 {
                0.9
            } else if a > 0.15 {
                0.95
            } else {
                0.8
            };
            range = ((range as f64 * (1.0 - self.tun.target_acceptance + a)) as i32).clamp(1, max_r);
            let c = self.model.cost();
            if temp < self.tun.stop_factor * (if c < 1.0 { 1.0 } else { c }) / nets {
                break;
            }
        }
        // Greedy quench at T = 0.
        for _ in 0..per_temp {
            if !self.propose(1) {
                continue;
            }
            let before = self.model.cost();
            self.apply();
            moves += 1;
            if self.model.cost() > before {
                self.revert();
            } else if self.model.cost() < best - 1e-9 {
                best = self.model.cost();
                self.snapshot_into(&mut best_p);
                best_cols.copy_from_slice(&self.col_of);
            }
        }
        if self.model.cost() > best + 1e-9 {
            let ids: Vec<usize> = (0..self.n_m).collect();
            self.initial_from_arrays(&ids, &best_p.0, &best_p.1, &best_p.2);
            self.col_of.copy_from_slice(&best_cols);
        }
        AnnealStats {
            initial_cost: initial,
            final_cost: self.model.cost(),
            t0: self.last_t0,
            moves,
            temperatures: temps,
        }
    }

    /// Positions and orientations of every machine.
    fn snapshot(&self) -> (Vec<i32>, Vec<i32>, Vec<i32>) {
        (self.model.px.clone(), self.model.py.clone(), self.model.rot.clone())
    }

    fn snapshot_into(&self, s: &mut (Vec<i32>, Vec<i32>, Vec<i32>)) {
        s.0.copy_from_slice(&self.model.px);
        s.1.copy_from_slice(&self.model.py);
        s.2.copy_from_slice(&self.model.rot);
    }

    /// The Kotlin version's shuffle: from the last index down to 0 (one draw more than `Collections.shuffle`).
    fn shuffle(&mut self, list: &mut [usize]) {
        for i in (0..list.len()).rev() {
            let j = self.rnd.next_int_bound(i as i32 + 1) as usize;
            list.swap(i, j);
        }
    }
}

/// `Math.max` on doubles: NaN when either is.
fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

/// Depth of each item in the recipe graph: raw-fed items first (items no machine makes are absent: depth 0).
pub fn recipe_depth(plan: &ProductionPlan) -> HashMap<String, i32> {
    let mut by_product: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, m) in plan.machines.iter().enumerate() {
        by_product.entry(m.product.as_str()).or_default().push(i);
    }
    let mut memo: HashMap<String, i32> = HashMap::new();
    fn depth(
        plan: &ProductionPlan,
        by_product: &HashMap<&str, Vec<usize>>,
        memo: &mut HashMap<String, i32>,
        item: &str,
        guard: i32,
    ) -> i32 {
        if let Some(&d) = memo.get(item) {
            return d;
        }
        let Some(ms) = by_product.get(item) else { return 0 };
        if guard > 50 {
            return 0;
        }
        let mut best: Option<i32> = None;
        for k in plan.machines[ms[0]].demand.keys() {
            let d = depth(plan, by_product, memo, k, guard + 1);
            best = Some(best.map_or(d, |b| b.max(d)));
        }
        let d = 1 + best.unwrap_or(0);
        memo.insert(item.to_string(), d);
        d
    }
    for m in &plan.machines {
        depth(plan, &by_product, &mut memo, &m.product, 0);
    }
    memo
}
