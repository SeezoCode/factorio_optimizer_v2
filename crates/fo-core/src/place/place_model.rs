//! Placement state and the annealing cost, updated incrementally per move (port of
//! src/main/kotlin/place/PlaceModel.kt):
//!
//! $$C = \alpha \sum_n w_n q(k_n) \mathrm{HPWL}_n + \beta \sum_b \max(0, D_b - S_b)^2 + \gamma \sum_m A_m
//!       - \delta \cdot DI + \beta_2 \sum_b h_b D_b + w_b \cdot B - \rho E$$
//!
//! where $E$ credits the nets direct insertion removes altogether ([PlaceModel::net_removal_credit]) and $B$ is the
//! beacons machines are short of. Every move costs O(touched nets + touched bins), never a routing call.
//!
//! Sums over Java hash sets (the direct-insertion pairs and credited nets a move touches) run in Java's order, so the
//! floating-point totals come out bit for bit as the Kotlin version's.

use super::placement::{connections, orientable, PlacedMachine, Placement};
use crate::config::{PlaceTuning, RunConfiguration};
use crate::data::game_constants::GameTables;
use crate::geom::{Dir, Rect, Tile};
use crate::plan::{beacon_need, best_inserter_rate, BeaconSpec, ProductionPlan, Role};
use crate::util::jhash::{collection_capacity, java_int_set_order, JMap};
use std::collections::HashMap;

/// Where a port may be: fixed tiles and edge segments (x0, y0, x1, y1).
struct PortGeom {
    fixed: Vec<Tile>,
    segments: Vec<[i32; 4]>,
}

pub struct PlaceModel<'a> {
    pub plan: &'a ProductionPlan,
    pub config: &'a RunConfiguration,
    pub tun: &'a PlaceTuning,
    pub w: i32,
    pub h: i32,
    pub n_m: usize,
    pub mw: Vec<i32>,
    pub mh: Vec<i32>,
    /// Machines whose orientation matters (they have fluid connections).
    pub fluid: Vec<bool>,
    pub px: Vec<i32>,
    pub py: Vec<i32>,
    /// Orientation code: rotation (quarter turns) + 4 if mirrored.
    pub rot: Vec<i32>,
    placed: bool,
    /// Machines stamped into the grid (all of them once placed).
    pub is_placed: Vec<bool>,

    /// 0 free, -1 obstacle, id + 1 for a machine's footprint.
    pub occ: Vec<i32>,
    /// Used fluid connection tiles: how many machines put a pipe end here, and which fluid (id >= 1).
    conn_cnt: Vec<i32>,
    conn_fl: Vec<i32>,
    /// Connection tiles a machine exposes but its recipe does not use: no pipe may sit there.
    unused_cnt: Vec<i32>,
    /// The tile straight out from each used connection, kept free of machines so a pipe can always reach it.
    stub_cnt: Vec<i32>,
    /// Per machine and orientation code: connection tiles relative to the top-left, as (dx, dy, fluid id or 0).
    conn_rel: Vec<[Vec<i32>; 8]>,

    // ---- nets ----
    n_nets: usize,
    net_machines: Vec<Vec<usize>>,
    net_ports: Vec<Vec<PortGeom>>,
    net_weight: Vec<f64>,
    machine_nets: Vec<Vec<usize>>,
    /// x0, y0, x1, y1 per net.
    nb: Vec<i32>,
    net_hpwl: Vec<f64>,
    net_density: Vec<f64>,

    // ---- RUDY bins ----
    bin: i32,
    bw: i32,
    bin_d: Vec<f64>,
    bin_s: Vec<i32>,
    bin_hist: Vec<f64>,
    bin_cong: Vec<f64>,
    bin_fb: Vec<f64>,
    dirty: Vec<u32>,
    dirty_list: Vec<usize>,
    dirty_n: usize,
    dirty_gen: u32,

    // ---- belt-access demand ----
    access_need: Vec<f64>,

    // ---- pins ----
    pin_need: Vec<i32>,
    pin_pen: Vec<f64>,
    machine_terms: Vec<Vec<usize>>,

    // ---- direct insertion pairs (producer, consumer) ----
    di_a: Vec<usize>,
    di_b: Vec<usize>,
    /// Producer and consumer terminal of each pair.
    di_pt: Vec<usize>,
    di_ct: Vec<usize>,
    di_fit: Vec<bool>,
    di_gain: Vec<f64>,
    /// Current (possibly partial) credit of each pair: 1 when it fits, less when a tile or two off.
    di_score: Vec<f64>,
    machine_pairs: Vec<Vec<usize>>,

    // ---- nets direct insertion can remove: inside the block (no port), items only ----
    /// Consumer terminals of each removable net (empty: the net cannot go away).
    net_consumers: Vec<Vec<usize>>,
    /// Direct-insertion pairs feeding each consumer terminal.
    consumer_pairs: HashMap<usize, Vec<usize>>,
    /// Net of each direct-insertion pair (-1 when not removable).
    pair_net: Vec<i32>,
    net_credit: Vec<f64>,

    // ---- beacons: lattice spots in range of each machine size at each position, and each machine's need ----
    beacon_need: Vec<i32>,
    beacon_cov: HashMap<(i32, i32), Vec<i32>>,
    beacon_pen: Vec<f64>,

    // ---- totals ----
    pub wl: f64,
    pub cong: f64,
    pub pin: f64,
    /// Belt inserters the fitting direct-insertion pairs save.
    pub di: f64,
    /// Credit for the nets direct insertion covers (wholly or partly), see [PlaceModel::net_removal_credit].
    pub elim: f64,
    pub fb: f64,
    pub bcn: f64,
    pub beta2: f64,

    path_cost: bool,
    path_done: Vec<bool>,
    ok5: bool,
    ok6: bool,
    long_handed: bool,

    // ---- scratch for [PlaceModel::move_to] ----
    net_mark: Vec<u32>,
    pin_mark: Vec<u32>,
    pair_mark: Vec<u32>,
    mark_gen: u32,
    touched: Vec<usize>,
    pin_list: Vec<usize>,
    pair_list: Vec<i32>,
    credit_list: Vec<i32>,
}

