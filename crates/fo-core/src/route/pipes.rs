//! Port of src/main/kotlin/route/Pipes.kt: pipe routing for fluid nets, inside [PathFinder]'s negotiation (shared
//! tile occupancy, history and present cost). Each fluid net is a tree grown from its source (a port, or a producer's
//! output connection) to every machine connection that uses the fluid: A* from all tiles of the tree to the nearest
//! unconnected terminal. Pipes join every adjacent pipe, so a pipe next to another fluid's pipe is a priced conflict;
//! pipe-to-ground pairs join only along their axis and pass under anything.
//!
//! The router lives in the path finder ([PathFinder::with_pipes] takes it out while it runs) and works on the path
//! finder's occupancy, history and A* arrays, which every call gets as `pf`.

use crate::config::RouteTuning;
use crate::data::game_constants::{Flow, PIPE, PIPE_TO_GROUND, PIPE_TO_GROUND_GAP};
use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use crate::place::port_candidates;
use crate::plan::Role;
use crate::route::path_finder::PathFinder;
use crate::util::jhash::JMap;
use crate::validate::{OutputSpec, SourceSpec};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;

/// A fluid net: terminal tile groups (reaching any tile of a group connects it) and optional port tiles.
struct FNet {
    idx: usize,
    plan_id: i32,
    fluid: String,
    groups: Vec<Vec<i32>>,
    port_tiles: Vec<i32>,
    port_out: Vec<i32>,
    hpwl: i32,
    source_rate: f64,
    /// Output port tiles (surplus leaves the block here), reached last; empty without an output.
    out_tiles: Vec<i32>,
    out_rate: f64,
    /// Plan ports of the source and the output (-1: none).
    src_port: i32,
    out_port: i32,
}

/// A fluid net's route.
#[derive(Clone, Debug)]
pub(crate) struct PRouted {
    pipes: Vec<i32>,
    /// tile * 4 + open-side dir
    ptgs: Vec<i32>,
    chans: Vec<i32>,
    source_tile: i32,
    out_tile: i32,
    ok: bool,
}

impl PRouted {
    fn new() -> Self {
        PRouted { pipes: vec![], ptgs: vec![], chans: vec![], source_tile: -1, out_tile: -1, ok: false }
    }
}

pub(crate) struct PipeRouter {
    n: i32,
    tun: RouteTuning,
    nets: Vec<FNet>,
    routed: Vec<Option<Rc<PRouted>>>,
    /// -1: any fluid; -2: no pipe; n >= 0: only fluid net n (its machine connection tile or fixed port).
    conn_net: Vec<i32>,
    /// On a machine's connection tile: the direction into the machine (a pipe-to-ground there opening that way joins it).
    conn_into: Vec<i32>,
    pipe_count: Vec<i32>,
    pipe_owner: Vec<i32>,
    /// Joinable pipe ends of other nets next to each tile.
    pipe_nbr: Vec<i32>,
    /// Open side of a pipe-to-ground end on the tile, or -1 for a plain pipe.
    ptg_open: Vec<i32>,
    occ_p_chan: Vec<i32>,
    hist_p_chan: Vec<f32>,
    own_stamp: Vec<i32>,
    stamp: i32,
    max_j: i32,
    /// Port entry tiles just outside the box: a search starting there takes one step inward (direction), else -1.
    entry_in: Vec<i32>,
    /// States the current leg may not use (they made an earlier attempt cross itself).
    banned: HashSet<i32>,
    /// Connection tiles a fluid net could not reach in its last try (for the conflicts and renders).
    unreached: JMap<i32, Vec<Tile>>,
}

#[inline]
fn st(t: i32, k: i32) -> i32 {
    t * 5 + k
}

