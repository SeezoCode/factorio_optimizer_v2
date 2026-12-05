//! Port of floorplanInput, Stitching and assembleFactory (src/main/kotlin/blocks/Factory.kt): the finished blocks
//! floorplanned (every layout of each block in every allowed turn), stitched, the corridors widened where routing
//! fails and narrowed while it still routes, and the smallest routed factory finished and validated.
//!
//! Differences from the Kotlin version (docs/RUST_PORT.md): floorplan tries are collected in try order, not in the
//! order they finish, so a run repeats; a stop flag ends compaction between routings; batch squeezes leave reserved
//! areas' padding alone (the Kotlin version threw there, its per-block reach being for blocks only).

use crate::blocks::finish::{finish_factory, Factory};
use crate::blocks::floorplan::{soft_shapes, DirSet, FpBlock, FpNet, FpParams, FpPlan, FpShape, FpState, Floorplanner};
use crate::blocks::global_route::{global_route, CoarseLink};
use crate::blocks::rotate::{turn_layout, turned};
use crate::blocks::split::{reserved_block, BlockPlan, Link, Split, EDGE};
use crate::blocks::stitch::{
    grow, stitch_route, tighten, Arrangement, BlockShape, FailedStitch, StitchAttempt, StitchOptions, Stitched,
};
use crate::config::{BlocksConfig, RunConfiguration, Tuning};
use crate::data::RootData;
use crate::geom::{Dir, Rect, Tile};
use crate::plan::ProductionPlan;
use crate::search::TrialResult;
use crate::util::fmt::fixed;
use indexmap::{IndexMap, IndexSet};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Floorplan blocks and nets for a split, and the layout behind each shape of each block.
pub struct FloorplanInput {
    pub blocks: Vec<FpBlock>,
    pub nets: Vec<FpNet>,
    pub shapes: Vec<Vec<BlockShape>>,
}

/// The factory edges the job lets [item] enter ([output] false) or leave by ("any": all four).
fn edges_of(plan: &ProductionPlan, item: &str, output: bool) -> DirSet {
    let Some(p) = plan.ports.iter().find(|p| p.item == item && p.output == output) else { return DirSet::new() };
    let mut out = DirSet::new();
    for s in &p.specs {
        match s.edge.as_deref() {
            Some("any") => Dir::ALL.iter().for_each(|&d| out.insert(d)),
            Some(e) => out.insert(Dir::from_name(e)),
            None => {}
        }
    }
    out
}

/// Free tiles to start with on each side of block [b] for the corridors: half a corridor and room for its ports.
pub fn initial_pads(split: &Split, touch: &[DirSet], b: usize, corridor: i32, test_mode: bool) -> [i32; 4] {
    let bi = b as i32;
    let mut pads = [0; 4];
    for d in Dir::ALL {
        let mine = |l: &&Link| (l.from == bi || l.to == bi) && l.side(bi) == Some(d);
        let ports = split.links.iter().filter(|l| l.through_corridor()).filter(mine).count() as i32;
        let edge_ports = split.links.iter().filter(|l| l.routed).filter(mine).count() as i32;
        pads[d.ordinal()] = if touch[b].contains(d) {
            0
        } else {
            (corridor + 1) / 2 + (ports + 1) / 2 + if test_mode { 2 * edge_ports } else { 0 }
        };
    }
    pads
}

/// How far each tile of [l] lies outside its box, and on which side (None inside).
fn outside_of(t: Tile, w: i32, h: i32) -> Option<(Dir, i32)> {
    if t.y < 0 {
        Some((Dir::N, -t.y))
    } else if t.y >= h {
        Some((Dir::S, t.y - h + 1))
    } else if t.x < 0 {
        Some((Dir::W, -t.x))
    } else if t.x >= w {
        Some((Dir::E, t.x - w + 1))
    } else {
        None
    }
}