impl<'a> PlaceModel<'a> {
    /// A model of [plan] in a [w] x [h] box with [obstacles] kept free; [beacons] are fixed beacon spots (top-left;
    /// beacon lattice) machines are pulled next to, with their beacon [beacon_spec].
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        g: &GameTables,
        plan: &'a ProductionPlan,
        config: &'a RunConfiguration,
        tun: &'a PlaceTuning,
        w: i32,
        h: i32,
        obstacles: impl IntoIterator<Item = Tile>,
        beacons: &[Tile],
        beacon_spec: Option<&BeaconSpec>,
    ) -> Self {
        let n_m = plan.machines.len();
        let mw: Vec<i32> = plan.machines.iter().map(|m| m.w).collect();
        let mh: Vec<i32> = plan.machines.iter().map(|m| m.h).collect();
        let fluid: Vec<bool> = plan.machines.iter().map(|m| orientable(g, m)).collect();
        let size = (w * h) as usize;
        let mut occ = vec![0; size];
        for t in obstacles {
            if (0..w).contains(&t.x) && (0..h).contains(&t.y) {
                occ[(t.y * w + t.x) as usize] = -1;
            }
        }
        let mut fluid_ids: HashMap<String, i32> = HashMap::new();
        let conn_rel: Vec<[Vec<i32>; 8]> = plan
            .machines
            .iter()
            .map(|inst| {
                std::array::from_fn(|code| {
                    let cs = connections(g, inst, 0, 0, code as i32 % 4, code >= 4);
                    let mut a = Vec::with_capacity(cs.len() * 3);
                    for c in cs {
                        a.push(c.tile.x);
                        a.push(c.tile.y);
                        a.push(match c.fluid {
                            Some(f) => {
                                let next = fluid_ids.len() as i32 + 1;
                                *fluid_ids.entry(f).or_insert(next)
                            }
                            None => 0,
                        });
                    }
                    a
                })
            })
            .collect();

        let nets = &plan.nets;
        let n_nets = nets.len();
        let net_machines: Vec<Vec<usize>> = nets
            .iter()
            .map(|net| {
                let mut v: Vec<usize> = vec![];
                for t in plan.net_terminals(net) {
                    if let Some(m) = t.machine {
                        if !v.contains(&(m as usize)) {
                            v.push(m as usize);
                        }
                    }
                }
                v
            })
            .collect();
        let net_ports: Vec<Vec<PortGeom>> = nets
            .iter()
            .map(|net| plan.net_terminals(net).filter_map(|t| t.port).map(|pid| port_geom(plan, pid as usize, w, h)).collect())
            .collect();
        assert!(tun.belt_cost == "hpwl" || tun.belt_cost == "path", "place.belt_cost must be \"hpwl\" or \"path\"");
        // A path estimate already grows with the terminal count; q(k) corrects only the bounding box.
        let net_weight: Vec<f64> = nets
            .iter()
            .map(|net| {
                let k = net.terminals.len() as i32;
                net.belt_count as f64 * if tun.belt_cost == "path" { 1.0 } else { tun.q(k) }
            })
            .collect();
        let machine_nets: Vec<Vec<usize>> =
            (0..n_m).map(|m| (0..n_nets).filter(|&n| net_machines[n].contains(&m)).collect()).collect();

        let mut pin_need = vec![0; n_m];
        let mut access_need = vec![0.0; n_m];
        for t in &plan.terminals {
            if let Some(m) = t.machine {
                if t.role != Role::Source && !t.fluid {
                    pin_need[m as usize] += t.k;
                }
            }
        }
        for t in &plan.terminals {
            if let Some(m) = t.machine {
                if t.role != Role::Source && !t.fluid {
                    access_need[m as usize] += tun.access_demand * (t.k as f64 + tun.access_belt_tiles);
                }
            }
        }

        // Direct-insertion pairs, as terminal ids.
        let mut pairs: Vec<(usize, usize)> = vec![];
        if config.trick("I5") || config.trick("I6") {
            let producers: Vec<_> = plan.terminals.iter().filter(|t| t.role == Role::Producer && !t.fluid).collect();
            let consumers: Vec<_> =
                plan.terminals.iter().filter(|t| t.role == Role::Consumer && t.machine.is_some() && !t.fluid).collect();
            for p in &producers {
                for c in &consumers {
                    if p.item == c.item && p.machine != c.machine {
                        pairs.push((p.id as usize, c.id as usize));
                    }
                }
            }
        }
        let di_pt: Vec<usize> = pairs.iter().map(|p| p.0).collect();
        let di_ct: Vec<usize> = pairs.iter().map(|p| p.1).collect();
        let di_a: Vec<usize> = di_pt.iter().map(|&t| plan.terminals[t].machine.unwrap() as usize).collect();
        let di_b: Vec<usize> = di_ct.iter().map(|&t| plan.terminals[t].machine.unwrap() as usize).collect();
        let pick = best_inserter_rate(g, config, true, false);
        let di_gain: Vec<f64> =
            (0..pairs.len()).map(|i| plan.terminals[di_pt[i]].rate.min(plan.terminals[di_ct[i]].rate) / pick).collect();
        let machine_pairs: Vec<Vec<usize>> =
            (0..n_m).map(|m| (0..pairs.len()).filter(|&i| di_a[i] == m || di_b[i] == m).collect()).collect();
        let mut term_net: HashMap<usize, usize> = HashMap::new();
        for (n, net) in nets.iter().enumerate() {
            for &t in &net.terminals {
                term_net.insert(t as usize, n);
            }
        }
        let net_consumers: Vec<Vec<usize>> = nets
            .iter()
            .map(|net| {
                let ts: Vec<_> = plan.net_terminals(net).collect();
                let removable = !net.fluid
                    && ts.iter().all(|t| t.port.is_none() && t.machine.is_some() && t.role != Role::Sink)
                    && ts.iter().any(|t| t.role == Role::Producer)
                    && ts.iter().any(|t| t.role == Role::Consumer);
                if removable {
                    ts.iter().filter(|t| t.role == Role::Consumer).map(|t| t.id as usize).collect()
                } else {
                    vec![]
                }
            })
            .collect();
        let mut consumer_pairs: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, &c) in di_ct.iter().enumerate() {
            consumer_pairs.entry(c).or_default().push(i);
        }
        let pair_net: Vec<i32> = (0..pairs.len())
            .map(|i| match term_net.get(&di_ct[i]) {
                Some(&n) if !net_consumers[n].is_empty() => n as i32,
                _ => -1,
            })
            .collect();
        let machine_terms: Vec<Vec<usize>> = (0..n_m)
            .map(|m| {
                plan.terminals
                    .iter()
                    .filter(|t| t.machine == Some(m as i32) && t.role != Role::Source && !t.fluid)
                    .map(|t| t.id as usize)
                    .collect()
            })
            .collect();

        let bin = tun.rudy_bin;
        let bw = (w + bin - 1) / bin;
        let bh = (h + bin - 1) / bin;
        let nbins = (bw * bh) as usize;
        let mut bin_s = vec![0; nbins];
        for by in 0..bh {
            for bx in 0..bw {
                let mut s = 0;
                for y in by * bin..h.min((by + 1) * bin) {
                    for x in bx * bin..w.min((bx + 1) * bin) {
                        if occ[(y * w + x) as usize] == 0 {
                            s += 1;
                        }
                    }
                }
                bin_s[(by * bw + bx) as usize] = s;
            }
        }

        // Beacons.
        let need: Vec<i32> = plan
            .machines
            .iter()
            .map(|m| if beacon_spec.is_none() || beacons.is_empty() { 0 } else { beacon_need(m.crafts, &m.beacon_crafts) })
            .collect();
        let mut beacon_cov: HashMap<(i32, i32), Vec<i32>> = HashMap::new();
        if need.iter().any(|&n| n != 0) {
            let spec = beacon_spec.unwrap();
            for m in 0..n_m {
                if need[m] <= 0 {
                    continue;
                }
                let (sw, sh) = (mw[m], mh[m]);
                beacon_cov.entry((sw, sh)).or_insert_with(|| {
                    // Difference array over machine top-left positions in range of each beacon.
                    let row = (w + 1) as usize;
                    let mut d = vec![0i32; ((w + 1) * (h + 1)) as usize];
                    for b in beacons {
                        let x0 = 0.max(b.x - spec.supply - sw + 1);
                        let x1 = w.min(b.x + spec.size + spec.supply);
                        let y0 = 0.max(b.y - spec.supply - sh + 1);
                        let y1 = h.min(b.y + spec.size + spec.supply);
                        if x0 < x1 && y0 < y1 {
                            let (x0, x1, y0, y1) = (x0 as usize, x1 as usize, y0 as usize, y1 as usize);
                            d[y0 * row + x0] += 1;
                            d[y0 * row + x1] -= 1;
                            d[y1 * row + x0] -= 1;
                            d[y1 * row + x1] += 1;
                        }
                    }
                    let mut c = vec![0i32; size];
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            d[y * row + x] += (if x > 0 { d[y * row + x - 1] } else { 0 })
                                + (if y > 0 { d[(y - 1) * row + x] } else { 0 })
                                - (if x > 0 && y > 0 { d[(y - 1) * row + x - 1] } else { 0 });
                            c[y * w as usize + x] = d[y * row + x];
                        }
                    }
                    c
                });
            }
        }

        let n_pairs = pairs.len();
        PlaceModel {
            plan,
            config,
            tun,
            w,
            h,
            n_m,
            mw,
            mh,
            fluid,
            px: vec![0; n_m],
            py: vec![0; n_m],
            rot: vec![0; n_m],
            placed: false,
            is_placed: vec![false; n_m],
            occ,
            conn_cnt: vec![0; size],
            conn_fl: vec![0; size],
            unused_cnt: vec![0; size],
            stub_cnt: vec![0; size],
            conn_rel,
            n_nets,
            net_machines,
            net_ports,
            net_weight,
            machine_nets,
            nb: vec![0; 4 * n_nets],
            net_hpwl: vec![0.0; n_nets],
            net_density: vec![0.0; n_nets],
            bin,
            bw,
            bin_d: vec![0.0; nbins],
            bin_s,
            bin_hist: vec![0.0; nbins],
            bin_cong: vec![0.0; nbins],
            bin_fb: vec![0.0; nbins],
            dirty: vec![0; nbins],
            dirty_list: vec![0; nbins],
            dirty_n: 0,
            dirty_gen: 0,
            access_need,
            pin_need,
            pin_pen: vec![0.0; n_m],
            machine_terms,
            di_a,
            di_b,
            di_pt,
            di_ct,
            di_fit: vec![false; n_pairs],
            di_gain,
            di_score: vec![0.0; n_pairs],
            machine_pairs,
            net_consumers,
            consumer_pairs,
            pair_net,
            net_credit: vec![0.0; n_nets],
            beacon_need: need,
            beacon_cov,
            beacon_pen: vec![0.0; n_m],
            wl: 0.0,
            cong: 0.0,
            pin: 0.0,
            di: 0.0,
            elim: 0.0,
            fb: 0.0,
            bcn: 0.0,
            beta2: 0.0,
            path_cost: tun.belt_cost == "path",
            path_done: vec![false; n_m],
            ok5: config.trick("I5"),
            ok6: config.trick("I6"),
            long_handed: config.inserters.allowed.iter().any(|i| i == "long-handed-inserter"),
            net_mark: vec![0; n_nets],
            pin_mark: vec![0; n_m],
            pair_mark: vec![0; n_pairs],
            mark_gen: 0,
            touched: vec![],
            pin_list: vec![],
            pair_list: vec![],
            credit_list: vec![],
        }
    }

    pub fn placed(&self) -> bool {
        self.placed
    }

    pub fn cost(&self) -> f64 {
        let t = self.tun;
        t.alpha * self.wl + t.beta * self.cong + t.gamma * self.pin - t.delta * self.di + self.beta2 * self.fb
            + t.beacon_weight * self.bcn
            - t.net_removal * self.elim
    }

    pub fn q(&self, k: i32) -> f64 {
        self.tun.q(k)
    }

    /// Squared shortfall of beacons in range of machine [m] where it stands.
    fn beacon_penalty(&self, m: usize) -> f64 {
        if self.beacon_need[m] == 0 {
            return 0.0;
        }
        let c = &self.beacon_cov[&(self.mw[m], self.mh[m])];
        let (x, y) = (self.px[m], self.py[m]);
        let have = if self.in_box(x, y) { c[(y * self.w + x) as usize] } else { 0 };
        let s = 0.max(self.beacon_need[m] - have);
        (s * s) as f64
    }

    /// Beacons machine [m] is short of where it stands (lattice spots only).
    pub fn beacon_short(&self, m: usize) -> i32 {
        if self.beacon_need[m] == 0 {
            0
        } else {
            self.beacon_penalty(m).sqrt() as i32
        }
    }

    // ---------------- geometry helpers ----------------
    /// Used fluid connection tiles of machine [m] in orientation [code] at ([x], [y]), with their fluid ids.
    pub fn fluid_tiles_of(&self, m: usize, x: i32, y: i32, code: i32) -> Vec<(Tile, i32)> {
        let a = &self.conn_rel[m][code as usize];
        (0..a.len() / 3).filter(|&i| a[3 * i + 2] != 0).map(|i| (Tile::new(x + a[3 * i], y + a[3 * i + 1]), a[3 * i + 2])).collect()
    }

    /// [PlaceModel::fluid_tiles_of] where machine [m] stands now.
    pub fn fluid_tiles(&self, m: usize) -> Vec<(Tile, i32)> {
        self.fluid_tiles_of(m, self.px[m], self.py[m], self.rot[m])
    }

    fn in_box(&self, x: i32, y: i32) -> bool {
        x >= 0 && x < self.w && y >= 0 && y < self.h
    }

    /// Grid index of the stub of connection [i] (of [a], machine [m]'s table) at ([x], [y]), or -1 outside the box.
    fn stub(&self, m: usize, a: &[i32], i: usize, x: i32, y: i32) -> i32 {
        let (dx, dy) = (a[3 * i], a[3 * i + 1]);
        let (sx, sy) = if dy < 0 {
            (dx, dy - 1)
        } else if dy >= self.mh[m] {
            (dx, dy + 1)
        } else if dx < 0 {
            (dx - 1, dy)
        } else {
            (dx + 1, dy)
        };
        if self.in_box(x + sx, y + sy) {
            (y + sy) * self.w + x + sx
        } else {
            -1
        }
    }

    /// Writes or erases a machine in the grids only (no cost bookkeeping).
    fn raw_stamp(&mut self, m: usize, x: i32, y: i32, code: i32, add: bool) {
        let v = if add { m as i32 + 1 } else { 0 };
        let w = self.w;
        for yy in y..y + self.mh[m] {
            for xx in x..x + self.mw[m] {
                self.occ[(yy * w + xx) as usize] = v;
            }
        }
        let a = std::mem::take(&mut self.conn_rel[m][code as usize]);
        let inc = if add { 1 } else { -1 };
        for i in 0..a.len() / 3 {
            let (cx, cy) = (x + a[3 * i], y + a[3 * i + 1]);
            if !self.in_box(cx, cy) {
                continue;
            }
            let t = (cy * w + cx) as usize;
            let f = a[3 * i + 2];
            if f == 0 {
                self.unused_cnt[t] += inc;
            } else {
                self.conn_cnt[t] += inc;
                if add {
                    self.conn_fl[t] = f;
                } else if self.conn_cnt[t] == 0 {
                    self.conn_fl[t] = 0;
                }
                let st = self.stub(m, &a, i, x, y);
                if st >= 0 {
                    self.stub_cnt[st as usize] += inc;
                }
            }
        }
        self.conn_rel[m][code as usize] = a;
    }

    /// Can machine [m] stand at ([x], [y]) in orientation [code] against what is in the grids now?
    fn fits_at(&self, m: usize, x: i32, y: i32, code: i32) -> bool {
        let w = self.w;
        for yy in y..y + self.mh[m] {
            for xx in x..x + self.mw[m] {
                if !self.in_box(xx, yy) {
                    return false;
                }
                let t = (yy * w + xx) as usize;
                if self.occ[t] != 0 || self.conn_cnt[t] != 0 || self.stub_cnt[t] != 0 {
                    return false;
                }
            }
        }
        let a = &self.conn_rel[m][code as usize];
        for i in 0..a.len() / 3 {
            let (cx, cy) = (x + a[3 * i], y + a[3 * i + 1]);
            let f = a[3 * i + 2];
            if f == 0 {
                // An unused connection may not sit on another machine's pipe end.
                if self.in_box(cx, cy) {
                    let t = (cy * w + cx) as usize;
                    if self.conn_cnt[t] != 0 || self.stub_cnt[t] != 0 {
                        return false;
                    }
                }
                continue;
            }
            if !self.in_box(cx, cy) {
                return false;
            }
            let t = (cy * w + cx) as usize;
            if self.occ[t] != 0 || self.unused_cnt[t] != 0 {
                return false;
            }
            let st = self.stub(m, a, i, x, y);
            if st < 0 {
                return false;
            }
            let st = st as usize;
            if self.occ[st] != 0 || self.unused_cnt[st] != 0 || self.stub_cnt[st] != 0 {
                return false;
            }
            if self.conn_cnt[st] != 0 && self.conn_fl[st] != f {
                return false;
            }
            if self.conn_cnt[t] != 0 && self.conn_fl[t] != f {
                return false;
            }
            // Pipes of different fluids may not touch.
            for d in Dir::ALL {
                let (nx, ny) = (cx + d.dx(), cy + d.dy());
                if self.in_box(nx, ny) {
                    let n = (ny * w + nx) as usize;
                    if self.conn_cnt[n] != 0 && self.conn_fl[n] != f {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// Can the machines [ms] stand at the given positions and orientations (the others staying put)?
    pub fn legal(&mut self, ms: &[usize], nx: &[i32], ny: &[i32], nr: &[i32]) -> bool {
        for &m in ms {
            if self.is_placed[m] {
                self.raw_stamp(m, self.px[m], self.py[m], self.rot[m], false);
            }
        }
        let mut ok = true;
        let mut added = 0;
        for i in 0..ms.len() {
            if !self.fits_at(ms[i], nx[i], ny[i], nr[i]) {
                ok = false;
                break;
            }
            self.raw_stamp(ms[i], nx[i], ny[i], nr[i], true);
            added += 1;
        }
        for i in 0..added {
            self.raw_stamp(ms[i], nx[i], ny[i], nr[i], false);
        }
        for &m in ms {
            if self.is_placed[m] {
                self.raw_stamp(m, self.px[m], self.py[m], self.rot[m], true);
            }
        }
        ok
    }

    // ---------------- occupancy ----------------
    fn is_free(&self, t: usize) -> bool {
        self.occ[t] == 0 && self.conn_cnt[t] == 0
    }

    fn bin_of(&self, x: i32, y: i32) -> usize {
        ((y / self.bin) * self.bw + x / self.bin) as usize
    }

    fn stamp(&mut self, m: usize, add: bool) {
        let v = if add { m as i32 + 1 } else { 0 };
        let w = self.w;
        let (px, py) = (self.px[m], self.py[m]);
        for yy in py..py + self.mh[m] {
            for xx in px..px + self.mw[m] {
                self.occ[(yy * w + xx) as usize] = v;
                let b = self.bin_of(xx, yy);
                self.bin_s[b] += if add { -1 } else { 1 };
                self.mark_dirty(b);
            }
        }
        let code = self.rot[m] as usize;
        let a = std::mem::take(&mut self.conn_rel[m][code]);
        let inc = if add { 1 } else { -1 };
        for i in 0..a.len() / 3 {
            let f = a[3 * i + 2];
            let (cx, cy) = (px + a[3 * i], py + a[3 * i + 1]);
            if !self.in_box(cx, cy) {
                continue;
            }
            let t = (cy * w + cx) as usize;
            if f == 0 {
                self.unused_cnt[t] += inc;
                continue;
            }
            let st = self.stub(m, &a, i, px, py);
            if st >= 0 {
                self.stub_cnt[st as usize] += inc;
            }
            let was_free = self.is_free(t);
            self.conn_cnt[t] += inc;
            if add {
                self.conn_fl[t] = f;
            } else if self.conn_cnt[t] == 0 {
                self.conn_fl[t] = 0;
            }
            if was_free != self.is_free(t) {
                let b = self.bin_of(cx, cy);
                self.bin_s[b] += if was_free { -1 } else { 1 };
                self.mark_dirty(b);
            }
        }
        self.conn_rel[m][code] = a;
    }

    fn mark_dirty(&mut self, b: usize) {
        if self.dirty[b] != self.dirty_gen {
            self.dirty[b] = self.dirty_gen;
            self.dirty_list[self.dirty_n] = b;
            self.dirty_n += 1;
        }
    }

    // ---------------- nets ----------------
    fn cx(&self, m: usize) -> i32 {
        self.px[m] + self.mw[m] / 2
    }
    fn cy(&self, m: usize) -> i32 {
        self.py[m] + self.mh[m] / 2
    }

    /// Gaps a greedy path leaves between the inserter rings (footprint plus one tile) of net [n]'s machines,
    /// starting at its port point when it has one, else at its first machine: 0 when every next machine shares a
    /// corridor with the last, more for every detour a belt would have to make.
    fn ring_gaps(&mut self, n: usize, port_x: i32, port_y: i32, has_port: bool) -> f64 {
        let ms = std::mem::take(&mut self.net_machines[n]);
        if ms.is_empty() {
            self.net_machines[n] = ms;
            return 0.0;
        }
        let (mut ax0, mut ay0, mut ax1, mut ay1);
        let mut left = ms.len();
        if has_port {
            ax0 = port_x;
            ax1 = port_x;
            ay0 = port_y;
            ay1 = port_y;
        } else {
            let m = ms[0];
            self.path_done[m] = true;
            left -= 1;
            ax0 = self.px[m] - 1;
            ay0 = self.py[m] - 1;
            ax1 = self.px[m] + self.mw[m];
            ay1 = self.py[m] + self.mh[m];
        }
        let mut total = 0i32;
        while left > 0 {
            let mut best = usize::MAX;
            let mut best_d = i32::MAX;
            for &m in &ms {
                if self.path_done[m] {
                    continue;
                }
                let (bx0, by0) = (self.px[m] - 1, self.py[m] - 1);
                let (bx1, by1) = (self.px[m] + self.mw[m], self.py[m] + self.mh[m]);
                let d = 0.max((bx0 - ax1).max(ax0 - bx1)) + 0.max((by0 - ay1).max(ay0 - by1));
                if d < best_d {
                    best_d = d;
                    best = m;
                }
            }
            self.path_done[best] = true;
            left -= 1;
            total += best_d;
            ax0 = self.px[best] - 1;
            ay0 = self.py[best] - 1;
            ax1 = self.px[best] + self.mw[best];
            ay1 = self.py[best] + self.mh[best];
        }
        for &m in &ms {
            self.path_done[m] = false;
        }
        self.net_machines[n] = ms;
        total as f64
    }

    fn compute_net(&mut self, n: usize) {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for &m in &self.net_machines[n] {
            let (x, y) = (self.cx(m), self.cy(m));
            if x < x0 {
                x0 = x;
            }
            if x > x1 {
                x1 = x;
            }
            if y < y0 {
                y0 = y;
            }
            if y > y1 {
                y1 = y;
            }
        }
        let (w, h) = (self.w, self.h);
        if x0 == i32::MAX {
            x0 = w / 2;
            x1 = w / 2;
            y0 = h / 2;
            y1 = h / 2;
        }
        // Each port adds its point closest to the machines' box (the first one also starts the path estimate).
        let (mut has_port, mut port_x, mut port_y) = (false, 0, 0);
        for pg in &self.net_ports[n] {
            let (mut best_x, mut best_y, mut best_d) = (0, 0, i32::MAX);
            let mut consider = |x: i32, y: i32| {
                let d = 0.max((x0 - x).max(x - x1)) + 0.max((y0 - y).max(y - y1));
                if d < best_d {
                    best_d = d;
                    best_x = x;
                    best_y = y;
                }
            };
            for t in &pg.fixed {
                consider(t.x, t.y);
            }
            for s in &pg.segments {
                consider(x0.clamp(s[0], s[2]), y0.clamp(s[1], s[3]));
                consider(x1.clamp(s[0], s[2]), y1.clamp(s[1], s[3]));
            }
            if best_d != i32::MAX {
                if !has_port {
                    has_port = true;
                    port_x = best_x;
                    port_y = best_y;
                }
                x0 = x0.min(best_x);
                x1 = x1.max(best_x);
                y0 = y0.min(best_y);
                y1 = y1.max(best_y);
            }
        }
        self.nb[4 * n] = x0.clamp(0, w - 1);
        self.nb[4 * n + 1] = y0.clamp(0, h - 1);
        self.nb[4 * n + 2] = x1.clamp(0, w - 1);
        self.nb[4 * n + 3] = y1.clamp(0, h - 1);
        self.net_hpwl[n] = ((x1 - x0) + (y1 - y0)) as f64;
        if self.path_cost {
            self.net_hpwl[n] += self.tun.path_weight * self.ring_gaps(n, port_x, port_y, has_port);
        }
        let area = (self.nb[4 * n + 2] - self.nb[4 * n] + 1) * (self.nb[4 * n + 3] - self.nb[4 * n + 1] + 1);
        self.net_density[n] = self.net_weight[n] * self.net_hpwl[n] / area as f64;
    }

    /// Adds (sign 1) or removes (sign -1) a net's RUDY demand.
    fn spread(&mut self, n: usize, sign: f64) {
        let (x0, y0, x1, y1) = (self.nb[4 * n], self.nb[4 * n + 1], self.nb[4 * n + 2], self.nb[4 * n + 3]);
        let d = self.net_density[n] * sign;
        if d == 0.0 {
            return;
        }
        let bin = self.bin;
        for by in y0 / bin..=y1 / bin {
            let oy = y1.min((by + 1) * bin - 1) - y0.max(by * bin) + 1;
            for bx in x0 / bin..=x1 / bin {
                let ox = x1.min((bx + 1) * bin - 1) - x0.max(bx * bin) + 1;
                let b = (by * self.bw + bx) as usize;
                self.bin_d[b] += d * ox as f64 * oy as f64;
                self.mark_dirty(b);
            }
        }
    }

    /// Adds (sign 1) or removes (sign -1) machine [m]'s belt-access demand: spread evenly over the free band
    /// [PlaceTuning::access_range] tiles wide around its footprint, bin by bin.
    fn spread_access(&mut self, m: usize, sign: f64) {
        if self.access_need[m] == 0.0 {
            return;
        }
        let r = self.tun.access_range;
        let (x0, y0) = (0.max(self.px[m] - r), 0.max(self.py[m] - r));
        let x1 = (self.w - 1).min(self.px[m] + self.mw[m] - 1 + r);
        let y1 = (self.h - 1).min(self.py[m] + self.mh[m] - 1 + r);
        let (fx0, fy0) = (self.px[m], self.py[m]);
        let (fx1, fy1) = (self.px[m] + self.mw[m] - 1, self.py[m] + self.mh[m] - 1);
        let band = (x1 - x0 + 1) * (y1 - y0 + 1) - self.mw[m] * self.mh[m];
        if band <= 0 {
            return;
        }
        let d = self.access_need[m] / band as f64 * sign;
        fn overlap(a0: i32, a1: i32, b0: i32, b1: i32) -> i32 {
            0.max(a1.min(b1) - a0.max(b0) + 1)
        }
        let bin = self.bin;
        for by in y0 / bin..=y1 / bin {
            for bx in x0 / bin..=x1 / bin {
                let (bx0, by0) = (bx * bin, by * bin);
                let (bx1, by1) = (bx0 + bin - 1, by0 + bin - 1);
                let tiles = overlap(x0, x1, bx0, bx1) * overlap(y0, y1, by0, by1)
                    - overlap(fx0, fx1, bx0, bx1) * overlap(fy0, fy1, by0, by1);
                if tiles <= 0 {
                    continue;
                }
                let b = (by * self.bw + bx) as usize;
                self.bin_d[b] += d * tiles as f64;
                self.mark_dirty(b);
            }
        }
    }

    // ---------------- pins and DI ----------------
    fn free_slots(&self, m: usize) -> i32 {
        let mut f = 0;
        let r = Rect::new(self.px[m], self.py[m], self.mw[m], self.mh[m]);
        let ok = |x: i32, y: i32| self.in_box(x, y) && self.is_free((y * self.w + x) as usize);
        for i in r.x..=r.x2() {
            if ok(i, r.y - 1) && ok(i, r.y - 2) {
                f += 1;
            }
        }
        for i in r.y..=r.y2() {
            if ok(r.x2() + 1, i) && ok(r.x2() + 2, i) {
                f += 1;
            }
        }
        for i in r.x..=r.x2() {
            if ok(i, r.y2() + 1) && ok(i, r.y2() + 2) {
                f += 1;
            }
        }
        for i in r.y..=r.y2() {
            if ok(r.x - 1, i) && ok(r.x - 2, i) {
                f += 1;
            }
        }
        f
    }

    /// Belt inserter slots machine [m] needs: each terminal's k, scaled down by the share of its rate that fitting
    /// direct-insertion neighbours already cover (their inserters sit in the gap, not on free slots).
    fn slots_needed(&self, m: usize) -> i32 {
        if self.machine_pairs[m].is_empty() {
            return self.pin_need[m];
        }
        let terms = &self.plan.terminals;
        let mut need = 0;
        for &t in &self.machine_terms[m] {
            let term = &terms[t];
            let mut covered = 0.0;
            for &i in &self.machine_pairs[m] {
                if !self.di_fit[i] {
                    continue;
                }
                if self.di_ct[i] == t {
                    covered += terms[self.di_pt[i]].rate;
                }
                if self.di_pt[i] == t {
                    covered += terms[self.di_ct[i]].rate;
                }
            }
            let left = 0.0f64.max(1.0 - covered / term.rate);
            need += (term.k as f64 * left - 1e-9).ceil() as i32;
        }
        need
    }

    fn pin_penalty(&self, m: usize) -> f64 {
        let s = 0.max(self.slots_needed(m) + 1 - self.free_slots(m));
        (s * s) as f64
    }

    fn rect_of(&self, m: usize) -> Rect {
        Rect::new(self.px[m], self.py[m], self.mw[m], self.mh[m])
    }

    fn fits(&self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.rect_of(a), self.rect_of(b));
        let yo = ra.y.max(rb.y) <= ra.y2().min(rb.y2());
        let xo = ra.x.max(rb.x) <= ra.x2().min(rb.x2());
        let gx = (rb.x - ra.x2() - 1).max(ra.x - rb.x2() - 1);
        let gy = (rb.y - ra.y2() - 1).max(ra.y - rb.y2() - 1);
        let (ok5, ok6) = (self.ok5, self.ok6);
        (yo && ((gx == 1 && ok5) || (gx == 3 && ok6))) || (xo && ((gy == 1 && ok5) || (gy == 3 && ok6)))
    }

    /// Credit for net [n] when direct insertion covers its consumers: a consumer is covered when one of the net's
    /// producers fits next to it. All covered: the router builds no belt for it, so its whole wirelength term and
    /// [PlaceTuning::net_removal_bonus] come back. Partly covered: half of that times the squared covered share.
    fn net_removal_credit(&self, n: usize) -> f64 {
        let cs = &self.net_consumers[n];
        if cs.is_empty() || self.tun.net_removal == 0.0 {
            return 0.0;
        }
        let mut covered = 0;
        for c in cs {
            if let Some(ps) = self.consumer_pairs.get(c) {
                if ps.iter().any(|&i| self.di_fit[i]) {
                    covered += 1;
                }
            }
        }
        if covered == 0 {
            return 0.0;
        }
        let full = self.tun.alpha * self.net_weight[n] * self.net_hpwl[n] + self.tun.net_removal_bonus;
        if covered == cs.len() {
            return full;
        }
        let f = covered as f64 / cs.len() as f64;
        0.5 * f * f * full
    }

    /// Credit for a direct-insertion pair: 1 when the gap fits (I5/I6), otherwise a small share that fades over a
    /// few tiles, so the annealer feels which way to move. Only exact fits remove inserter slots.
    fn closeness(&self, a: usize, b: usize) -> f64 {
        if self.fits(a, b) {
            return 1.0;
        }
        let (ra, rb) = (self.rect_of(a), self.rect_of(b));
        let oy = ra.y2().min(rb.y2()) - ra.y.max(rb.y) + 1;
        let ox = ra.x2().min(rb.x2()) - ra.x.max(rb.x) + 1;
        let gx = (rb.x - ra.x2() - 1).max(ra.x - rb.x2() - 1);
        let gy = (rb.y - ra.y2() - 1).max(ra.y - rb.y2() - 1);
        let ok6 = self.ok6;
        let off = |g: i32| if ok6 { (g - 1).abs().min((g - 3).abs()) } else { (g - 1).abs() };
        // Distance in tiles from a fitting position: gap error plus missing overlap.
        let dh = off(gx) + 0.max(1 - oy);
        let dv = off(gy) + 0.max(1 - ox);
        let d = dh.min(dv);
        if d >= 4 {
            0.0
        } else {
            0.35 * (4 - d) as f64 / 4.0
        }
    }

    /// Machines whose pin count may change when the area around [m] changes, marked and listed.
    fn neighbours(&mut self, m: usize) {
        let w = self.w;
        for yy in self.py[m] - 4..self.py[m] + self.mh[m] + 4 {
            for xx in self.px[m] - 4..self.px[m] + self.mw[m] + 4 {
                if !self.in_box(xx, yy) {
                    continue;
                }
                let o = self.occ[(yy * w + xx) as usize];
                if o > 0 {
                    self.add_pin_machine((o - 1) as usize);
                }
            }
        }
    }

    fn add_pin_machine(&mut self, m: usize) {
        if self.pin_mark[m] != self.mark_gen {
            self.pin_mark[m] = self.mark_gen;
            self.pin_list.push(m);
        }
    }

    // ---------------- full and incremental evaluation ----------------
    /// Places every machine from scratch and recomputes all terms.
    pub fn set_all(&mut self, xs: &[i32], ys: &[i32], rs: &[i32]) {
        self.clear();
        for m in 0..self.n_m {
            self.place_one(m, xs[m], ys[m], rs[m]);
        }
        self.finish_placing();
    }

    /// Removes every machine (start of an initial placement).
    pub fn clear(&mut self) {
        self.dirty_gen = self.dirty_gen.wrapping_add(1);
        self.dirty_n = 0;
        for m in 0..self.n_m {
            if self.is_placed[m] {
                self.stamp(m, false);
                self.is_placed[m] = false;
            }
        }
        self.placed = false;
    }

    /// Stamps one machine during initial placement; costs are computed by [PlaceModel::finish_placing].
    pub fn place_one(&mut self, m: usize, x: i32, y: i32, r: i32) {
        self.px[m] = x;
        self.py[m] = y;
        self.rot[m] = r;
        self.stamp(m, true);
        self.is_placed[m] = true;
    }

    pub fn finish_placing(&mut self) {
        assert!(self.is_placed.iter().all(|&p| p), "not every machine is placed");
        self.placed = true;
        self.recompute_all();
    }

    pub fn recompute_all(&mut self) {
        self.bin_d.fill(0.0);
        self.wl = 0.0;
        for n in 0..self.n_nets {
            self.compute_net(n);
            self.wl += self.net_weight[n] * self.net_hpwl[n];
            self.spread(n, 1.0);
        }
        for m in 0..self.n_m {
            self.spread_access(m, 1.0);
        }
        self.cong = 0.0;
        self.fb = 0.0;
        for b in 0..self.bin_d.len() {
            self.bin_cong[b] = self.cong_of(b);
            self.cong += self.bin_cong[b];
            self.bin_fb[b] = self.bin_hist[b] * self.bin_d[b];
            self.fb += self.bin_fb[b];
        }
        self.di = 0.0;
        for i in 0..self.di_a.len() {
            self.di_fit[i] = self.fits(self.di_a[i], self.di_b[i]);
            self.di_score[i] = self.closeness(self.di_a[i], self.di_b[i]);
            self.di += self.di_gain[i] * self.di_score[i];
        }
        self.elim = 0.0;
        for n in 0..self.n_nets {
            self.net_credit[n] = self.net_removal_credit(n);
            self.elim += self.net_credit[n];
        }
        self.pin = 0.0;
        for m in 0..self.n_m {
            self.pin_pen[m] = self.pin_penalty(m);
            self.pin += self.pin_pen[m];
        }
        self.bcn = 0.0;
        for m in 0..self.n_m {
            self.beacon_pen[m] = self.beacon_penalty(m);
            self.bcn += self.beacon_pen[m];
        }
    }

    fn cong_of(&self, b: usize) -> f64 {
        let o = self.bin_d[b] - self.bin_s[b] as f64;
        if o > 0.0 {
            o * o
        } else {
            0.0
        }
    }

    /// Moves [ms] to the new positions (assumed legal) and updates every term incrementally.
    pub fn move_to(&mut self, ms: &[usize], nx: &[i32], ny: &[i32], nr: &[i32]) {
        self.dirty_gen = self.dirty_gen.wrapping_add(1);
        self.dirty_n = 0;
        self.mark_gen = self.mark_gen.wrapping_add(1);
        if self.mark_gen == 0 {
            // Wrapped: old marks could look current.
            self.net_mark.fill(0);
            self.pin_mark.fill(0);
            self.pair_mark.fill(0);
            self.mark_gen = 1;
        }
        let gen = self.mark_gen;
        // Nets of the moving machines, in order (a LinkedHashSet in the Kotlin version).
        let mut touched = std::mem::take(&mut self.touched);
        touched.clear();
        for &m in ms {
            for &n in &self.machine_nets[m] {
                if self.net_mark[n] != gen {
                    self.net_mark[n] = gen;
                    touched.push(n);
                }
            }
        }
        // Machines whose pins to recount (summed in any order: the penalties are whole numbers).
        self.pin_list.clear();
        for &m in ms {
            self.neighbours(m);
        }

        for &n in &touched {
            self.wl -= self.net_weight[n] * self.net_hpwl[n];
            self.spread(n, -1.0);
        }
        for &m in ms {
            self.spread_access(m, -1.0);
        }
        for &m in ms {
            self.stamp(m, false);
        }
        for i in 0..ms.len() {
            self.px[ms[i]] = nx[i];
            self.py[ms[i]] = ny[i];
            self.rot[ms[i]] = nr[i];
        }
        for &m in ms {
            self.stamp(m, true);
        }
        for &m in ms {
            self.spread_access(m, 1.0);
        }
        for &n in &touched {
            self.compute_net(n);
            self.wl += self.net_weight[n] * self.net_hpwl[n];
            self.spread(n, 1.0);
        }

        for i in 0..self.dirty_n {
            let b = self.dirty_list[i];
            self.cong -= self.bin_cong[b];
            self.bin_cong[b] = self.cong_of(b);
            self.cong += self.bin_cong[b];
            self.fb -= self.bin_fb[b];
            self.bin_fb[b] = self.bin_hist[b] * self.bin_d[b];
            self.fb += self.bin_fb[b];
        }
        for &m in ms {
            self.neighbours(m);
        }

        // Pairs of the moving machines and the nets whose credit may change, both Java hash sets.
        let mut pairs = std::mem::take(&mut self.pair_list);
        pairs.clear();
        for &m in ms {
            for &i in &self.machine_pairs[m] {
                if self.pair_mark[i] != gen {
                    self.pair_mark[i] = gen;
                    pairs.push(i as i32);
                }
            }
        }
        java_int_set_order(&mut pairs, 0);
        let mut credit = std::mem::take(&mut self.credit_list);
        credit.clear();
        credit.extend(touched.iter().map(|&n| n as i32));
        let credit_cap = collection_capacity(touched.len());
        for &i in &pairs {
            let i = i as usize;
            let f = self.fits(self.di_a[i], self.di_b[i]);
            if f != self.di_fit[i] {
                self.di_fit[i] = f;
                self.add_pin_machine(self.di_a[i]);
                self.add_pin_machine(self.di_b[i]);
                let pn = self.pair_net[i];
                if pn >= 0 && self.net_mark[pn as usize] != gen {
                    self.net_mark[pn as usize] = gen;
                    credit.push(pn);
                }
            }
            let c = self.closeness(self.di_a[i], self.di_b[i]);
            if c != self.di_score[i] {
                self.di += self.di_gain[i] * (c - self.di_score[i]);
                self.di_score[i] = c;
            }
        }
        java_int_set_order(&mut credit, credit_cap);
        for &n in &credit {
            let n = n as usize;
            self.elim -= self.net_credit[n];
            self.net_credit[n] = self.net_removal_credit(n);
            self.elim += self.net_credit[n];
        }
        let pins = std::mem::take(&mut self.pin_list);
        for &m in &pins {
            self.pin -= self.pin_pen[m];
            self.pin_pen[m] = self.pin_penalty(m);
            self.pin += self.pin_pen[m];
        }
        self.pin_list = pins;
        for &m in ms {
            self.bcn -= self.beacon_pen[m];
            self.beacon_pen[m] = self.beacon_penalty(m);
            self.bcn += self.beacon_pen[m];
        }
        self.touched = touched;
        self.pair_list = pairs;
        self.credit_list = credit;
    }

    /// Routing feedback: the router's history per tile, summed per bin.
    pub fn set_history(&mut self, history: &JMap<Tile, f64>, weight: f64) {
        self.bin_hist.fill(0.0);
        for (t, v) in history.iter() {
            if self.in_box(t.x, t.y) {
                let b = self.bin_of(t.x, t.y);
                self.bin_hist[b] += *v;
            }
        }
        self.beta2 = weight;
        self.recompute_all();
    }

    pub fn placement(&self) -> Placement {
        Placement {
            w: self.w,
            h: self.h,
            machines: (0..self.n_m)
                .map(|m| PlacedMachine {
                    id: m as i32,
                    x: self.px[m],
                    y: self.py[m],
                    rot: Dir::from_ordinal((self.rot[m] % 4) as usize),
                    mirror: self.rot[m] >= 4,
                })
                .collect(),
        }
    }

    pub fn di_pairs_fitting(&self) -> Vec<(usize, usize)> {
        (0..self.di_a.len()).filter(|&i| self.di_fit[i]).map(|i| (self.di_a[i], self.di_b[i])).collect()
    }

    /// Number of producer-consumer pairs that may use direct insertion; pair [i] is machines
    /// [PlaceModel::di_producer] and [PlaceModel::di_consumer].
    pub fn di_pair_count(&self) -> usize {
        self.di_a.len()
    }
    pub fn di_producer(&self, i: usize) -> usize {
        self.di_a[i]
    }
    pub fn di_consumer(&self, i: usize) -> usize {
        self.di_b[i]
    }
    pub fn di_fits(&self, i: usize) -> bool {
        self.di_fit[i]
    }
    /// Whether long-handed direct insertion (a 3-tile gap) is on.
    pub fn di_long(&self) -> bool {
        self.ok6 && self.long_handed
    }

    pub fn net_count(&self) -> usize {
        self.n_nets
    }
}

/// Where port [pid] may be in a [w] x [h] box.
fn port_geom(plan: &ProductionPlan, pid: usize, w: i32, h: i32) -> PortGeom {
    let mut fixed = vec![];
    let mut segs = vec![];
    fn edge(segs: &mut Vec<[i32; 4]>, e: &str, from: Option<i32>, to: Option<i32>, w: i32, h: i32) {
        let lo = 0.max(from.unwrap_or(0));
        match e {
            "north" => segs.push([lo, 0, (w - 1).min(to.unwrap_or(w - 1)), 0]),
            "south" => segs.push([lo, h - 1, (w - 1).min(to.unwrap_or(w - 1)), h - 1]),
            "west" => segs.push([0, lo, 0, (h - 1).min(to.unwrap_or(h - 1))]),
            "east" => segs.push([w - 1, lo, w - 1, (h - 1).min(to.unwrap_or(h - 1))]),
            "any" => {
                for s in ["north", "east", "south", "west"] {
                    edge(segs, s, None, None, w, h);
                }
            }
            _ => {}
        }
    }
    for s in &plan.ports[pid].specs {
        match &s.edge {
            Some(e) => edge(&mut segs, e, s.from, s.to, w, h),
            None => fixed.push(Tile::new(s.x.unwrap(), s.y.unwrap())),
        }
    }
    // A range that starts past the box's side (a fixed port row 12 in a box 11 high) gives no tiles. (The Kotlin
    // version kept the empty segment and failed in coerceIn, ending the whole search.)
    segs.retain(|s| s[0] <= s[2] && s[1] <= s[3]);
    PortGeom { fixed, segments: segs }
}