impl PipeRouter {
    pub(crate) fn new(pf: &PathFinder) -> PipeRouter {
        let n = pf.n;
        let nu = n as usize;
        let dims = &pf.dims;
        let plan = pf.plan;
        let placement = pf.p.placement;
        let g = &pf.g;
        let mut conn_net = vec![-1; nu];
        let mut conn_into = vec![-1; nu];
        let fluid_nets: Vec<&crate::plan::Net> = plan.nets.iter().filter(|x| x.fluid).collect();
        let mut net_of_fluid: HashMap<&str, i32> = HashMap::new();
        for (i, x) in fluid_nets.iter().enumerate() {
            net_of_fluid.insert(&x.item, i as i32);
        }
        // Connection tiles: the right fluid only; unused ones and fluids nobody routes take no pipe at all.
        for m in &placement.machines {
            for c in placement.connections(g, plan, m) {
                if !dims.in_full(c.tile.x, c.tile.y) {
                    continue;
                }
                let i = dims.idx(c.tile.x, c.tile.y) as usize;
                conn_net[i] = c.fluid.as_ref().and_then(|f| net_of_fluid.get(f.as_str()).copied()).unwrap_or(-2);
                conn_into[i] = c.side.opposite().ordinal() as i32;
            }
        }
        let tidx = |t: Tile| dims.idx(t.x, t.y);
        let mut nets = Vec::new();
        for (idx, net) in fluid_nets.iter().enumerate() {
            let ts: Vec<&crate::plan::Terminal> = plan.net_terminals(net).collect();
            // A producer joins through its output connections of the fluid, a consumer through its inputs: a machine
            // that takes and gives the same fluid (a catalyst: Py's formamide returns its methanol) needs both piped.
            let mut groups: Vec<Vec<i32>> = ts
                .iter()
                .filter(|t| t.machine.is_some())
                .map(|t| {
                    let pm = placement.machines.iter().find(|m| Some(m.id) == t.machine).expect("placed machine");
                    let flow = if t.role == Role::Producer { Flow::Output } else { Flow::Input };
                    let cs: Vec<_> = placement
                        .connections(g, plan, pm)
                        .into_iter()
                        .filter(|c| c.fluid.as_deref() == Some(net.item.as_str()))
                        .collect();
                    let of_flow: Vec<_> = cs.iter().filter(|c| c.flow == flow).collect();
                    let chosen: Vec<_> = if of_flow.is_empty() { cs.iter().collect() } else { of_flow };
                    chosen.iter().map(|c| tidx(c.tile)).collect::<Vec<i32>>()
                })
                .filter(|g| !g.is_empty())
                .collect();
            // Several ports (a fluid's pipe tree between the blocks of a factory): the first source is the root, an
            // output on an edge is reached last, and every other port is a terminal the tree must reach like a
            // machine connection.
            let src_ts: Vec<&&crate::plan::Terminal> = ts.iter().filter(|t| t.role == Role::Source).collect();
            let out_ts: Vec<&&crate::plan::Terminal> = ts.iter().filter(|t| t.role == Role::Output).collect();
            let source = src_ts.first().copied();
            let output = out_ts
                .iter()
                .copied()
                .find(|t| plan.ports[t.port.unwrap() as usize].specs.iter().any(|s| s.edge.is_some()))
                .or(out_ts.first().copied());
            let others: Vec<&&crate::plan::Terminal> = src_ts
                .iter()
                .skip(1)
                .copied()
                .chain(out_ts.iter().copied().filter(|t| !output.is_some_and(|o| std::ptr::eq(*o, **t))))
                .collect();
            for t in others {
                let tiles: Vec<i32> = port_candidates(&plan.ports[t.port.unwrap() as usize].specs, pf.w, pf.h, false)
                    .into_iter()
                    .map(|c| c.0)
                    .filter(|c| dims.in_full(c.x, c.y))
                    .map(tidx)
                    .collect();
                for &x in &tiles {
                    conn_net[x as usize] = idx as i32;
                }
                // A port with no tile on the grid cannot be reached: an empty group keeps the net from routing.
                groups.push(tiles);
            }
            let (mut port_tiles, mut port_out) = (vec![], vec![]);
            if let Some(source) = source {
                let cands: Vec<(Tile, Option<Dir>)> =
                    port_candidates(&plan.ports[source.port.unwrap() as usize].specs, pf.w, pf.h, false)
                        .into_iter()
                        .filter(|(t, _)| {
                            dims.in_full(t.x, t.y)
                                && (dims.in_box(t.x, t.y) || (t.x >= -1 && t.y >= -1 && t.x <= pf.w && t.y <= pf.h))
                        })
                        .collect();
                port_tiles = cands.iter().map(|c| tidx(c.0)).collect();
                port_out = cands.iter().map(|c| c.1.map(|d| d.ordinal() as i32).unwrap_or(-1)).collect();
                for (t, out) in &cands {
                    if out.is_none() {
                        conn_net[tidx(*t) as usize] = idx as i32;
                    }
                }
            }
            let mut out_tiles = vec![];
            if let Some(output) = output {
                let cands: Vec<(Tile, Option<Dir>)> =
                    port_candidates(&plan.ports[output.port.unwrap() as usize].specs, pf.w, pf.h, false)
                        .into_iter()
                        .filter(|(t, _)| dims.in_box(t.x, t.y))
                        .collect();
                out_tiles = cands.iter().map(|c| tidx(c.0)).collect();
                for (t, out) in &cands {
                    if out.is_none() {
                        conn_net[tidx(*t) as usize] = idx as i32;
                    }
                }
            }
            // (Kotlin took each group's first tile and failed on an empty group; an empty one is left out here.)
            let pts: Vec<Tile> = groups
                .iter()
                .filter_map(|g| g.first())
                .chain(port_tiles.first())
                .chain(out_tiles.first())
                .map(|&t| dims.tile(t))
                .collect();
            let hpwl = if pts.is_empty() {
                0
            } else {
                (pts.iter().map(|t| t.x).max().unwrap() - pts.iter().map(|t| t.x).min().unwrap())
                    + (pts.iter().map(|t| t.y).max().unwrap() - pts.iter().map(|t| t.y).min().unwrap())
            };
            nets.push(FNet {
                idx,
                plan_id: net.id,
                fluid: net.item.clone(),
                groups,
                port_tiles,
                port_out,
                hpwl,
                source_rate: source.map(|s| s.rate).unwrap_or(0.0),
                out_tiles,
                out_rate: output.map(|o| o.rate).unwrap_or(0.0),
                src_port: source.and_then(|s| s.port).unwrap_or(-1),
                out_port: output.and_then(|o| o.port).unwrap_or(-1),
            });
        }
        let count = nets.len();
        PipeRouter {
            n,
            tun: pf.tun.clone(),
            nets,
            routed: vec![None; count],
            conn_net,
            conn_into,
            pipe_count: vec![0; nu],
            pipe_owner: vec![-1; nu],
            pipe_nbr: vec![0; nu],
            ptg_open: vec![-1; nu],
            occ_p_chan: vec![0; 2 * nu],
            hist_p_chan: vec![0.0; 2 * nu],
            own_stamp: vec![0; nu],
            stamp: 0,
            max_j: PIPE_TO_GROUND_GAP + 1,
            entry_in: vec![-1; nu],
            banned: HashSet::new(),
            unreached: JMap::new(),
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.nets.len()
    }

    #[inline]
    fn in_n(&self, u: i32) -> bool {
        u >= 0 && u < self.n
    }

    // ---- placeability and costs ----
    fn pipe_ok(&self, pf: &PathFinder, q: i32, n: usize) -> bool {
        if q < 0 || q >= self.n || self.own_stamp[q as usize] == self.stamp {
            return false;
        }
        let c = self.conn_net[q as usize];
        if c == n as i32 {
            return true;
        }
        c == -1 && pf.allow_net[q as usize] == -1 && !pf.pipe_blocked[q as usize]
    }

    fn pipe_cost(&self, pf: &PathFinder, q: i32, joins: bool) -> f32 {
        let qu = q as usize;
        (self.tun.belt_base as f32 + pf.hist[qu])
            * (1.0f32 + pf.p_fac * (pf.occ_tile[qu] + if joins { self.pipe_nbr[qu] } else { 0 }) as f32)
            + (if pf.pin_count[qu] > 0 { self.tun.pin_reservation as f32 } else { 0.0f32 })
            + pf.bias[qu]
    }

    fn chan_cost(&self, pf: &PathFinder, c: i32) -> f32 {
        let h = self.hist_p_chan[c as usize];
        h + (1.0f32 + h) * pf.p_fac * self.occ_p_chan[c as usize] as f32
    }

    // ---- commit / rip-up ----
    fn add_pipe(&mut self, pf: &mut PathFinder, r: &mut PRouted, t: i32, n: usize) {
        r.pipes.push(t);
        let tu = t as usize;
        pf.occ_tile[tu] += 1;
        self.pipe_count[tu] += 1;
        self.pipe_owner[tu] = n as i32;
        self.own_stamp[tu] = self.stamp;
        for d in 0..4 {
            let u = t + pf.d_idx[d];
            if self.in_n(u) {
                self.pipe_nbr[u as usize] += 1;
            }
        }
    }

    fn add_ptg(&mut self, pf: &mut PathFinder, r: &mut PRouted, t: i32, open: i32, n: usize) {
        r.ptgs.push(t * 4 + open);
        let tu = t as usize;
        pf.occ_tile[tu] += 1;
        self.pipe_count[tu] += 1;
        self.pipe_owner[tu] = n as i32;
        self.own_stamp[tu] = self.stamp;
        self.ptg_open[tu] = open;
        let u = t + pf.d_idx[open as usize];
        if self.in_n(u) {
            self.pipe_nbr[u as usize] += 1;
        }
    }

    /// Takes route [r]'s pipes off the grid.
    fn release(&mut self, pf: &mut PathFinder, r: &PRouted) {
        for &t in &r.pipes {
            let tu = t as usize;
            pf.occ_tile[tu] -= 1;
            self.pipe_count[tu] -= 1;
            for d in 0..4 {
                let u = t + pf.d_idx[d];
                if self.in_n(u) {
                    self.pipe_nbr[u as usize] -= 1;
                }
            }
        }
        for &e in &r.ptgs {
            let t = e >> 2;
            let tu = t as usize;
            pf.occ_tile[tu] -= 1;
            self.pipe_count[tu] -= 1;
            self.ptg_open[tu] = -1;
            let u = t + pf.d_idx[(e & 3) as usize];
            if self.in_n(u) {
                self.pipe_nbr[u as usize] -= 1;
            }
        }
        for &c in &r.chans {
            self.occ_p_chan[c as usize] -= 1;
        }
    }

    pub(crate) fn rip_up(&mut self, pf: &mut PathFinder, i: usize) {
        let Some(r) = self.routed[i].take() else { return };
        self.release(pf, &r);
    }

    /// Net [i]'s current route, for putting it back with [restore].
    pub(crate) fn saved(&self, i: usize) -> Option<Rc<PRouted>> {
        self.routed[i].clone()
    }

    /// Every net's current route.
    pub(crate) fn saved_all(&self) -> Vec<Option<Rc<PRouted>>> {
        self.routed.clone()
    }

    /// Puts a route returned by [saved] back after the net was ripped up.
    pub(crate) fn restore(&mut self, pf: &mut PathFinder, i: usize, saved: Option<Rc<PRouted>>) {
        let Some(r) = saved else { return };
        for &t in &r.pipes {
            let tu = t as usize;
            pf.occ_tile[tu] += 1;
            self.pipe_count[tu] += 1;
            self.pipe_owner[tu] = i as i32;
            for d in 0..4 {
                let u = t + pf.d_idx[d];
                if self.in_n(u) {
                    self.pipe_nbr[u as usize] += 1;
                }
            }
        }
        for &e in &r.ptgs {
            let t = e >> 2;
            let tu = t as usize;
            pf.occ_tile[tu] += 1;
            self.pipe_count[tu] += 1;
            self.pipe_owner[tu] = i as i32;
            self.ptg_open[tu] = e & 3;
            let u = t + pf.d_idx[(e & 3) as usize];
            if self.in_n(u) {
                self.pipe_nbr[u as usize] += 1;
            }
        }
        for &c in &r.chans {
            self.occ_p_chan[c as usize] += 1;
        }
        self.routed[i] = Some(r);
    }

    // ---- A* over (tile, k): k = 0 a pipe, k = 1..4 a pipe-to-ground exit whose open side is direction k - 1 ----
    /// Grows net [ni] from [sources] (pipe tiles, cost 0 or given) to the nearest tile in [goal]; returns the end state
    /// or -1.
    fn search(&mut self, pf: &mut PathFinder, ni: usize, sources: &[(i32, f32)], goal: &[i32]) -> i32 {
        let n = self.n;
        pf.gen += 1;
        pf.heap.clear();
        pf.goal_gen += 1;
        for &t in goal {
            pf.goal_stamp[t as usize] = pf.goal_gen;
        }
        pf.distance_transform();
        let hw = pf.h_weight
            * 1.0f32.min((2.0f32 * self.tun.belt_base as f32 + self.tun.ug_penalty as f32) / (self.max_j + 1) as f32);
        for &(t, g) in sources {
            let s = st(t, 0) as usize;
            pf.seen_gen[s] = pf.gen;
            pf.g_arr[s] = g;
            pf.par[s] = -1;
            let key = g + hw * pf.h(t) as f32;
            pf.heap.push(key, s as i32);
        }
        let mut budget = self.tun.max_expansions;
        let b2 = pf.config.trick("B2");
        while !pf.heap.is_empty() {
            let s = pf.heap.pop();
            let su = s as usize;
            if pf.closed_gen[su] == pf.gen {
                continue;
            }
            pf.closed_gen[su] = pf.gen;
            budget -= 1;
            if budget < 0 {
                return -1;
            }
            pf.expansions += 1;
            let t = s / 5;
            let k = s % 5;
            let g_s = pf.g_arr[su];
            // A connection reached as a pipe, or by a pipe-to-ground coming up on it facing the machine (see below).
            if (k == 0 || self.conn_into[t as usize] == k - 1)
                && pf.goal_stamp[t as usize] == pf.goal_gen
                && pf.par[su] != -1
            {
                return s;
            }
            let dirs = if k != 0 {
                (k - 1)..=(k - 1)
            } else if pf.par[su] == -1 && self.entry_in[t as usize] >= 0 {
                self.entry_in[t as usize]..=self.entry_in[t as usize]
            } else {
                0..=3
            };
            for d in dirs {
                let du = d as usize;
                let q = t + pf.d_idx[du];
                if !self.pipe_ok(pf, q, ni) {
                    continue;
                }
                let c = g_s + self.pipe_cost(pf, q, true);
                self.relax(pf, st(q, 0), s, c, hw);
                // Pipe-to-ground: entrance on q (open towards t), exit j tiles on (open away), continue past it.
                // Neither end may sit on a machine's connection tile: it joins only through its open side.
                if !b2 || self.conn_net[q as usize] >= 0 {
                    continue;
                }
                let axis = if d == 1 || d == 3 { 0 } else { 1 };
                let mut chan_acc = self.chan_cost(pf, axis * n + q);
                let (qx, qy) = (pf.dims.x(q), pf.dims.y(q));
                for j in 1..=self.max_j {
                    if !pf.dims.in_full(qx + pf.d_x[du] * j, qy + pf.d_y[du] * j) {
                        break;
                    }
                    let e = q + pf.d_idx[du] * j;
                    // Not under a block of a factory: its own pipe-to-ground on this line would pair with ours.
                    if pf.no_tunnel[e as usize] {
                        break;
                    }
                    chan_acc += self.chan_cost(pf, axis * n + e);
                    // An exit may come up on a connection tile it is going to, facing into the machine: it joins only the
                    // machine there, not a pipe of another fluid on the next connection (Py's methanol reactor makes
                    // z3-reagent from carbon sulfide and methanol taken on neighbouring tiles).
                    let eu = e as usize;
                    let into =
                        self.conn_net[eu] == ni as i32 && self.conn_into[eu] == d && pf.goal_stamp[eu] == pf.goal_gen;
                    if !self.pipe_ok(pf, e, ni) || (self.conn_net[eu] >= 0 && !into) {
                        continue;
                    }
                    let cost = g_s
                        + self.pipe_cost(pf, q, false)
                        + self.pipe_cost(pf, e, false)
                        + (self.tun.ug_penalty + self.tun.ug_penalty_per_tile * j as f64) as f32
                        + chan_acc;
                    self.relax(pf, st(e, d + 1), s, cost, hw);
                }
            }
        }
        -1
    }

    fn relax(&self, pf: &mut PathFinder, ns: i32, from: i32, g: f32, hw: f32) {
        let nu = ns as usize;
        if pf.closed_gen[nu] == pf.gen || self.banned.contains(&ns) {
            return;
        }
        if pf.seen_gen[nu] == pf.gen && g >= pf.g_arr[nu] {
            return;
        }
        pf.seen_gen[nu] = pf.gen;
        pf.g_arr[nu] = g;
        pf.par[nu] = from;
        let key = g + hw * pf.h(ns / 5) as f32;
        pf.heap.push(key, ns);
    }

    fn path_of(pf: &PathFinder, s: i32) -> Vec<i32> {
        let mut states = Vec::new();
        let mut c = s;
        while c != -1 {
            states.push(c);
            c = pf.par[c as usize];
        }
        states.reverse();
        states
    }

    /// The first state of the path ending in [s] that lands on a tile the path already uses, or -1.
    fn crossing(&self, pf: &PathFinder, s: i32) -> i32 {
        let states = Self::path_of(pf, s);
        let mut tiles: HashSet<i32> = HashSet::new();
        for (i, &stt) in states.iter().enumerate() {
            let t = stt / 5;
            // Starts on the tree (or is the first tile).
            if i == 0 && self.own_stamp[t as usize] == self.stamp {
                continue;
            }
            // A port entry outside the box: nothing goes there.
            if i == 0 && self.entry_in[t as usize] >= 0 {
                tiles.insert(t);
                continue;
            }
            if stt % 5 != 0 {
                let ent = (states[i - 1] / 5) + pf.d_idx[((stt % 5) - 1) as usize];
                if !tiles.insert(ent) {
                    return stt;
                }
            }
            if !tiles.insert(t) {
                return stt;
            }
        }
        -1
    }

    /// A* with lazy repair: a path that crosses itself bans the state where it does and searches again.
    fn leg(&mut self, pf: &mut PathFinder, ni: usize, sources: &[(i32, f32)], goal: &[i32]) -> i32 {
        self.banned.clear();
        for _ in 0..self.tun.repair_restarts + 1 {
            let s = self.search(pf, ni, sources, goal);
            if s < 0 {
                return -1;
            }
            let bad = self.crossing(pf, s);
            if bad < 0 {
                return s;
            }
            self.banned.insert(bad);
        }
        -2
    }

    /// Commits the path ending in [s] (checked by [leg] not to cross itself).
    fn commit(&mut self, pf: &mut PathFinder, ni: usize, r: &mut PRouted, s: i32) {
        let n = self.n;
        let states = Self::path_of(pf, s);
        for (i, &stt) in states.iter().enumerate() {
            let t = stt / 5;
            let k = stt % 5;
            if i == 0 && (self.own_stamp[t as usize] == self.stamp || self.entry_in[t as usize] >= 0) {
                continue;
            }
            if k == 0 {
                self.add_pipe(pf, r, t, ni);
            } else {
                let d = k - 1;
                let ent = (states[i - 1] / 5) + pf.d_idx[d as usize];
                self.add_ptg(pf, r, ent, (d + 2) % 4, ni);
                self.add_ptg(pf, r, t, d, ni);
                let axis = if d == 1 || d == 3 { 0 } else { 1 };
                let mut x = ent;
                loop {
                    let ci = axis * n + x;
                    self.occ_p_chan[ci as usize] += 1;
                    r.chans.push(ci);
                    if x == t {
                        break;
                    }
                    x += pf.d_idx[d as usize];
                }
            }
        }
    }

    /// Why [group] of net [n] cannot be reached, for the log: its first tile, the pocket of pipe-placeable tiles around
    /// it (up to 400; pipe-to-ground aside), and what stands on each side of that tile.
    fn pocket(&self, pf: &PathFinder, group: &[i32], n: usize) -> String {
        if group.is_empty() {
            return "an empty group (a port with no tile on the grid)".to_string();
        }
        let open = |q: i32| {
            self.in_n(q)
                && (self.conn_net[q as usize] == n as i32
                    || (self.conn_net[q as usize] == -1 && pf.allow_net[q as usize] == -1))
        };
        let mut seen: HashSet<i32> = HashSet::new();
        let mut q: VecDeque<i32> = VecDeque::new();
        for &t in group {
            if seen.insert(t) {
                q.push_back(t);
            }
        }
        while !q.is_empty() && seen.len() < 400 {
            let t = q.pop_front().unwrap();
            for d in 0..4 {
                let u = t + pf.d_idx[d];
                if open(u) && seen.insert(u) {
                    q.push_back(u);
                }
            }
        }
        let t0 = group[0];
        let sides: Vec<String> = (0..4)
            .map(|d| {
                let u = t0 + pf.d_idx[d];
                let what = if !self.in_n(u) || !pf.dims.in_full(pf.dims.x(t0) + pf.d_x[d], pf.dims.y(t0) + pf.d_y[d]) {
                    "off".to_string()
                } else if self.conn_net[u as usize] == n as i32 {
                    "own".to_string()
                } else if self.conn_net[u as usize] >= 0 {
                    format!(
                        "conn({})",
                        self.nets.get(self.conn_net[u as usize] as usize).map(|x| x.fluid.as_str()).unwrap_or("null")
                    )
                } else if self.conn_net[u as usize] == -2 {
                    "machine-conn".to_string()
                } else if pf.allow_net[u as usize] == -2 {
                    "wall".to_string()
                } else if pf.allow_net[u as usize] >= 0 {
                    "port".to_string()
                } else {
                    "free".to_string()
                };
                format!("{}:{}", &"NESW"[d..d + 1], what)
            })
            .collect();
        format!(
            "{} ({} tiles, pocket {}; {})",
            pf.dims.tile(t0),
            group.len(),
            if seen.len() >= 400 { "400+".to_string() } else { seen.len().to_string() },
            sides.join(" ")
        )
    }

    fn fail(&mut self, pf: &mut PathFinder, i: usize, r: &PRouted, why: String) -> bool {
        pf.log.push(format!("fluid {}: {}", self.nets[i].fluid, why));
        self.release(pf, r);
        self.routed[i] = None;
        false
    }

    fn first_tiles(&self, pf: &PathFinder, groups: &[Vec<i32>]) -> Vec<Tile> {
        groups.iter().filter_map(|g| g.first()).map(|&t| pf.dims.tile(t)).collect()
    }

    /// Routes one fluid net as a tree; on failure rips it up and returns false.
    pub(crate) fn route(&mut self, pf: &mut PathFinder, i: usize) -> bool {
        self.stamp += 1;
        let mut r = PRouted::new();
        let mut left: Vec<Vec<i32>> = self.nets[i].groups.clone();
        let port_tiles = self.nets[i].port_tiles.clone();
        let port_out = self.nets[i].port_out.clone();
        let out_tiles = self.nets[i].out_tiles.clone();
        let flat = |left: &[Vec<i32>]| -> Vec<i32> { left.iter().flatten().copied().collect() };
        // First leg: from the port (any candidate tile) or from the first terminal. A net with no machines (a pipe
        // between blocks of a factory) runs from its port straight to its output.
        if !port_tiles.is_empty() {
            if left.is_empty() && out_tiles.is_empty() {
                return self.fail(pf, i, &r, "no consumers".to_string());
            }
            // An edge port tile is entered from just outside the box, heading in, so it can hold a pipe or a
            // pipe-to-ground open to the outside: that joins nothing beside it, so ports of other fluids may touch.
            let mut entries: Vec<i32> = Vec::new();
            let mut starts: Vec<(i32, f32)> = Vec::new();
            for (k, &t) in port_tiles.iter().enumerate() {
                let o = port_out[k];
                let (ox, oy) = if o >= 0 { (pf.d_x[o as usize], pf.d_y[o as usize]) } else { (0, 0) };
                let (x, y) = (pf.dims.x(t) + ox, pf.dims.y(t) + oy);
                if o >= 0 && pf.dims.in_full(x, y) && !pf.dims.in_box(x, y) {
                    let q = pf.dims.idx(x, y);
                    self.entry_in[q as usize] = (o + 2) % 4;
                    entries.push(q);
                    starts.push((q, 0.0));
                } else if self.pipe_ok(pf, t, i) {
                    starts.push((t, self.pipe_cost(pf, t, true)));
                }
            }
            let goal: Vec<i32> = if left.is_empty() {
                out_tiles.iter().copied().filter(|&t| self.pipe_ok(pf, t, i)).collect()
            } else {
                flat(&left)
            };
            let s = self.leg(pf, i, &starts, &goal);
            if s >= 0 {
                self.commit(pf, i, &mut r, s);
                let mut c = s;
                while pf.par[c as usize] != -1 {
                    c = pf.par[c as usize];
                }
                let t0 = c / 5;
                r.source_tile = if self.entry_in[t0 as usize] >= 0 {
                    t0 + pf.d_idx[self.entry_in[t0 as usize] as usize]
                } else {
                    t0
                };
            }
            for &e in &entries {
                self.entry_in[e as usize] = -1;
            }
            if s == -1 {
                let mut un: Vec<Tile> = port_tiles.first().map(|&t| pf.dims.tile(t)).into_iter().collect();
                un.extend(self.first_tiles(pf, &left));
                self.unreached.insert(i as i32, un);
                let why = format!(
                    "no path from the port: {}{}; to reach: {}",
                    self.pocket(pf, &port_tiles, i),
                    if starts.is_empty() { ", no port tile a pipe may take" } else { "" },
                    left.iter().map(|g| self.pocket(pf, g, i)).collect::<Vec<_>>().join(", ")
                );
                return self.fail(pf, i, &r, why);
            }
            if s < 0 {
                return self.fail(pf, i, &r, "every path from the port crosses itself".to_string());
            }
        } else {
            if left.len() + (if out_tiles.is_empty() { 0 } else { 1 }) < 2 {
                return self.fail(pf, i, &r, "needs two connections".to_string());
            }
            let first = left.remove(0);
            if !self.pipe_ok(pf, first[0], i) {
                return self.fail(pf, i, &r, "first connection blocked".to_string());
            }
            self.add_pipe(pf, &mut r, first[0], i);
        }
        loop {
            let stamp = self.stamp;
            left.retain(|g| !g.iter().any(|&t| self.own_stamp[t as usize] == stamp));
            if left.is_empty() {
                break;
            }
            let tree: Vec<(i32, f32)> = r.pipes.iter().map(|&t| (t, 0.0f32)).collect();
            let s = self.leg(pf, i, &tree, &flat(&left));
            if s == -1 {
                let un = self.first_tiles(pf, &left);
                self.unreached.insert(i as i32, un);
                let why = format!(
                    "no path to {} more connections: {}",
                    left.len(),
                    left.iter().map(|g| self.pocket(pf, g, i)).collect::<Vec<_>>().join(", ")
                );
                return self.fail(pf, i, &r, why);
            }
            if s < 0 {
                return self.fail(pf, i, &r, format!("every path to {} more connections crosses itself", left.len()));
            }
            self.commit(pf, i, &mut r, s);
        }
        r.out_tile = out_tiles
            .iter()
            .copied()
            .find(|&t| self.own_stamp[t as usize] == self.stamp && r.pipes.contains(&t))
            .unwrap_or(-1);
        if !out_tiles.is_empty() && r.out_tile < 0 {
            let tree: Vec<(i32, f32)> = r.pipes.iter().map(|&t| (t, 0.0f32)).collect();
            let goal: Vec<i32> = out_tiles
                .iter()
                .copied()
                .filter(|&t| self.pipe_ok(pf, t, i) || self.own_stamp[t as usize] == self.stamp)
                .collect();
            let s = self.leg(pf, i, &tree, &goal);
            if s < 0 {
                return self.fail(pf, i, &r, "no path to the output port".to_string());
            }
            self.commit(pf, i, &mut r, s);
            r.out_tile = s / 5;
        }
        r.ok = true;
        self.routed[i] = Some(Rc::new(r));
        self.unreached.remove(&(i as i32));
        true
    }

    /// Tiles the fluid nets still unrouted could not reach.
    pub(crate) fn unreached_tiles(&self, _pf: &PathFinder) -> Vec<Tile> {
        let mut out: Vec<Tile> = Vec::new();
        for (&i, ts) in self.unreached.iter() {
            if self.ok(i as usize) {
                continue;
            }
            for t in ts {
                if !out.contains(t) {
                    out.push(*t);
                }
            }
        }
        out
    }

    // ---- negotiation bookkeeping ----
    /// Joins with other fluids at tile t (a pipe end of one net next to a joinable end of another).
    pub(crate) fn adjacency_overuse(&self, pf: &PathFinder, t: i32) -> i32 {
        let tu = t as usize;
        if self.pipe_count[tu] == 0 {
            return 0;
        }
        let mut o = 0;
        for d in 0..4 {
            let u = t + pf.d_idx[d];
            if self.in_n(u)
                && self.pipe_count[u as usize] > 0
                && self.pipe_owner[u as usize] != self.pipe_owner[tu]
                && self.joins(t, d as i32)
                && self.joins(u, ((d + 2) % 4) as i32)
            {
                o += 1;
            }
        }
        o
    }

    /// Does the pipe end at [t] connect towards direction [d]? (normal pipes: always; pipe-to-ground: open side only)
    fn joins(&self, t: i32, d: i32) -> bool {
        let o = self.ptg_open[t as usize];
        o < 0 || o == d
    }

    pub(crate) fn channel_overuse(&self) -> i32 {
        self.occ_p_chan.iter().map(|&o| 0.max(o - 1)).sum()
    }

    pub(crate) fn update_history(&mut self) {
        let h_fac = self.tun.h_fac;
        for c in 0..self.occ_p_chan.len() {
            let o = self.occ_p_chan[c] - 1;
            if o > 0 {
                self.hist_p_chan[c] += (h_fac * o as f64) as f32;
            }
        }
    }

    pub(crate) fn touches_overuse(&self, pf: &PathFinder, i: usize) -> bool {
        let Some(r) = &self.routed[i] else { return true };
        if !r.ok {
            return true;
        }
        r.pipes.iter().any(|&t| pf.overuse_at(t) > 0)
            || r.ptgs.iter().any(|&e| pf.overuse_at(e >> 2) > 0)
            || r.chans.iter().any(|&c| self.occ_p_chan[c as usize] > 1)
    }

    pub(crate) fn ok(&self, i: usize) -> bool {
        self.routed[i].as_ref().is_some_and(|r| r.ok)
    }

    /// Does net [i] lie in [region] (or is it unrouted)?
    pub(crate) fn touches_region(&self, i: usize, region: &[bool]) -> bool {
        let Some(r) = &self.routed[i] else { return true };
        if !r.ok {
            return true;
        }
        r.pipes.iter().any(|&t| region[t as usize]) || r.ptgs.iter().any(|&e| region[(e >> 2) as usize])
    }

    /// Plan nets of the pipes on [t] and beside it, for naming the fluids in a conflict there (in the order found).
    pub(crate) fn plan_nets_near(&self, pf: &PathFinder, t: i32) -> Vec<i32> {
        let mut out: Vec<i32> = Vec::new();
        let around = std::iter::once(t).chain((0..4).map(|d| t + pf.d_idx[d]));
        for u in around {
            if self.in_n(u) && self.pipe_count[u as usize] > 0 && self.pipe_owner[u as usize] >= 0 {
                let id = self.nets[self.pipe_owner[u as usize] as usize].plan_id;
                if !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out
    }

    /// Where net [i]'s trouble is: its connection tiles and ports.
    pub(crate) fn seed_tiles(&self, i: usize) -> Vec<i32> {
        let n = &self.nets[i];
        n.groups
            .iter()
            .flatten()
            .copied()
            .chain(n.port_tiles.first().copied())
            .chain(n.out_tiles.first().copied())
            .collect()
    }

    /// Tiles of overused pipe-to-ground channels.
    pub(crate) fn channel_conflicts(&self, _pf: &PathFinder) -> Vec<i32> {
        (0..2 * self.n).filter(|&c| self.occ_p_chan[c as usize] > 1).map(|c| c % self.n).collect()
    }

    pub(crate) fn hpwl(&self, i: usize) -> i32 {
        self.nets[i].hpwl
    }

    /// Plan ids of the fluid nets not routed.
    pub(crate) fn failed(&self) -> Vec<i32> {
        self.nets.iter().filter(|n| !self.ok(n.idx)).map(|n| n.plan_id).collect()
    }

    pub(crate) fn sources(&self, pf: &PathFinder) -> Vec<SourceSpec> {
        self.nets
            .iter()
            .filter_map(|n| {
                let r = self.routed[n.idx].as_ref().filter(|r| r.ok && r.source_tile >= 0)?;
                Some(SourceSpec {
                    fluid: true,
                    port: n.src_port,
                    ..SourceSpec::new(pf.dims.tile(r.source_tile), n.fluid.clone(), n.source_rate)
                })
            })
            .collect()
    }

    pub(crate) fn outputs(&self, pf: &PathFinder) -> Vec<OutputSpec> {
        self.nets
            .iter()
            .filter_map(|n| {
                let r = self.routed[n.idx].as_ref().filter(|r| r.ok && r.out_tile >= 0)?;
                Some(OutputSpec {
                    fluid: true,
                    port: n.out_port,
                    ..OutputSpec::new(pf.dims.tile(r.out_tile), n.fluid.clone(), n.out_rate)
                })
            })
            .collect()
    }

    pub(crate) fn entities(&self, pf: &PathFinder) -> Vec<PlacedEntity> {
        let mut out = Vec::new();
        for n in &self.nets {
            let Some(r) = &self.routed[n.idx] else { continue };
            for &t in &r.pipes {
                let tile = pf.dims.tile(t);
                out.push(PlacedEntity {
                    fluid: Some(n.fluid.clone()),
                    net: Some(n.plan_id),
                    ..PlacedEntity::new(PIPE, Kind::Pipe, tile.x, tile.y, Dir::N)
                });
            }
            for &e in &r.ptgs {
                let tile = pf.dims.tile(e >> 2);
                out.push(PlacedEntity {
                    fluid: Some(n.fluid.clone()),
                    net: Some(n.plan_id),
                    ..PlacedEntity::new(
                        PIPE_TO_GROUND,
                        Kind::PipeUg,
                        tile.x,
                        tile.y,
                        Dir::from_ordinal((e & 3) as usize),
                    )
                });
            }
        }
        out
    }
}