/// Floorplan blocks and nets for [split]: a shape per finished layout of a block and quarter turn of it (with
/// blocks.rotate; pins at its ports), or with [soft] free shapes of the first layout's area; a net per link, and one
/// per fluid pipe tree. [bps] is needed unless [soft].
pub fn floorplan_input(
    plan: &ProductionPlan,
    split: &Split,
    variants: &[Vec<Arc<TrialResult>>],
    cfg: &BlocksConfig,
    config: &RunConfiguration,
    soft: bool,
    bps: Option<&[BlockPlan]>,
) -> FloorplanInput {
    let k = split.blocks.len();
    let touch = split.touch();
    let mut blocks: Vec<FpBlock> = vec![];
    let mut layouts: Vec<Vec<BlockShape>> = vec![];
    for b in 0..k {
        let bi = b as i32;
        // A port that leaves the factory straight out of the block turns with it: only turns that keep each such port
        // on an edge the job allows it (the search put it on one; a turned block would put a west input on the north).
        let straight: Vec<&Link> = split
            .links
            .iter()
            .filter(|l| !l.through_corridor() && (l.from == bi || l.to == bi) && (l.from == EDGE || l.to == EDGE))
            .collect();
        let turn_keeps_edges = |q: i32| {
            straight
                .iter()
                .all(|l| l.side(bi).is_none_or(|d| edges_of(plan, &l.item, l.to == EDGE).contains(turned(d, q))))
        };
        let mut turns: Vec<i32> = (0..if cfg.rotate { 4 } else { 1 }).filter(|&q| turn_keeps_edges(q)).collect();
        if turns.is_empty() {
            turns.push(0);
        }
        let bs: Vec<BlockShape> = if soft {
            vec![]
        } else {
            variants[b]
                .iter()
                .flat_map(|r| turns.iter().map(move |&q| BlockShape { layout: Arc::new(turn_layout(r, q)), rot: q }))
                .collect()
        };
        let shapes: Vec<FpShape> = if soft {
            soft_shapes(variants[b][0].area() as f64)
        } else {
            let lp = &bps.expect("block plans")[b].links_of_port;
            bs.iter()
                .map(|sh| {
                    let r = &sh.layout;
                    let mut pins: HashMap<i32, Tile> = HashMap::new();
                    for s in &r.sources {
                        for &id in usize::try_from(s.port).ok().and_then(|p| lp.get(&p)).into_iter().flatten() {
                            pins.insert(id as i32, s.tile);
                        }
                    }
                    for o in &r.outputs {
                        for &id in usize::try_from(o.port).ok().and_then(|p| lp.get(&p)).into_iter().flatten() {
                            pins.insert(id as i32, o.tile);
                        }
                    }
                    FpShape { w: r.w, h: r.h, pins, rot: sh.rot }
                })
                .collect()
        };
        layouts.push(bs);
        // At least as much padding as the block reaches outside its box (its ring and port ends, as searched).
        let mut pad = initial_pads(split, &touch, b, cfg.corridor, config.test_mode);
        if !soft {
            for r in &variants[b] {
                let Some(l) = &r.layout else { continue };
                for e in &l.entities {
                    for t in e.rect().iter_tiles() {
                        if let Some((d, n)) = outside_of(t, l.w, l.h) {
                            if !touch[b].contains(d) {
                                pad[d.ordinal()] = pad[d.ordinal()].max(n);
                            }
                        }
                    }
                }
            }
        }
        blocks.push(FpBlock::new(shapes, pad, touch[b]));
    }
    for (i, r) in config.reserved.iter().enumerate() {
        blocks.push(reserved_block(r, i, cfg.corridor));
    }
    let mut nets: Vec<FpNet> = vec![];
    for l in split.links.iter().filter(|l| !l.hub()) {
        let id = l.id as i32;
        nets.push(if l.inner() {
            FpNet::new(vec![(l.from as usize, id), (l.to as usize, id)], DirSet::new())
        } else if l.from == EDGE {
            FpNet::new(vec![(l.to as usize, id)], edges_of(plan, &l.item, false))
        } else {
            FpNet::new(vec![(l.from as usize, id)], edges_of(plan, &l.item, true))
        });
    }
    let mut trees: IndexMap<&str, Vec<&Link>> = IndexMap::new();
    for l in split.links.iter().filter(|l| l.hub()) {
        trees.entry(l.item.as_str()).or_default().push(l);
    }
    for (item, ls) in trees {
        let pins: Vec<(usize, i32)> = ls
            .iter()
            .filter_map(|l| {
                if l.from >= 0 {
                    Some((l.from as usize, l.id as i32))
                } else if l.to >= 0 {
                    Some((l.to as usize, l.id as i32))
                } else {
                    None
                }
            })
            .collect();
        let mut es = DirSet::new();
        for l in &ls {
            let e = if l.from == EDGE {
                edges_of(plan, item, false)
            } else if l.to == EDGE {
                edges_of(plan, item, true)
            } else {
                DirSet::new()
            };
            es = es.union(e);
        }
        nets.push(FpNet { pins, edges: es, weight: 2.0 });
    }
    FloorplanInput { blocks, nets, shapes: layouts }
}

/// For each block, the aspect a floorplan of the real block areas with free shapes would give it.
pub fn reshape_targets(
    plan: &ProductionPlan,
    split: &Split,
    variants: &[Vec<Arc<TrialResult>>],
    cfg: &BlocksConfig,
    config: &RunConfiguration,
) -> Vec<f64> {
    let input = floorplan_input(plan, split, variants, cfg, config, true, None);
    let params = FpParams {
        aspect: config.box_.aspect,
        aspect_weight: cfg.aspect_weight,
        wire_weight: cfg.wire_weight,
        seed: config.search.seed + 17,
        ..FpParams::default()
    };
    let fp = Floorplanner::new(input.blocks, input.nets, params).optimise(None);
    (0..split.blocks.len()).map(|b| fp.boxes[b].w as f64 / fp.boxes[b].h as f64).collect()
}

/// What assembling a factory needs besides the blocks' layouts.
pub struct AssembleContext<'a> {
    pub data: &'a RootData,
    pub config: &'a RunConfiguration,
    pub tuning: &'a Tuning,
    pub plan: &'a ProductionPlan,
    pub split: &'a Split,
    pub bps: &'a [BlockPlan],
    pub say: &'a (dyn Fn(&str) + Sync),
    /// Called with each stitch that did not route and each finished factory that failed validation (the Kotlin
    /// version drew them into <out>/failed_stitches).
    pub debug: Option<&'a (dyn Fn(&FailedStitch) + Sync)>,
    /// Set to end compaction (checked between routings).
    pub stop: Option<&'a AtomicBool>,
    /// The router's endgame without a work budget, as the parity goldens ran.
    pub untimed_endgame: bool,
    /// Called with every stitch routed (its arrangement and what came of it), for live views and the parity tests.
    pub trace: Option<&'a (dyn Fn(&Arrangement, &StitchAttempt) + Sync)>,
}

impl AssembleContext<'_> {
    fn stopped(&self) -> bool {
        self.stop.is_some_and(|s| s.load(Ordering::Relaxed))
    }
}

/// One floorplan of [assemble_factory] and what has been routed on it: [Stitching::start] routes it (widening the
/// corridors where routing fails, then giving back padding lines nothing uses), [Stitching::squeeze] takes single
/// padding lines out (one block side at a time, one tile less, kept when the factory shrinks and still routes; a side
/// without ports may go to nothing, validation catches anything that then touches across), and
/// [Stitching::reshuffle] floorplans again from the current arrangement with the padding as it now is, kept when it is
/// smaller and routes.
pub struct Stitching<'a> {
    ctx: &'a AssembleContext<'a>,
    input: &'a FloorplanInput,
    params: FpParams,
    what: String,
    /// Threads each stitch of this floorplan may route its corridors on (blocks.stitch "global").
    threads: usize,
    k: usize,
    planner: Floorplanner,
    pub fp: FpPlan,
    pub pads: Vec<[i32; 4]>,
    /// Everything routed so far, with its floorplan state, oldest first.
    pub ok: Vec<(Stitched, FpState)>,
    port_sides: Vec<IndexSet<usize>>,
    /// How far (as searched, per side) some layout of the block reaches outside its box: the ring (heat pipes, a
    /// pipe-to-ground port) and the port ends built with it (chests, requesters, voids). That much padding stays, or
    /// two blocks' outsides would land on each other's tiles.
    reach: Vec<[i32; 4]>,
    /// Lane pairs whose junction next to the supplier did not route: theirs goes in front of the consumer.
    at_consumer: IndexSet<usize>,
}

impl<'a> Stitching<'a> {
    pub fn new(ctx: &'a AssembleContext<'a>, input: &'a FloorplanInput, params: FpParams, what: String, threads: usize) -> Self {
        let split = ctx.split;
        let k = split.blocks.len();
        let planner = Floorplanner::new(input.blocks.clone(), input.nets.clone(), params.clone());
        let port_sides = (0..k as i32)
            .map(|b| {
                split
                    .links
                    .iter()
                    .filter(|l| l.from == b || l.to == b)
                    .filter_map(|l| l.side(b))
                    .map(|d| d.ordinal())
                    .collect()
            })
            .collect();
        let reach = (0..k)
            .map(|b| {
                let mut out = [0; 4];
                for sh in &input.shapes[b] {
                    let Some(l) = &sh.layout.layout else { continue };
                    for e in &l.entities {
                        for t in e.rect().iter_tiles() {
                            if let Some((d, n)) = outside_of(t, l.w, l.h) {
                                let i = turned(d, -sh.rot).ordinal();
                                out[i] = out[i].max(n);
                            }
                        }
                    }
                }
                out
            })
            .collect();
        // (The Kotlin version floorplanned once here too, then again in start: the first was never used.)
        let fp = FpPlan {
            state: FpState { plus: vec![], minus: vec![], shape: vec![] },
            boxes: vec![],
            w: 0,
            h: 0,
            cost: 0.0,
            wire: 0.0,
            violations: 0,
            touches: vec![],
        };
        Stitching {
            ctx,
            input,
            params,
            what,
            threads,
            k,
            planner,
            fp,
            pads: input.blocks.iter().map(|b| b.pad).collect(),
            ok: vec![],
            port_sides,
            reach,
            at_consumer: IndexSet::new(),
        }
    }

    pub fn routed(&self) -> bool {
        !self.ok.is_empty()
    }
    pub fn area(&self) -> i32 {
        self.fp.area()
    }
    fn say(&self, msg: &str) {
        (self.ctx.say)(msg)
    }

    /// Heated factories keep a tile around every block: heat pipes join the blocks' networks through it.
    fn min_pad(&self, b: usize, d: usize) -> i32 {
        let one = if self.port_sides[b].contains(&d) || self.ctx.config.heat.mode != "off" { 1 } else { 0 };
        self.reach[b][d].max(one)
    }

    pub fn layout_of(&self, p: &FpPlan) -> Arrangement {
        let k = self.k;
        Arrangement {
            boxes: p.boxes[..k].to_vec(),
            reserved: p.boxes[k..].to_vec(),
            w: p.w,
            h: p.h,
            shape: p.state.shape[..k].to_vec(),
            rot: (0..k).map(|b| self.input.blocks[b].shapes[p.state.shape[b]].rot).collect(),
        }
    }

    fn stitch(&self, arr: &Arrangement) -> StitchAttempt {
        let guides = self.guides_for(arr);
        let what = self.what.clone();
        let say = self.ctx.say;
        let tell = move |m: &str| say(&format!("{}: {}", what, m));
        let mut opts = StitchOptions::new(&self.at_consumer, &guides, &tell);
        opts.threads = self.threads;
        opts.untimed_endgame = self.ctx.untimed_endgame;
        opts.debug = self.ctx.debug;
        let c = self.ctx;
        let r = stitch_route(c.config, c.tuning, c.plan, c.split, c.bps, &self.input.shapes, arr, &opts);
        if let Some(t) = c.trace {
            t(arr, &r);
        }
        r
    }

    fn route(&self, p: &FpPlan) -> StitchAttempt {
        self.stitch(&self.layout_of(p))
    }

    /// blocks.stitch "global": each corridor link's coarse cells on [arr], for the fine router to keep to.
    fn guides_for(&self, arr: &Arrangement) -> IndexMap<i32, Vec<Tile>> {
        if self.ctx.config.blocks.as_ref().is_none_or(|b| b.stitch != "global") {
            return IndexMap::new();
        }
        let mut closed: Vec<Rect> = (0..self.k).map(|b| self.closed_rect(arr, b)).collect();
        closed.extend(arr.reserved.iter().copied());
        global_route(arr.w, arr.h, &closed, &self.coarse_links(arr), 4, 30).paths
    }

    /// Corridor links as global routing sees them on [arr]: port to port, to a pipe tree's middle, or to an edge
    /// allowed.
    fn coarse_links(&self, arr: &Arrangement) -> Vec<CoarseLink> {
        let (split, plan, bps) = (self.ctx.split, self.ctx.plan, self.ctx.bps);
        // (link, its output end?) -> tile
        let mut tile_of: HashMap<(usize, bool), Tile> = HashMap::new();
        for b in 0..self.k {
            let r = &self.input.shapes[b][arr.shape[b]].layout;
            let bx = arr.boxes[b];
            let closed = self.closed_rect(arr, b);
            // Each port's end: out of the block, past what it reaches outside its box, on the port's side.
            let out_of = |t0: Tile| -> Tile {
                let t = Tile::new(t0.x + bx.x, t0.y + bx.y);
                let d = if t.x < bx.x {
                    Dir::W
                } else if t.x > bx.x2() {
                    Dir::E
                } else if t.y < bx.y {
                    Dir::N
                } else if t.y > bx.y2() {
                    Dir::S
                } else if t.x == bx.x {
                    Dir::W
                } else if t.x == bx.x2() {
                    Dir::E
                } else if t.y == bx.y {
                    Dir::N
                } else {
                    Dir::S
                };
                let mut u = t;
                while u.x >= closed.x && u.x <= closed.x2() && u.y >= closed.y && u.y <= closed.y2() {
                    u = u + d;
                }
                u
            };
            for o in &r.outputs {
                for &id in usize::try_from(o.port).ok().and_then(|p| bps[b].links_of_port.get(&p)).into_iter().flatten() {
                    tile_of.insert((id, true), out_of(o.tile));
                }
            }
            for s in &r.sources {
                if let Some(&id) = usize::try_from(s.port).ok().and_then(|p| bps[b].link_of_port.get(&p)) {
                    tile_of.insert((id, false), out_of(s.tile));
                }
            }
        }
        let edges_for = |item: &str, output: bool| -> Vec<Dir> {
            let Some(p) = plan.ports.iter().find(|p| p.item == item && p.output == output) else { return Dir::ALL.to_vec() };
            let mut out: IndexSet<Dir> = IndexSet::new();
            for s in &p.specs {
                match s.edge.as_deref() {
                    None | Some("any") => out.extend(Dir::ALL),
                    Some(e) => {
                        out.insert(Dir::from_name(e));
                    }
                }
            }
            out.into_iter().collect()
        };
        // A pipe tree between blocks: each block's pipe heads for the nearest other port of its tree.
        let mut hub_ports: HashMap<&str, Vec<(usize, Tile)>> = HashMap::new();
        for l in split.links.iter().filter(|l| l.hub()) {
            let v = hub_ports.entry(l.item.as_str()).or_default();
            if let Some(&t) = tile_of.get(&(l.id, true)).or_else(|| tile_of.get(&(l.id, false))) {
                v.push((l.id, t));
            }
        }
        let hub_target = |l: &Link, p: Tile| -> Option<Tile> {
            let mut best: Option<(usize, Tile)> = None;
            for &(id, t) in hub_ports.get(l.item.as_str()).into_iter().flatten() {
                if id != l.id && best.is_none_or(|(_, b)| t.manhattan(p) < b.manhattan(p)) {
                    best = Some((id, t));
                }
            }
            best.map(|b| b.1)
        };
        split
            .links
            .iter()
            .filter(|l| l.through_corridor() && !l.local && !l.bot)
            .filter_map(|l| {
                let a = tile_of.get(&(l.id, true)).copied();
                let c = tile_of.get(&(l.id, false)).copied();
                let id = l.id as i32;
                if l.hub() {
                    let p = a.or(c)?;
                    let m = hub_target(l, p)?;
                    Some(CoarseLink { id, from: p, to: Some(m), edges: vec![] })
                } else if let (Some(a), Some(c)) = (a, c) {
                    Some(CoarseLink { id, from: a, to: Some(c), edges: vec![] })
                } else if let Some(a) = a {
                    Some(CoarseLink { id, from: a, to: None, edges: edges_for(&l.item, true) })
                } else {
                    c.map(|c| CoarseLink { id, from: c, to: None, edges: edges_for(&l.item, false) })
                }
            })
            .collect()
    }

    /// Block [b]'s box on [arr] with what it reaches outside it (its ring and port ends).
    fn closed_rect(&self, arr: &Arrangement, b: usize) -> Rect {
        let r = arr.boxes[b];
        let q = arr.rot[b];
        let out = |d: Dir| self.reach[b][(d.ordinal() as i32 - q).rem_euclid(4) as usize];
        Rect::new(
            r.x - out(Dir::W),
            r.y - out(Dir::N),
            r.w + out(Dir::W) + out(Dir::E),
            r.h + out(Dir::N) + out(Dir::S),
        )
    }

    /// blocks.stitch "global": corridors widened where global routing overflows, before fine routing (a few rounds).
    fn fit_globally(&mut self) {
        for _ in 0..8 {
            let arr = self.layout_of(&self.fp);
            // Blocks with what they reach outside their boxes (rings, port ends) are closed to corridors.
            let mut closed: Vec<Rect> = (0..self.k).map(|b| self.closed_rect(&arr, b)).collect();
            closed.extend(arr.reserved.iter().copied());
            let t0 = Instant::now();
            let links = self.coarse_links(&arr);
            let g = global_route(arr.w, arr.h, &closed, &links, 4, 30);
            let took = t0.elapsed().as_secs_f64();
            if g.overflow.is_empty() && g.unreachable.is_empty() {
                self.say(&format!(
                    "{}: global routing fits at {} x {} ({} links, {} rounds, {} s)",
                    self.what,
                    self.fp.w,
                    self.fp.h,
                    g.routed,
                    g.rounds,
                    fixed(took, 1)
                ));
                return;
            }
            // (A link with no way at all: room near its ends.)
            let stuck: Vec<Tile> = links
                .iter()
                .filter(|l| g.unreachable.contains(&l.id))
                .flat_map(|l| std::iter::once(l.from).chain(l.to))
                .collect();
            self.say(&format!(
                "{}: global routing at {} x {}: {} corridor sides over capacity (worst by {}){} ({} s); widening there",
                self.what,
                self.fp.w,
                self.fp.h,
                g.overflow.len(),
                g.worst(),
                if stuck.is_empty() { String::new() } else { format!(", {} links with no way", g.unreachable.len()) },
                fixed(took, 1)
            ));
            let mut trouble: Vec<Tile> = g.overflow.iter().map(|o| o.0).collect();
            trouble.extend(stuck);
            self.pads = grow(&self.pads, &arr, &trouble, &IndexSet::new(), self.k);
            self.fp = self.planner.pack(&self.fp.state, Some(&self.pads));
        }
    }

    /// Floorplans from [from] (else afresh) and routes it, widening where routing fails (8 times at most); once it
    /// routes, gives back padding lines nothing uses while it still routes.
    pub fn start(&mut self, from: Option<&FpState>) {
        self.fp = self.planner.optimise(from);
        if self.fp.violations > 0 {
            self.say(&format!(
                "{}: the floorplan leaves {} block side(s) off the factory edge they need",
                self.what, self.fp.violations
            ));
        }
        if self.ctx.config.blocks.as_ref().is_some_and(|b| b.stitch == "global") {
            self.fit_globally();
        }
        // 8 widenings; moving a lane junction in front of its consumer is not one (Py science 2 had more than 8 to
        // move, one per attempt, and never routed).
        let mut widenings = 0;
        let mut attempt = 0;
        while widenings < 8 && attempt < 8 + self.ctx.split.links.len() {
            attempt += 1;
            let arr = self.layout_of(&self.fp);
            let r = self.stitch(&arr);
            if let Some(s) = r.stitched {
                self.ok.push((s, self.fp.state.clone()));
                self.say(&format!(
                    "{}: routed at {} x {}{}",
                    self.what,
                    self.fp.w,
                    self.fp.h,
                    if attempt > 1 { format!(" (attempt {})", attempt) } else { String::new() }
                ));
                break;
            }
            if !r.bad_pairs.iter().all(|p| self.at_consumer.contains(p)) {
                self.at_consumer.extend(r.bad_pairs.iter().copied());
                self.say(&format!(
                    "{}: {} lane junction(s) did not route next to the supplier; moving them in front of the consumer",
                    self.what,
                    r.bad_pairs.len()
                ));
                continue;
            }
            widenings += 1;
            let first: Vec<String> = r.trouble.iter().take(4).map(|t| t.to_string()).collect();
            self.say(&format!(
                "{}: corridors at {} x {} did not route ({}); widening near {} trouble tiles [{}]",
                self.what,
                self.fp.w,
                self.fp.h,
                r.why,
                r.trouble.len(),
                first.join(", ")
            ));
            self.pads = grow(&self.pads, &arr, &r.trouble, &r.edges, self.k);
            self.fp = self.planner.pack(&self.fp.state, Some(&self.pads));
        }
        if !self.routed() {
            return;
        }
        // search.stop_after: the first routed factory, not a smaller one (each tighter try is another routing).
        if self.ctx.config.search.stop_after > 0 {
            return;
        }
        for _ in 0..3 {
            let tighter = tighten(&self.pads, &self.ok.last().unwrap().0, self.k);
            if tighter == self.pads {
                break;
            }
            let p2 = self.planner.pack(&self.fp.state, Some(&tighter));
            if p2.area() >= self.fp.area() {
                break;
            }
            let r = self.route(&p2);
            let Some(s) = r.stitched else {
                self.say(&format!("{}: tighter corridors ({} x {}) did not route", self.what, p2.w, p2.h));
                break;
            };
            self.say(&format!("{}: tighter corridors: {} x {}", self.what, p2.w, p2.h));
            self.ok.push((s, p2.state.clone()));
            self.pads = tighter;
            self.fp = p2;
        }
    }

    fn over(&self, deadline: Instant) -> bool {
        Instant::now() >= deadline || self.ctx.stopped()
    }

    /// Squeezes until a full pass over the sides gains nothing or [deadline]; the number of lines taken out.
    pub fn squeeze(&mut self, deadline: Instant, on_better: &mut dyn FnMut(&Stitching)) -> i32 {
        let mut squeezed = 0;
        let mut improved = true;
        while improved && !self.over(deadline) {
            improved = false;
            let mut order: Vec<(usize, usize)> = (0..self.k)
                .flat_map(|b| (0..4).map(move |d| (b, d)))
                .filter(|&(b, d)| self.pads[b][d] > self.min_pad(b, d))
                .collect();
            order.sort_by(|a, b| self.pads[b.0][b.1].cmp(&self.pads[a.0][a.1]));
            for (b, d) in order {
                if self.over(deadline) {
                    break;
                }
                let mut trial = self.pads.clone();
                trial[b][d] -= 1;
                let p2 = self.planner.pack(&self.fp.state, Some(&trial));
                if p2.area() >= self.fp.area() {
                    continue;
                }
                let r = self.route(&p2);
                if let Some(s) = r.stitched {
                    self.ok.push((s, p2.state.clone()));
                    self.pads = trial;
                    self.fp = p2;
                    improved = true;
                    squeezed += 1;
                    on_better(self);
                }
            }
            // No single side shortens every longest chain: take a line from each block on them at once (the larger of
            // its two sides across), all of them, else half of them by position.
            if !improved && !self.over(deadline) {
                improved = self.batch(deadline, on_better);
                if improved {
                    squeezed += 1;
                }
            }
        }
        squeezed
    }

    fn batch(&mut self, deadline: Instant, on_better: &mut dyn FnMut(&Stitching)) -> bool {
        let (cx, cy) = self.planner.critical(&self.fp.state, &self.pads);
        let rot = |b: usize| self.input.blocks[b].shapes[self.fp.state.shape[b]].rot;
        let idx = |b: usize, d: Dir| (d.ordinal() as i32 - rot(b)).rem_euclid(4) as usize;
        for (blocks, sides) in [(cx, [Dir::E, Dir::W]), (cy, [Dir::N, Dir::S])] {
            // (Blocks only: a reserved area's padding stays.)
            let mut cands: Vec<(usize, usize)> = vec![];
            for &b in blocks.iter().filter(|&&b| b < self.k) {
                let mut best: Option<usize> = None;
                for i in sides.map(|d| idx(b, d)) {
                    if self.pads[b][i] > self.min_pad(b, i) && best.is_none_or(|j| self.pads[b][i] > self.pads[b][j]) {
                        best = Some(i);
                    }
                }
                if let Some(i) = best {
                    cands.push((b, i));
                }
            }
            if cands.is_empty() {
                continue;
            }
            let centre = |b: usize| if sides[0] == Dir::E { self.fp.boxes[b].x } else { self.fp.boxes[b].y };
            cands.sort_by_key(|c| centre(c.0));
            let n = cands.len();
            for subset in [&cands[..], &cands[..n / 2], &cands[n / 2..]] {
                if subset.is_empty() {
                    continue;
                }
                if self.over(deadline) {
                    return false;
                }
                let mut trial = self.pads.clone();
                for &(b, i) in subset {
                    trial[b][i] -= 1;
                }
                let p2 = self.planner.pack(&self.fp.state, Some(&trial));
                if p2.area() >= self.fp.area() {
                    continue;
                }
                let r = self.route(&p2);
                if let Some(s) = r.stitched {
                    self.ok.push((s, p2.state.clone()));
                    self.pads = trial;
                    self.fp = p2;
                    on_better(self);
                    return true;
                }
            }
        }
        false
    }

    /// Floorplans again from the current arrangement (seed [seed], wire length weighted [wire]); true if kept.
    pub fn reshuffle(&mut self, seed: i64, wire: f64) -> bool {
        let p = FpParams { wire_weight: wire, seed, ..self.params.clone() };
        let blocks: Vec<FpBlock> = self
            .input
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| FpBlock { shapes: b.shapes.clone(), pad: self.pads[i], touch: b.touch })
            .collect();
        let re = Floorplanner::new(blocks, self.input.nets.clone(), p).optimise(Some(&self.fp.state));
        if re.area() >= self.fp.area() || re.violations > 0 {
            return false;
        }
        let p2 = self.planner.pack(&re.state, Some(&self.pads));
        let r = self.route(&p2);
        let Some(s) = r.stitched else { return false };
        self.ok.push((s, p2.state.clone()));
        self.fp = p2;
        true
    }

    /// The smallest factory routed so far (the first of the smallest).
    fn smallest(&self) -> &(Stitched, FpState) {
        let mut best = &self.ok[0];
        for o in &self.ok[1..] {
            if o.0.w * o.0.h < best.0.w * best.0.h {
                best = o;
            }
        }
        best
    }
}

/// Floorplans the finished blocks ([variants]: every layout each block has, each in its allowed turns; the floorplan
/// picks one) and stitches them, blocks.floorplan_tries times from different floorplans (the first from [start]). Each
/// try: the corridors start at half a corridor plus room for each side's ports; where routing fails the sides near the
/// trouble get more room; once it routes, padding lines that stayed empty are given back, the blocks are floorplanned
/// again with the measured padding, and then single padding lines are squeezed out while it still routes, until
/// [deadline]. The smallest routed factory of all tries is finished (poles, validation; the next smallest if that
/// fails), and comes back with its floorplan state. [on_better] is called with a finished, valid factory whenever
/// compaction has made one smaller (at most once a minute).
pub fn assemble_factory(
    ctx: &AssembleContext,
    variants: &[Vec<Arc<TrialResult>>],
    start: Option<&FpState>,
    what: &str,
    deadline: Instant,
    on_better: &(dyn Fn(&Factory, &FpState) + Sync),
    tries_override: Option<usize>,
) -> Option<(Factory, FpState)> {
    let config = ctx.config;
    let cfg = config.blocks.as_ref().expect("a factory of blocks");
    let input = floorplan_input(ctx.plan, ctx.split, variants, cfg, config, false, Some(ctx.bps));
    let tries = tries_override.unwrap_or(cfg.floorplan_tries.max(1) as usize).max(1);
    let t0 = Instant::now();
    // 1. Every floorplan routed, tightened and squeezed, side by side on the job's threads, for a quarter of the time.
    let threads = config.search.threads.max(1) as usize;
    let workers = tries.min(threads);
    let quarter = t0 + deadline.saturating_duration_since(t0) / 4;
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Stitching>>> = Mutex::new((0..tries).map(|_| None).collect());
    let input_ref = &input;
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let t = next.fetch_add(1, Ordering::SeqCst);
                if t >= tries {
                    break;
                }
                let label = if tries > 1 { format!("{} (floorplan {}/{})", what, t + 1, tries) } else { what.to_string() };
                let params = FpParams {
                    aspect: config.box_.aspect,
                    aspect_weight: cfg.aspect_weight,
                    wire_weight: cfg.wire_weight,
                    seed: config.search.seed + 1009 * t as i64,
                    ..FpParams::default()
                };
                let st = if t == 0 {
                    start.filter(|s| s.plus.len() == input_ref.blocks.len()).map(|s| FpState {
                        plus: s.plus.clone(),
                        minus: s.minus.clone(),
                        shape: vec![0; input_ref.blocks.len()],
                    })
                } else {
                    None
                };
                // The job's threads shared out among the floorplans routing at once.
                let mut s = Stitching::new(ctx, input_ref, params, label.clone(), 1.max(threads / workers));
                s.start(st.as_ref());
                if s.routed() {
                    let n = if config.search.stop_after > 0 { 0 } else { s.squeeze(quarter, &mut |_| {}) };
                    if n > 0 {
                        (ctx.say)(&format!("{}: squeezed {} corridor lines out: {} x {}", label, n, s.fp.w, s.fp.h));
                    }
                    done.lock().unwrap()[t] = Some(s);
                }
            });
        }
    });
    let mut stitchings: Vec<Stitching> = done.into_inner().unwrap().into_iter().flatten().collect();
    if config.search.stop_after > 0 {
        stitchings.truncate(1);
    }
    if stitchings.is_empty() {
        return None;
    }
    // 2. Compaction, until the time is up, of the smallest floorplans side by side (two when there are threads for
    //    it): squeeze; when that stalls, floorplan again from the current arrangement with a fresh seed and a lighter
    //    price on belt length (longer belts for a tighter packing). Every smaller valid factory is offered on the way.
    //    (search.stop_after: none; the first valid factory is wanted.)
    let mut order: Vec<usize> = (0..stitchings.len()).collect();
    order.sort_by_key(|&i| stitchings[i].area());
    let n_compact = if config.search.stop_after > 0 {
        0
    } else if threads >= 2 {
        2.min(order.len())
    } else {
        1
    };
    let compacting: Vec<usize> = order[..n_compact].to_vec();
    if tries > 1 && !compacting.is_empty() {
        let sizes: Vec<String> = compacting.iter().map(|&i| format!("{} x {}", stitchings[i].fp.w, stitchings[i].fp.h)).collect();
        (ctx.say)(&format!(
            "{}: compacting the smallest floorplan{}, {}",
            what,
            if compacting.len() > 1 { "s" } else { "" },
            sizes.join(" and ")
        ));
    }
    let saved_area = AtomicI32::new(i32::MAX);
    let compact = |best: &mut Stitching, index: usize| {
        let mut last_save = Instant::now();
        let mut checkpoint = |best: &Stitching| {
            if last_save.elapsed() < Duration::from_secs(60) {
                return;
            }
            last_save = Instant::now();
            let (s, st) = best.smallest();
            if s.w * s.h >= saved_area.load(Ordering::SeqCst) {
                return;
            }
            let f = finish_factory(ctx.data, config, ctx.plan, s, ctx.say);
            if f.success() && saved_area.fetch_min(s.w * s.h, Ordering::SeqCst) > s.w * s.h {
                on_better(&f, st);
            }
        };
        let mut wire = cfg.wire_weight;
        let mut seed = config.search.seed + 7919 + 104729 * index as i64;
        let mut stalls = 0;
        while !best.over(deadline) {
            let before = best.area();
            let n = best.squeeze(deadline, &mut checkpoint);
            if n > 0 {
                (ctx.say)(&format!("{}: squeezed {} corridor lines out: {} x {}", what, n, best.fp.w, best.fp.h));
            }
            if best.over(deadline) {
                break;
            }
            if best.reshuffle(seed, wire) {
                (ctx.say)(&format!(
                    "{}: floorplanned again (belt length at {}): {} x {}",
                    what,
                    fixed(wire, 2),
                    best.fp.w,
                    best.fp.h
                ));
            } else {
                wire = (cfg.wire_weight * 0.05).max(wire * 0.6);
            }
            seed += 1;
            if best.area() < before {
                stalls = 0;
            } else {
                stalls += 1;
                if stalls >= 12 {
                    break;
                }
            }
            checkpoint(best);
        }
    };
    {
        let mut refs: Vec<Option<&mut Stitching>> = stitchings.iter_mut().map(Some).collect();
        let mut picked: Vec<&mut Stitching> = compacting.iter().map(|&i| refs[i].take().unwrap()).collect();
        if picked.len() == 1 {
            compact(picked.pop().unwrap(), 0);
        } else if picked.len() > 1 {
            std::thread::scope(|scope| {
                for (i, s) in picked.into_iter().enumerate() {
                    let compact = &compact;
                    scope.spawn(move || compact(s, i));
                }
            });
        }
    }
    let all: Vec<&(Stitched, FpState)> = stitchings.iter().flat_map(|s| s.ok.iter()).collect();
    let mut sorted = all.clone();
    sorted.sort_by_key(|o| o.0.w * o.0.h);
    (ctx.say)(&format!(
        "{}: smallest routed factory {} x {} of {} routed",
        what,
        sorted[0].0.w,
        sorted[0].0.h,
        all.len()
    ));
    // Finish the smallest; if validation finds anything, the next smallest.
    let mut last: Option<(Factory, FpState)> = None;
    for (s, st) in sorted.iter().take(8).map(|o| (&o.0, &o.1)) {
        let f = finish_factory(ctx.data, config, ctx.plan, s, ctx.say);
        if f.success() {
            return Some((f, st.clone()));
        }
        let first: Vec<String> = f.errors.iter().take(5).map(|e| e.to_string()).collect();
        (ctx.say)(&format!(
            "{}: {} x {} has {} validation errors: [{}]",
            what,
            f.layout.w,
            f.layout.h,
            f.errors.len(),
            first.join(", ")
        ));
        if let Some(debug) = ctx.debug {
            debug(&invalid_report(what, &f, s));
        }
        last = Some((f, st.clone()));
    }
    last
}

/// A finished factory that failed validation, for a report: each error with the block it lies in, and what the stitch
/// put around it (when the factory was not compacted).
fn invalid_report(what: &str, f: &Factory, s: &Stitched) -> FailedStitch {
    let mut report = String::new();
    let lines: Vec<String> = f
        .errors
        .iter()
        .map(|e| {
            let b = f
                .block_rects
                .iter()
                .position(|r| e.tile.x >= r.x && e.tile.x < r.x + r.w && e.tile.y >= r.y && e.tile.y < r.y + r.h)
                .map_or(0, |i| i + 1);
            format!("block {}: {}", b, e)
        })
        .collect();
    report += &lines.join("\n");
    let rects: Vec<String> =
        f.block_rects.iter().enumerate().map(|(i, r)| format!("{}: {}, {}, {} x {}", i + 1, r.x, r.y, r.w, r.h)).collect();
    report += &format!("\nblocks (x, y, w x h): {}\n", rects.join("; "));
    // What the stitch put around each error (the factory as stitched; a compacted one has moved).
    if f.layout.w == s.w && f.layout.h == s.h {
        for e in &f.errors {
            let mut near: Vec<String> = vec![];
            let around = std::iter::once(e.tile)
                .chain(Dir::ALL.iter().map(|&d| e.tile + d))
                .chain(Dir::ALL.iter().map(|&d| e.tile + d + d));
            for t in around {
                for n in s.tile_notes.get(&t).into_iter().flatten() {
                    near.push(format!("  ({}) {}", t, n));
                }
            }
            if !near.is_empty() {
                report += &format!("\naround {} at {}:\n{}", e.type_, e.tile, near.join("\n"));
            }
        }
        report += "\n";
    }
    FailedStitch {
        title: format!("{} {}x{}", what, f.layout.w, f.layout.h),
        w: f.layout.w,
        h: f.layout.h,
        entities: f.layout.entities.clone(),
        trouble: f.errors.iter().map(|e| e.tile).collect(),
        unreached: vec![],
        report,
    }
}
