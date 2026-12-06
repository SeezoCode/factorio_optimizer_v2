//! Port of src/main/kotlin/route/PathFinder.kt: stage 3, negotiated-congestion belt routing (PathFinder). Every net
//! is a chain routed leg by leg with A* over (tile, heading, belt or underground exit). Overlaps are allowed but
//! priced; prices of contested resources rise each iteration until nothing is overused.
//!
//! Costs are `f32`. Everything a result depends on has a fixed order, so a run repeats exactly: equal A* keys pop as
//! [MinHeap]'s sift rules give them, maps by net or tile index iterate in index order, the congestion history in
//! row-major order, and the endgame shuffles with a [SplittableRandom] seeded from the problem.
//!
//! The endgame's budget counts A* expansions (a multiple of the negotiation's), not wall-clock time, for the same
//! reason ([RouteProblem::untimed_endgame] turns the budget off: its rounds alone bound it).

use crate::config::{RouteTuning, RunConfiguration};
use crate::data::game_constants::{recycler_output_tiles, BeltTier, Flow, GameTables, INFINITY_PIPE, STACK_INSERTER};
use crate::data::{game, game_name};
use crate::geom::{Dir, GridDims, Kind, PlacedEntity, Rect, Tile};
use crate::place::{orientable, port_candidates, Placement};
use crate::power::heat_lattice_tiles;
use crate::plan::{belt_drop_rate, best_inserter_rate, inserter_count, inserter_rate, Net, ProductionPlan, Role};
use crate::route::access::{
    access_options, assign_direct_insertion, effective_terminals, AccessOption, DiLink, EffectiveTerminal,
};
use crate::route::min_heap::MinHeap;
use crate::route::pipes::PipeRouter;
use crate::route::spoilage::spoil_prone;
use crate::util::fmt::{fixed, java_double, java_float};
use crate::util::random::SplittableRandom;
use crate::util::{jmax, jmin, kotlin_list, ksum};
use crate::validate::{OutputSpec, SourceSpec};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

pub const MARGIN: i32 = 2;
pub(crate) const BELT: i32 = 0;
pub(crate) const UG_EXIT: i32 = 1;
/// Belt-family kinds for [PathFinder::accept_mask].
const AK_BELT: i32 = 0;
const AK_UG_IN: i32 = 1;
const AK_UG_OUT: i32 = 2;
const AK_SPLITTER: i32 = 3;
const REPAIR: i32 = -3;

/// What to route: a placement and everything around it.
pub struct RouteProblem<'a> {
    pub plan: &'a ProductionPlan,
    pub config: &'a RunConfiguration,
    pub tuning: &'a RouteTuning,
    pub placement: &'a Placement,
    /// Extra fixed obstacles (forbidden tiles, fixed ports, reserved pole lattice, power reservations).
    pub obstacles: Vec<Tile>,
    /// Extra per-tile cost on belts, e.g. to keep tiles free for poles.
    pub tile_bias: HashMap<Tile, f64>,
    /// Extra per-tile cost on belts only (pipes do not see it).
    pub belt_bias: HashMap<Tile, f64>,
    /// History from an earlier run on the same placement (warm start).
    pub warm_history: Option<Vec<f32>>,
    /// Varies the endgame's shuffles, so repeated attempts on one placement differ.
    pub endgame_seed: i64,
    /// Tiles no underground may pass under (blocks, when stitching a split factory).
    pub no_tunnel: Vec<Tile>,
    /// Tiles no pipe may take (belts may): beside another fluid's pipe or a machine, which a pipe there would join.
    pub pipe_obstacles: Vec<Tile>,
    /// Tiles no underground belt may pass under (pipes-to-ground may): other belts' underground ends there.
    pub no_belt_tunnel: Vec<Tile>,
    /// Tiles where no underground belt may start or end: between another belt's underground pair.
    pub no_belt_ug_ends: Vec<Tile>,
    /// Stop routing then with what is routed so far (a factory's corridors: hundreds of links over 600 x 600).
    pub deadline: Option<Instant>,
    /// After this, negotiation goes on only while it still converges: the conflicts down by 15% over the last three
    /// iterations.
    pub soft_deadline: Option<Instant>,
    /// Negotiation stops by then even while converging, leaving the endgame time up to [deadline].
    pub negotiation_deadline: Option<Instant>,
    /// Per net (plan net id): the coarse cells of [guide_cell] tiles its global route runs through. Its belts cost
    /// [guide_penalty] more per tile more than a cell away from them: the search keeps to its corridor.
    pub net_guides: HashMap<i32, Vec<Tile>>,
    pub guide_cell: i32,
    pub guide_penalty: f64,
    /// With [net_guides]: a net's search keeps within this many cells of its coarse route (and near its own port
    /// tiles); where no path fits there, it searches the whole factory. 0: no bound.
    pub guide_bound: i32,
    /// The A* heuristic's weight times this: above 1 the search heads for its goal sooner and expands fewer states,
    /// for slightly longer paths.
    pub heuristic_scale: f64,
    /// No work budget for the endgame (its rounds alone bound it); the golden tests route so.
    pub untimed_endgame: bool,
}

impl<'a> RouteProblem<'a> {
    pub fn new(
        plan: &'a ProductionPlan,
        config: &'a RunConfiguration,
        tuning: &'a RouteTuning,
        placement: &'a Placement,
    ) -> Self {
        RouteProblem {
            plan,
            config,
            tuning,
            placement,
            obstacles: vec![],
            tile_bias: HashMap::new(),
            belt_bias: HashMap::new(),
            warm_history: None,
            endgame_seed: 0,
            no_tunnel: vec![],
            pipe_obstacles: vec![],
            no_belt_tunnel: vec![],
            no_belt_ug_ends: vec![],
            deadline: None,
            soft_deadline: None,
            negotiation_deadline: None,
            net_guides: HashMap::new(),
            guide_cell: 4,
            guide_penalty: 4.0,
            guide_bound: 3,
            heuristic_scale: 1.0,
            untimed_endgame: false,
        }
    }
}

fn past(t: Option<Instant>) -> bool {
    t.is_some_and(|t| Instant::now() >= t)
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RouteStats {
    pub belts: i32,
    pub undergrounds: i32,
    pub inserters: i32,
}

/// One routed chain, for refitting the placer's q(k): terminals, half-perimeter, belt tiles used.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ChainStat {
    pub item: String,
    pub terminals: i32,
    pub hpwl: i32,
    pub tiles: i32,
}

#[derive(Clone, Debug)]
pub struct RouteResult {
    pub success: bool,
    /// Machines, fluid pipes and everything routed; no poles. Best effort when not successful.
    pub entities: Vec<PlacedEntity>,
    pub iterations: i32,
    pub overuse: i32,
    /// History cost per box tile with any, for the placer's feedback term (row-major order).
    pub history: IndexMap<Tile, f64>,
    pub raw_history: Vec<f32>,
    pub failed_nets: Vec<i32>,
    pub sources: Vec<SourceSpec>,
    /// Where products leave the block (output ports).
    pub outputs: Vec<OutputSpec>,
    /// Tiles still in conflict when routing ended (empty on success).
    pub conflicts: Vec<Tile>,
    /// Connection tiles of unrouted fluid nets that no pipe could reach (empty on success).
    pub unreached: Vec<Tile>,
    /// Up to 40 conflict tiles with the plan nets (items, fluids) that meet there, for progress output.
    pub conflict_nets: IndexMap<Tile, Vec<i32>>,
    pub di: Vec<DiLink>,
    pub stats: RouteStats,
    /// Belt chains after splitting nets.
    pub chains: i32,
    pub chain_stats: Vec<ChainStat>,
    pub millis: i64,
    pub log: Vec<String>,
}

/// A chain's share of a plan terminal. Nets with many inserter visits (or more flow than one belt) are split into
/// several chains after direct insertion, so one producer may feed two chains.
struct Vt {
    id: usize,
    /// The plan terminal (its id, the index in the plan's terminals).
    base: usize,
    rate: f64,
    k: i32,
    net: usize,
    /// Which of its chain's items this is: 0, or 1 for the second item of a shared belt (its lane).
    slot: usize,
    /// Where a share of a producer split over chains drops among its chain's producers of the item: 0 anywhere (not
    /// split), 1 after those (its producer's largest share), 2 after those and the largest shares too.
    rank: i32,
    /// The chain's biggest consumer, visited after its other consumers (route.last_user_below).
    last: bool,
}

#[derive(Clone)]
struct RNet {
    idx: usize,
    plan_id: i32,
    item: String,
    terms: Vec<usize>,
    port_tiles: Vec<i32>,
    port_out: Vec<i32>,
    hpwl: i32,
    source_rate: f64,
    /// Output port: candidate edge tiles, their outward direction (-1: any), and this chain's share of the output.
    out_tiles: Vec<i32>,
    out_out: Vec<i32>,
    out_rate: f64,
    /// Second item of a shared belt (right lane; [item] takes the left lane), and its port rate.
    item2: Option<String>,
    source_rate2: f64,
    /// Plan ports this chain starts from and ends at (-1: none), for telling ports of one item apart.
    src_port: i32,
    out_port: i32,
    /// Plan port of [item2] on a shared belt (-1: none).
    src_port2: i32,
}

/// One chain's route.
#[derive(Clone, Default)]
pub(crate) struct Routed {
    belts: Vec<i32>, // tile * 4 + dir
    ug_in: Vec<i32>,
    ug_out: Vec<i32>,
    /// Tier of each underground pair (0 main, 1 weaving), parallel to [ug_in] and [ug_out].
    ug_tier: Vec<i32>,
    chans: Vec<i32>,  // tier * 2N + axis * N + tile
    claims: Vec<i32>, // option ids
    /// Per claim, the tile kept free beside its inserter for a heat pipe (Aquilo), or -1.
    heat_slots: Vec<i32>,
    /// Where the chain's leaves point (the final head, and heads left behind by branches): tile * 4 + dir.
    dead_ends: Vec<i32>,
    /// Splitters inserted for branches: [trunk tile, branch tile, direction].
    splitters: Vec<[i32; 3]>,
    /// Tiles kept free of this net (where a leaf points).
    reserved: Vec<i32>,
    /// Belts placed once every producer was visited; branches may start from these on.
    branch_from_belt: i32,
    source_tile: i32,
    /// Edge tile where the chain leaves the block (output port), or -1.
    out_tile: i32,
    ok: bool,
    tiles: Vec<i32>, // every tile this net occupies
}

impl Routed {
    fn new() -> Self {
        Routed { branch_from_belt: -1, source_tile: -1, out_tile: -1, ..Default::default() }
    }
}

#[derive(Clone)]
struct Start {
    state: i32,
    g: f32,
    opt: i32,
}

/// A committed leg, for taking it back ([PathFinder::route_net_from]'s backtracking).
struct LegRec {
    starts: Vec<Start>,
    leg1: bool,
    belts: usize,
    ug_in: usize,
    ug_out: usize,
    chans: usize,
    claims: usize,
    tiles: usize,
    source_tile: i32,
    banned: HashSet<i32>,
    done: i32,
    splitters: usize,
    dead_ends: usize,
    reserved: usize,
    branch_from_belt: i32,
    lanes: [f64; 2],
}

/// A chain's pass-through output waiting for the consumers its one-belt input port feeds
/// ([PathFinder::build_general_chains]).
struct Pending {
    parts: Vec<EffectiveTerminal>,
    src_rate: f64,
    out: EffectiveTerminal,
    out_rate: f64,
}

fn ceil_div(a: i32, b: i32) -> i32 {
    (a + b - 1) / b
}

/// The mean: the sum in order over the count (NaN when empty).
fn average(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut n = 0usize;
    let s = xs.into_iter().fold(0.0, |a, b| {
        n += 1;
        a + b
    });
    s / n as f64
}

/// Index of the first largest value (doubles compared by `total_cmp`).
fn first_max_by<T>(xs: &[T], mut key: impl FnMut(&T) -> f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, x) in xs.iter().enumerate() {
        let v = key(x);
        if best.is_none_or(|(_, b)| b.total_cmp(&v).is_lt()) {
            best = Some((i, v));
        }
    }
    best.map(|b| b.0)
}

/// Index of the first smallest value (doubles compared by `total_cmp`).
fn first_min_by<T>(xs: &[T], mut key: impl FnMut(&T) -> f64) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (i, x) in xs.iter().enumerate() {
        let v = key(x);
        if best.is_none_or(|(_, b)| v.total_cmp(&b).is_lt()) {
            best = Some((i, v));
        }
    }
    best.map(|b| b.0)
}

fn role_letter(r: Role) -> &'static str {
    match r {
        Role::Producer => "P",
        Role::Consumer => "C",
        Role::Sink => "S",
        Role::Source => "S",
        Role::Output => "O",
    }
}

/// Stage 3: negotiated-congestion belt routing. See the module documentation.
pub struct PathFinder<'a> {
    pub(crate) p: &'a RouteProblem<'a>,
    pub(crate) g: Arc<GameTables>,
    pub(crate) plan: &'a ProductionPlan,
    pub(crate) config: &'a RunConfiguration,
    pub(crate) tun: &'a RouteTuning,
    pub(crate) w: i32,
    pub(crate) h: i32,
    pub(crate) dims: GridDims,
    /// Tiles of the grid (the box and its margin).
    pub(crate) n: i32,
    fw: i32,
    tier: BeltTier,
    max_j: i32,
    ug_allowed: bool,
    /// Tiles undergrounds may not pass under ([RouteProblem::no_tunnel]).
    pub(crate) no_tunnel: Vec<bool>,
    /// [RouteProblem::pipe_obstacles].
    pub(crate) pipe_blocked: Vec<bool>,
    no_belt_tunnel: Vec<bool>,
    no_belt_ug_end: Vec<bool>,
    /// Weaving tier (B5): its undergrounds have their own channels, so they pass under the main tier's.
    weave: Option<BeltTier>,
    max_jw: i32,
    /// Channels: tier * 2N + axis * N + tile (tier 0 main, 1 weaving).
    ch: i32,
    /// The net being routed may use the weaving tier (its flow fits that tier's belts).
    weave_ok: bool,
    pub(crate) log: Vec<String>,
    /// Overuse (+ unrouted penalty) after each iteration.
    pub trace: Vec<i32>,

    pub(crate) d_idx: [i32; 4],
    pub(crate) d_x: [i32; 4],
    pub(crate) d_y: [i32; 4],

    // ---- static tile data ----
    /// -2: never; -1: any net; n >= 0: only net index n (fixed ports).
    pub(crate) allow_net: Vec<i32>,
    pub(crate) pin_count: Vec<i32>,
    pub(crate) bias: Vec<f32>,
    belt_bias: Vec<f32>,

    // ---- terminals and options ----
    eff: HashMap<i32, EffectiveTerminal>,
    pub di: Vec<DiLink>,
    vts: Vec<Vt>,
    term_net: Vec<usize>,
    term_k: Vec<i32>,
    need: Vec<i32>,
    term_opts: Vec<Vec<i32>>,
    sink_k: HashMap<i32, i32>,
    /// Terminal visiting order of each chain's last successful route; reroutes follow it (VPR keeps net topology too).
    net_order: Vec<Option<Vec<usize>>>,
    /// The chain's order while routing, and the leg's target terminal (-1: any claimable one).
    order: Option<Vec<usize>>,
    leg_target: i32,
    options: Vec<AccessOption>,
    opt_belt: Vec<i32>,
    opt_ins: Vec<i32>,
    opt_term: Vec<usize>,
    opt_long: Vec<bool>,
    at_belt_start: Vec<usize>,
    at_belt_list: Vec<i32>,
    /// Sink terminal -> its options, by terminal id ([solve_sinks] goes through them in that order).
    sink_options: BTreeMap<i32, Vec<AccessOption>>,

    nets: Vec<Rc<RNet>>,
    /// Chains that are a machine's own return loop (a catalyst's output back to its own input).
    loop_nets: HashSet<usize>,

    // ---- dynamic congestion state ----
    pub(crate) occ_tile: Vec<i32>,
    occ_belt: Vec<i32>,
    /// Chain ends pointing into each tile: total, and per direction they point (tile * 4 + dir).
    dead_end_at: Vec<i32>,
    dead_end_dir: Vec<i32>,
    /// Belt-family entities on each tile that take items moving in each direction (tile * 4 + dir).
    belt_accept: Vec<i32>,
    occ_chan: Vec<i32>,
    pub(crate) hist: Vec<f32>,
    hist_chan: Vec<f32>,
    pub(crate) p_fac: f32,

    routed: Vec<Option<Rc<Routed>>>,
    /// (inserter option, chest tile).
    sink_claims: Vec<(AccessOption, Tile)>,

    // ---- per-net own markers ----
    own_stamp: Vec<i32>,
    own_belt_stamp: Vec<i32>,
    own_chan_stamp: Vec<i32>,
    /// Direction of this net's belt or underground exit on a tile (valid where own_belt_stamp matches); -1 on an
    /// underground entrance, which feeds nothing in front of it.
    own_dir: Vec<i32>,
    /// The leg being searched heads for the output port (every terminal is served), or on a sushi loop back into the
    /// chain's start.
    output_leg: bool,
    /// The chain being routed is a sushi loop: its last leg runs back into its first belt ([loop_start]), and it has
    /// no branches or dead-end stubs (every item must pass every machine, and go round again).
    closing: bool,
    /// A sushi loop's first belt state (its leg 1 start), or -1.
    loop_start: i32,
    out_dir_at: Vec<i32>,
    /// Branch start tile -> trunk tile the splitter goes on, for the current search.
    branch_from: HashMap<i32, i32>,
    stamp: i32,
    cur: i32,

    // ---- A* working arrays ----
    s_count: i32,
    pub(crate) g_arr: Vec<f32>,
    pub(crate) par: Vec<i32>,
    pub(crate) seen_gen: Vec<i32>,
    pub(crate) closed_gen: Vec<i32>,
    pub(crate) gen: i32,
    pub(crate) heap: MinHeap,
    dist: Vec<i32>,
    pub(crate) goal_stamp: Vec<i32>,
    pub(crate) goal_gen: i32,
    res_stamp: Vec<i32>,
    start_stamp: Vec<i32>,
    path_stamp: Vec<i32>,
    path_first: Vec<i32>,
    forbid_stamp: Vec<i32>,
    forbid_gen: i32,
    path_chan_stamp: Vec<i32>,
    path_gen: i32,
    start_opt: Vec<i32>,
    done_state: Vec<i32>,
    done_opt: Vec<i32>,
    /// Dead-end splitter stub tile of each done entry (B14), or -1: the goal option picks from that tile.
    done_stub: Vec<i32>,
    /// Tiles beside an option's belt tile, where a dead-end splitter stub could reach it (B14).
    stub_stamp: Vec<i32>,
    /// Dead-end splitter pickups (B14): a splitter on a straight belt whose second half leads nowhere.
    stubs_on: bool,
    /// Aquilo: each inserter keeps a tile beside it for a heat pipe; belts and inserters there are conflicts.
    heat_on: bool,
    /// Names of the plan's mixed belts (sushi): their producers' inserters take every product that goes there.
    mixed_names: HashSet<String>,
    /// Names of the plan's sushi belts (ProductionPlan::sushi): one chain each, past every producer before any
    /// consumer (which takes its own items through a filtered inserter), closed into a loop.
    sushi_names: HashSet<String>,
    occ_heat: Vec<i32>,
    /// Heat lattice rows (heat pipes laid first): an inserter beside one needs no slot of its own.
    heat_row: Vec<bool>,
    heat_wall_cost: f32,
    min_step: f32,
    pub(crate) h_weight: f32,
    pub expansions: i64,

    // ---- chain order ----
    /// Items/s on the chain at its current head: supply dropped so far minus what consumers took (per item slot).
    surplus: [f64; 2],
    /// The chain being routed carries two items, one per lane (slot 0 left, slot 1 right).
    paired: bool,
    /// Chains that still visit their biggest consumer last (one that cannot route so drops it).
    user_last: Vec<bool>,
    /// Chains that still order split producers' shares after their other producers.
    order_last: Vec<bool>,
    /// Items/s on each lane of the chain at its head (0 left, 1 right of the belt's heading).
    lane_load: [f64; 2],

    // ---- global routing's corridors (RouteProblem::net_guides) ----
    guide_stamp: Vec<i32>,
    guide_gen: i32,
    guided: bool,
    guide_pen: f32,
    bound_stamp: Vec<i32>,
    bounded: bool,

    /// Goal tiles when there are few of them: the heuristic is the distance to the nearest, no transform.
    goal_list: [i32; 16],
    goal_count: usize,
    few_goals: bool,

    /// Fluid nets routed as pipes ("pipes" mode); created once the static grids exist.
    pub(crate) pipes: Option<PipeRouter>,
}

/// Marks tiles of [tiles] in a grid of [dims].
fn grid_flags(dims: &GridDims, tiles: &[Tile]) -> Vec<bool> {
    let mut a = vec![false; (dims.full_w * dims.full_h) as usize];
    for t in tiles {
        if dims.in_full(t.x, t.y) {
            a[dims.idx(t.x, t.y) as usize] = true;
        }
    }
    a
}

impl<'a> PathFinder<'a> {
    pub fn new(p: &'a RouteProblem<'a>) -> Self {
        let g = game();
        let plan = p.plan;
        let config = p.config;
        let tun = p.tuning;
        let (w, h) = (p.placement.w, p.placement.h);
        let dims = GridDims::new(w, h, MARGIN);
        let n = dims.size;
        let fw = dims.full_w;
        let tier = g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
        let max_j = tier.max_underground_gap + 1;
        let weave = config.weave_in(&g);
        let max_jw = weave.as_ref().map(|t| t.max_underground_gap).unwrap_or(-1) + 1;
        let nu = n as usize;
        let heat_on = config.heat.mode != "off";
        let mut heat_row = vec![false; nu];
        for t in heat_lattice_tiles(config, w, h) {
            if dims.in_full(t.x, t.y) {
                heat_row[dims.idx(t.x, t.y) as usize] = true;
            }
        }
        let mut pf = PathFinder {
            p,
            g: g.clone(),
            plan,
            config,
            tun,
            w,
            h,
            n,
            fw,
            tier,
            max_j,
            ug_allowed: config.trick("B2"),
            no_tunnel: grid_flags(&dims, &p.no_tunnel),
            pipe_blocked: grid_flags(&dims, &p.pipe_obstacles),
            no_belt_tunnel: grid_flags(&dims, &p.no_belt_tunnel),
            no_belt_ug_end: grid_flags(&dims, &p.no_belt_ug_ends),
            weave,
            max_jw,
            ch: 4 * n,
            weave_ok: false,
            log: vec![],
            trace: vec![],
            d_idx: [-fw, 1, fw, -1],
            d_x: [0, 1, 0, -1],
            d_y: [-1, 0, 1, 0],
            allow_net: vec![-2; nu],
            pin_count: vec![0; nu],
            bias: vec![0.0; nu],
            belt_bias: vec![0.0; nu],
            eff: HashMap::new(),
            di: vec![],
            vts: vec![],
            term_net: vec![],
            term_k: vec![],
            need: vec![],
            term_opts: vec![],
            sink_k: HashMap::new(),
            net_order: vec![],
            order: None,
            leg_target: -1,
            options: vec![],
            opt_belt: vec![],
            opt_ins: vec![],
            opt_term: vec![],
            opt_long: vec![],
            at_belt_start: vec![],
            at_belt_list: vec![],
            sink_options: BTreeMap::new(),
            nets: vec![],
            loop_nets: HashSet::new(),
            occ_tile: vec![0; nu],
            occ_belt: vec![0; nu],
            dead_end_at: vec![0; nu],
            dead_end_dir: vec![0; nu * 4],
            belt_accept: vec![0; nu * 4],
            occ_chan: vec![0; nu * 4],
            hist: vec![0.0; nu],
            hist_chan: vec![0.0; nu * 4],
            p_fac: tun.p_fac_first as f32,
            routed: vec![],
            sink_claims: vec![],
            own_stamp: vec![0; nu],
            own_belt_stamp: vec![0; nu],
            own_chan_stamp: vec![0; nu * 4],
            own_dir: vec![0; nu],
            output_leg: false,
            closing: false,
            loop_start: -1,
            out_dir_at: vec![0; nu],
            branch_from: HashMap::new(),
            stamp: 0,
            cur: -1,
            s_count: n * 8,
            g_arr: vec![0.0; nu * 8],
            par: vec![0; nu * 8],
            seen_gen: vec![0; nu * 8],
            closed_gen: vec![0; nu * 8],
            gen: 0,
            heap: MinHeap::new(4096),
            dist: vec![0; nu],
            goal_stamp: vec![0; nu],
            goal_gen: 0,
            res_stamp: vec![0; nu],
            start_stamp: vec![0; nu],
            path_stamp: vec![0; nu],
            path_first: vec![0; nu],
            forbid_stamp: vec![0; nu * 8],
            forbid_gen: 0,
            path_chan_stamp: vec![0; nu * 2],
            path_gen: 0,
            start_opt: vec![-1; nu],
            done_state: vec![],
            done_opt: vec![],
            done_stub: vec![],
            stub_stamp: vec![0; nu],
            // A stub holds what spoils there.
            stubs_on: config.trick("B14") && config.spoilage.mode == "off",
            heat_on,
            mixed_names: plan.mixed.values().cloned().collect(),
            sushi_names: plan.sushi.values().cloned().collect(),
            occ_heat: vec![0; nu],
            heat_row,
            heat_wall_cost: tun.heat_wall_cost as f32,
            min_step: 0.0,
            h_weight: (tun.heuristic_weight * p.heuristic_scale) as f32,
            expansions: 0,
            surplus: [0.0; 2],
            paired: false,
            user_last: vec![],
            order_last: vec![],
            lane_load: [0.0; 2],
            guide_stamp: vec![0; nu],
            guide_gen: 0,
            guided: false,
            guide_pen: p.guide_penalty as f32,
            bound_stamp: vec![0; nu],
            bounded: false,
            goal_list: [0; 16],
            goal_count: 0,
            few_goals: false,
            pipes: None,
            dims,
        };
        pf.init();
        pf
    }

    #[inline]
    fn idx(&self, t: Tile) -> i32 {
        self.dims.idx(t.x, t.y)
    }

    #[inline]
    fn in_grid(&self, t: i32) -> bool {
        t >= 0 && t < self.n
    }

    fn role(&self, v: usize) -> Role {
        self.plan.terminals[self.vts[v].base].role
    }

    fn machine_of(&self, v: usize) -> Option<i32> {
        self.plan.terminals[self.vts[v].base].machine
    }

    fn item_of(&self, v: usize) -> &str {
        &self.plan.terminals[self.vts[v].base].item
    }

    fn free_tile(&self, t: Tile) -> bool {
        self.dims.in_box(t.x, t.y) && self.allow_net[self.idx(t) as usize] == -1
    }

    fn init(&mut self) {
        let placement = self.p.placement;
        let plan = self.plan;
        let g = self.g.clone();
        // Box tiles are free unless a machine, obstacle or fluid tile sits there.
        for y in 0..self.h {
            for x in 0..self.w {
                let i = self.dims.idx(x, y) as usize;
                self.allow_net[i] = -1;
            }
        }
        let machine_rects: Vec<Rect> = placement.machines.iter().map(|m| placement.rect(plan, m)).collect();
        for r in &machine_rects {
            for t in r.iter_tiles() {
                if self.dims.in_full(t.x, t.y) {
                    let i = self.idx(t) as usize;
                    self.allow_net[i] = -2;
                }
            }
        }
        // A recycler puts its results onto a belt in front of its output end: nothing goes there.
        for m in &placement.machines {
            if plan.machines[m.id as usize].machine != "recycler" {
                continue;
            }
            for t in recycler_output_tiles(&placement.rect(plan, m), m.rot) {
                if self.dims.in_full(t.x, t.y) {
                    let i = self.idx(t) as usize;
                    self.allow_net[i] = -2;
                }
            }
        }
        // So does any machine with a result tile (Py's wood processing units, extractors, casting units).
        for m in &placement.machines {
            let pm = &plan.machines[m.id as usize];
            if let Some(t) = g.result_tile(&pm.machine, pm.w, pm.h, m.x, m.y, m.rot.ordinal() as i32, m.mirror) {
                if self.dims.in_full(t.x, t.y) {
                    let i = self.idx(t) as usize;
                    self.allow_net[i] = -2;
                }
            }
        }
        // Used fluid connection tiles hold a pipe end; belts never go there.
        for m in &placement.machines {
            for c in placement.connections(&g, plan, m) {
                if c.fluid.is_some() && self.dims.in_full(c.tile.x, c.tile.y) {
                    let i = self.idx(c.tile) as usize;
                    self.allow_net[i] = -2;
                }
            }
        }
        for t in &self.p.obstacles {
            if self.dims.in_full(t.x, t.y) {
                let i = self.idx(*t) as usize;
                self.allow_net[i] = -2;
            }
        }
        for (t, v) in &self.p.tile_bias {
            if self.dims.in_full(t.x, t.y) {
                let i = self.idx(*t) as usize;
                self.bias[i] = *v as f32;
            }
        }
        for (t, v) in &self.p.belt_bias {
            if self.dims.in_full(t.x, t.y) {
                let i = self.idx(*t) as usize;
                self.belt_bias[i] = *v as f32;
            }
        }
        if let Some(wh) = &self.p.warm_history {
            let k = wh.len().min(self.n as usize);
            self.hist[..k].copy_from_slice(&wh[..k]);
        }
        for r in &machine_rects {
            for side in Dir::ALL {
                for t in r.side_tiles(side, 1) {
                    if self.dims.in_full(t.x, t.y) {
                        let i = self.idx(t) as usize;
                        self.pin_count[i] += 1;
                    }
                }
            }
        }

        // Direct insertion claims gap tiles before anything else.
        let di = assign_direct_insertion(&g, plan, placement, self.config, &|t| self.free_tile(t));
        for link in &di {
            for t in &link.tiles {
                let i = self.idx(*t) as usize;
                self.allow_net[i] = -2;
            }
        }
        self.eff = effective_terminals(&g, plan, &di, self.config);
        self.di = di;

        // Nets that still have a producer side and a consumer side, split into chains where needed.
        let rect_of: HashMap<i32, Rect> = placement.machines.iter().map(|m| (m.id, placement.rect(plan, m))).collect();
        let drop_rate = belt_drop_rate(&g, self.config);
        let belt_cap = self.tier.throughput * self.tun.chain_belt_share;
        for net in plan.belt_nets() {
            self.chains_of_net(net, &rect_of, drop_rate, belt_cap);
        }
        self.keep_producers_whole(drop_rate, belt_cap);
        self.mark_last_users();
        if self.config.lane_sharing || plan.ports.iter().any(|p| p.pair_with >= 0) {
            self.pair_chains();
        }
        let nn = self.nets.len();
        self.routed = vec![None; nn];
        self.net_order = vec![None; nn];
        self.user_last = vec![true; nn];
        self.order_last = vec![true; nn];
        self.term_net = self.vts.iter().map(|v| v.net).collect();
        self.term_k = self.vts.iter().map(|v| v.k).collect();
        self.need = vec![0; self.vts.len()];
        self.term_opts = vec![vec![]; self.vts.len()];

        // Access options for chain terminals, sink options for sinks.
        let mut opts: Vec<AccessOption> = Vec::new();
        let mut opt_vt: Vec<usize> = Vec::new();
        for v in 0..self.vts.len() {
            let m = self.machine_of(v);
            let pm = placement.machines.iter().find(|pm| Some(pm.id) == m).expect("chain terminal's machine");
            let rect = placement.rect(plan, pm);
            let t = &plan.terminals[self.vts[v].base];
            let mut list = Vec::new();
            for o in access_options(&g, t, self.vts[v].k, self.vts[v].rate, &rect, self.config, &|t| self.free_tile(t))
            {
                list.push(opts.len() as i32);
                opts.push(o);
                opt_vt.push(v);
            }
            self.term_opts[v] = list;
        }
        for t in &plan.terminals {
            if t.role != Role::Sink {
                continue;
            }
            let Some(e) = self.eff.get(&t.id) else { continue };
            self.sink_k.insert(t.id, e.k);
            let pm = placement.machines.iter().find(|pm| Some(pm.id) == t.machine).expect("sink's machine");
            let o = access_options(&g, t, e.k, e.rate, &placement.rect(plan, pm), self.config, &|t| self.free_tile(t));
            self.sink_options.insert(t.id, o);
        }
        self.opt_belt = opts.iter().map(|o| self.idx(o.belt_tile)).collect();
        self.opt_ins = opts.iter().map(|o| self.idx(o.ins_tile)).collect();
        self.opt_term = opt_vt;
        self.opt_long = opts.iter().map(|o| o.long).collect();
        self.options = opts;
        // CSR index belt tile -> options.
        let nu = self.n as usize;
        let mut counts = vec![0usize; nu + 1];
        for &b in &self.opt_belt {
            counts[b as usize + 1] += 1;
        }
        for i in 0..nu {
            counts[i + 1] += counts[i];
        }
        let mut fill = counts.clone();
        let mut list = vec![0i32; self.options.len()];
        for (o, &b) in self.opt_belt.iter().enumerate() {
            list[fill[b as usize]] = o as i32;
            fill[b as usize] += 1;
        }
        self.at_belt_start = counts;
        self.at_belt_list = list;

        let mj = self.max_j.max(self.max_jw);
        let ug_step = ((2.0 * self.tun.belt_base + self.tun.ug_penalty + self.tun.ug_penalty_per_tile * mj as f64)
            / (mj + 1) as f64) as f32;
        self.min_step =
            if self.ug_allowed { (self.tun.belt_base as f32).min(ug_step) } else { self.tun.belt_base as f32 };
    }

    /// Machine rectangle centre of plan terminal [t] (as doubles).
    fn center(rect_of: &HashMap<i32, Rect>, plan: &ProductionPlan, t: usize) -> (f64, f64) {
        let r = &rect_of[&plan.terminals[t].machine.expect("a machine terminal")];
        (r.x as f64 + r.w as f64 / 2.0, r.y as f64 + r.h as f64 / 2.0)
    }

    fn is_ring1(&self, t: Tile) -> bool {
        !self.dims.in_box(t.x, t.y) && t.x >= -1 && t.y >= -1 && t.x <= self.w && t.y <= self.h
    }

    /// Candidate tiles of plan port [port] in this box, each with the direction that points out (or none).
    fn port_tiles_of(&self, port: i32) -> Vec<(Tile, Option<Dir>)> {
        port_candidates(&self.plan.ports[port as usize].specs, self.w, self.h, true)
            .into_iter()
            .filter(|(t, _)| self.dims.in_full(t.x, t.y) && (self.dims.in_box(t.x, t.y) || self.is_ring1(*t)))
            .collect()
    }

    /// The chains of one belt net (see [init]).
    fn chains_of_net(&mut self, net: &Net, rect_of: &HashMap<i32, Rect>, drop_rate: f64, belt_cap: f64) {
        let plan = self.plan;
        let g = self.g.clone();
        let center = |t: usize| Self::center(rect_of, plan, t);
        let ts: Vec<EffectiveTerminal> = net.terminals.iter().filter_map(|t| self.eff.get(t).cloned()).collect();
        let term = |e: &EffectiveTerminal| &plan.terminals[e.base];
        let mut consumers: Vec<EffectiveTerminal> =
            ts.iter().filter(|e| term(e).role == Role::Consumer && term(e).machine.is_some()).cloned().collect();
        let mut producers: Vec<EffectiveTerminal> =
            ts.iter().filter(|e| term(e).role == Role::Producer).cloned().collect();
        // A machine that gives back some of what it takes (Py's catalysts) first gets its own return loop: a chain from
        // its output of the item to its own input, as much as it gives back and takes. Only the rest of its need comes
        // from the item's other belts, through an inserter that works only while the loop is empty (route loop gates).
        // (Not on a mixed or sushi belt: a machine there puts some items on and takes others off.)
        let sushi = self.sushi_names.contains(&net.item);
        if !self.mixed_names.contains(&net.item) && !sushi {
            // The last producer of a machine wins.
            let mut makers: IndexMap<i32, EffectiveTerminal> = IndexMap::new();
            for pr in producers.iter().filter(|e| term(e).machine.is_some()) {
                makers.insert(term(pr).machine.unwrap(), *pr);
            }
            let loopers: Vec<EffectiveTerminal> =
                consumers.iter().filter(|c| makers.contains_key(&term(c).machine.unwrap())).cloned().collect();
            for c in loopers {
                let pr = makers[&term(&c).machine.unwrap()];
                let own = jmin(c.rate, pr.rate);
                if own <= 1e-9 {
                    continue;
                }
                let pick_rate = best_inserter_rate(&g, self.config, true, false);
                self.loop_nets.insert(self.nets.len());
                self.add_chain(
                    net,
                    vec![
                        EffectiveTerminal { base: c.base, rate: own, k: inserter_count(own, pick_rate) },
                        EffectiveTerminal { base: pr.base, rate: own, k: inserter_count(own, drop_rate) },
                    ],
                    None,
                    0.0,
                    None,
                    0.0,
                    rect_of,
                );
                consumers = consumers
                    .into_iter()
                    .filter_map(|t| {
                        if t.base != c.base {
                            Some(t)
                        } else {
                            let r = t.rate - own;
                            (r > 1e-9).then(|| EffectiveTerminal {
                                base: t.base,
                                rate: r,
                                k: inserter_count(r, pick_rate),
                            })
                        }
                    })
                    .collect();
                producers = producers
                    .into_iter()
                    .filter_map(|t| {
                        if t.base != pr.base {
                            Some(t)
                        } else {
                            let r = t.rate - own;
                            (r > 1e-9).then(|| EffectiveTerminal {
                                base: t.base,
                                rate: r,
                                k: inserter_count(r, drop_rate),
                            })
                        }
                    })
                    .collect();
            }
        }
        let source = ts.iter().find(|e| term(e).role == Role::Source).cloned();
        let output = ts.iter().find(|e| term(e).role == Role::Output).cloned();
        if (consumers.is_empty() && output.is_none()) || (producers.is_empty() && source.is_none()) {
            return;
        }
        let sources: Vec<EffectiveTerminal> = ts.iter().filter(|e| term(e).role == Role::Source).cloned().collect();
        let outputs: Vec<EffectiveTerminal> = ts.iter().filter(|e| term(e).role == Role::Output).cloned().collect();
        let single = sources.iter().chain(outputs.iter()).any(|e| plan.ports[term(e).port.unwrap() as usize].single);
        if single || sources.len() > 1 || outputs.len() > 1 || (!sources.is_empty() && !producers.is_empty()) {
            let pick = best_inserter_rate(&g, self.config, true, false);
            self.build_general_chains(net, consumers, producers, sources, outputs, rect_of, drop_rate, pick, belt_cap);
            return;
        }
        let visits: i32 = consumers.iter().map(|e| e.k).sum::<i32>() + producers.iter().map(|e| e.k).sum::<i32>();
        let flow = ksum(consumers.iter().map(|e| e.rate)) + output.as_ref().map(|o| o.rate).unwrap_or(0.0);
        // Every chain starts on its own port tile (and ends on one at an output port): a port narrower than the visits
        // would split into gets fewer, longer chains, which branch with splitters instead.
        let room =
            source.as_ref().map(|s| self.port_tiles_of(term(s).port.unwrap()).len() as i32).unwrap_or(i32::MAX).min(
                output.as_ref().map(|o| self.port_tiles_of(term(o).port.unwrap()).len() as i32).unwrap_or(i32::MAX),
            );
        let g0 =
            ceil_div(visits, self.tun.max_chain_visits).min(room).max((flow / belt_cap - 1e-9).ceil() as i32).max(1);
        // Each chain ends at the output port when there is one, so chains need not have consumers. A sushi belt is one
        // chain: every item on it passes every consumer.
        let gn = if sushi {
            1
        } else if output.is_some() {
            g0
        } else {
            g0.min(consumers.len() as i32)
        };
        let out_rate = output.as_ref().map(|o| o.rate).unwrap_or(0.0);
        let groups: Vec<Vec<EffectiveTerminal>> = if consumers.len() as i32 >= gn {
            self.group_within(&consumers, gn, &center, &|n| out_rate / n as f64)
        } else {
            let mut v: Vec<Vec<EffectiveTerminal>> = consumers.iter().map(|c| vec![*c]).collect();
            for _ in 0..(gn - consumers.len() as i32) {
                v.push(vec![]);
            }
            v
        };
        let out_share = out_rate / groups.len() as f64;
        let out_cands: Vec<(Tile, Option<Dir>)> = match &output {
            Some(o) => self.port_tiles_of(term(o).port.unwrap()),
            None => vec![],
        };

        let mut remaining: Vec<(EffectiveTerminal, f64)> = producers.iter().map(|p| (*p, p.rate)).collect();
        for group in &groups {
            let idx = self.nets.len();
            let demand = ksum(group.iter().map(|e| e.rate)) + out_share;
            let mut members: Vec<Vt> = Vec::new();
            for c in group {
                members.push(Vt {
                    id: self.vts.len() + members.len(),
                    base: c.base,
                    rate: c.rate,
                    k: c.k,
                    net: idx,
                    slot: 0,
                    rank: 0,
                    last: false,
                });
            }
            if source.is_none() {
                // Nearest producers with spare output supply this chain (around its consumers, else all producers).
                let around: Vec<usize> = if !group.is_empty() {
                    group.iter().map(|e| e.base).collect()
                } else {
                    let left: Vec<usize> = remaining.iter().filter(|(_, v)| *v > 1e-9).map(|(e, _)| e.base).collect();
                    if left.is_empty() {
                        producers.iter().map(|e| e.base).collect()
                    } else {
                        left
                    }
                };
                let gx = average(around.iter().map(|&b| center(b).0));
                let gy = average(around.iter().map(|&b| center(b).1));
                // A sushi belt takes every producer whole: a consumer's item comes only from its own makers.
                let (takes, left) = if sushi {
                    (producers.iter().map(|p| (*p, p.rate, p.k)).collect(), 0.0)
                } else {
                    self.lane_takes(demand, &mut remaining, drop_rate, &|rem: &[(EffectiveTerminal, f64)]| {
                        let cands: Vec<usize> = (0..rem.len()).filter(|&i| rem[i].1 > 1e-9).collect();
                        first_min_by(&cands, |&i| {
                            let (x, y) = center(rem[i].0.base);
                            (x - gx).abs() + (y - gy).abs()
                        })
                        .map(|k| cands[k])
                    })
                };
                // A producer whose whole spare goes here in one piece keeps its k; a share gets its own count.
                for (pr, take, k) in takes {
                    let kk = if (take - pr.rate).abs() < 1e-9 && k <= pr.k { pr.k } else { k };
                    members.push(Vt {
                        id: self.vts.len() + members.len(),
                        base: pr.base,
                        rate: take,
                        k: kk,
                        net: idx,
                        slot: 0,
                        rank: 0,
                        last: false,
                    });
                }
                if left > 1e-6 {
                    self.log.push(format!("net {} ({}): chain short of {}/s supply", net.id, net.item, fixed(left, 2)));
                }
            }
            let ids: Vec<usize> = members.iter().map(|m| m.id).collect();
            let member_machines: Vec<i32> = members.iter().filter_map(|m| plan.terminals[m.base].machine).collect();
            self.vts.extend(members);
            let mut port_tiles: Vec<i32> = vec![];
            let mut port_out: Vec<i32> = vec![];
            if let Some(s) = &source {
                let cands = self.port_tiles_of(term(s).port.unwrap());
                port_tiles = cands.iter().map(|(t, _)| self.idx(*t)).collect();
                port_out = cands.iter().map(|(_, o)| o.map(|d| d.ordinal() as i32).unwrap_or(-1)).collect();
                for (t, out) in &cands {
                    let i = self.idx(*t) as usize;
                    // Fixed ports (no outward edge) belong to this chain alone; edge segments stay shared.
                    if out.is_none() && (self.allow_net[i] != -2 || !self.dims.in_box(t.x, t.y)) {
                        self.allow_net[i] = idx as i32;
                    }
                }
            }
            for (t, out) in &out_cands {
                let i = self.idx(*t) as usize;
                if out.is_none() && (self.allow_net[i] != -2 || !self.dims.in_box(t.x, t.y)) {
                    self.allow_net[i] = idx as i32;
                }
            }
            let mut pts: Vec<Tile> = member_machines
                .iter()
                .map(|m| {
                    let r = &rect_of[m];
                    Tile::new(r.x + r.w / 2, r.y + r.h / 2)
                })
                .collect();
            pts.extend(port_tiles.iter().map(|&t| self.dims.tile(t)));
            pts.extend(out_cands.iter().take(1).map(|(t, _)| *t));
            let hpwl = (pts.iter().map(|t| t.x).max().unwrap() - pts.iter().map(|t| t.x).min().unwrap())
                + (pts.iter().map(|t| t.y).max().unwrap() - pts.iter().map(|t| t.y).min().unwrap());
            self.nets.push(Rc::new(RNet {
                idx,
                plan_id: net.id,
                item: net.item.clone(),
                terms: ids,
                port_tiles,
                port_out,
                hpwl,
                source_rate: if source.is_some() { demand } else { 0.0 },
                out_tiles: out_cands.iter().map(|(t, _)| self.idx(*t)).collect(),
                out_out: out_cands.iter().map(|(_, o)| o.map(|d| d.ordinal() as i32).unwrap_or(-1)).collect(),
                out_rate: out_share,
                item2: None,
                source_rate2: 0.0,
                src_port: source.as_ref().map(|s| term(s).port.unwrap()).unwrap_or(-1),
                out_port: output.as_ref().map(|o| term(o).port.unwrap()).unwrap_or(-1),
                src_port2: -1,
            }));
        }
    }

    /// Adds one chain of [net]: its machine terminals (each with this chain's share of the rate and its own inserter
    /// count), and optionally the port it starts from and the port it ends at.
    #[allow(clippy::too_many_arguments)]
    fn add_chain(
        &mut self,
        net: &Net,
        members: Vec<EffectiveTerminal>,
        source: Option<&EffectiveTerminal>,
        source_rate: f64,
        output: Option<&EffectiveTerminal>,
        out_rate: f64,
        rect_of: &HashMap<i32, Rect>,
    ) {
        let plan = self.plan;
        let idx = self.nets.len();
        let mut ids = Vec::new();
        for t in &members {
            let id = self.vts.len();
            self.vts.push(Vt { id, base: t.base, rate: t.rate, k: t.k, net: idx, slot: 0, rank: 0, last: false });
            ids.push(id);
        }
        let src = source.map(|s| self.port_tiles_of(plan.terminals[s.base].port.unwrap())).unwrap_or_default();
        let out = output.map(|o| self.port_tiles_of(plan.terminals[o.base].port.unwrap())).unwrap_or_default();
        for (t, o) in src.iter().chain(out.iter()) {
            let i = self.idx(*t) as usize;
            if o.is_none() && (self.allow_net[i] != -2 || !self.dims.in_box(t.x, t.y)) {
                self.allow_net[i] = idx as i32;
            }
        }
        let mut pts: Vec<Tile> = members
            .iter()
            .filter_map(|t| plan.terminals[t.base].machine)
            .map(|m| {
                let r = &rect_of[&m];
                Tile::new(r.x + r.w / 2, r.y + r.h / 2)
            })
            .collect();
        pts.extend(src.iter().take(1).map(|(t, _)| *t));
        pts.extend(out.iter().take(1).map(|(t, _)| *t));
        let hpwl = if pts.is_empty() {
            0
        } else {
            (pts.iter().map(|t| t.x).max().unwrap() - pts.iter().map(|t| t.x).min().unwrap())
                + (pts.iter().map(|t| t.y).max().unwrap() - pts.iter().map(|t| t.y).min().unwrap())
        };
        let dir_of = |o: &Option<Dir>| o.map(|d| d.ordinal() as i32).unwrap_or(-1);
        self.nets.push(Rc::new(RNet {
            idx,
            plan_id: net.id,
            item: net.item.clone(),
            terms: ids,
            port_tiles: src.iter().map(|(t, _)| self.idx(*t)).collect(),
            port_out: src.iter().map(|(_, o)| dir_of(o)).collect(),
            hpwl,
            source_rate,
            out_tiles: out.iter().map(|(t, _)| self.idx(*t)).collect(),
            out_out: out.iter().map(|(_, o)| dir_of(o)).collect(),
            out_rate,
            item2: None,
            source_rate2: 0.0,
            src_port: source.map(|s| plan.terminals[s.base].port.unwrap()).unwrap_or(-1),
            out_port: output.map(|o| plan.terminals[o.base].port.unwrap()).unwrap_or(-1),
            src_port2: -1,
        }));
    }

    /// Chains of a net with several input or output ports, or with both an input port and producers (a block of a split
    /// factory imports part of an item and makes the rest). Every output port gets chains of its own, fed by the
    /// producers nearest to it; each input port feeds the consumers nearest to it (splitting one consumer between ports
    /// if it has to); producers feed the rest. Chains are split by inserter visits and flow as everywhere else.
    #[allow(clippy::too_many_arguments)]
    fn build_general_chains(
        &mut self,
        net: &Net,
        consumers: Vec<EffectiveTerminal>,
        producers: Vec<EffectiveTerminal>,
        sources: Vec<EffectiveTerminal>,
        outputs: Vec<EffectiveTerminal>,
        rect_of: &HashMap<i32, Rect>,
        drop_rate: f64,
        pick_rate: f64,
        belt_cap: f64,
    ) {
        let plan = self.plan;
        let center = |t: usize| Self::center(rect_of, plan, t);
        let port_of = |e: &EffectiveTerminal| plan.terminals[e.base].port.unwrap();
        let single = |e: &EffectiveTerminal| plan.ports[port_of(e) as usize].single;
        let dist = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let port_center = |this: &Self, e: &EffectiveTerminal| -> (f64, f64) {
            let c: Vec<Tile> = this.port_tiles_of(port_of(e)).into_iter().map(|(t, _)| t).collect();
            if c.is_empty() {
                (this.w as f64 / 2.0, this.h as f64 / 2.0)
            } else {
                (average(c.iter().map(|t| t.x as f64)), average(c.iter().map(|t| t.y as f64)))
            }
        };
        let part = |t: &EffectiveTerminal, rate: f64, per: f64| EffectiveTerminal {
            base: t.base,
            rate,
            k: if (rate - t.rate).abs() < 1e-9 { t.k } else { inserter_count(rate, per) },
        };
        let mut prod_left: Vec<(EffectiveTerminal, f64)> = producers.iter().map(|p| (*p, p.rate)).collect();
        let mut src_left: Vec<(EffectiveTerminal, f64)> = sources.iter().map(|s| (*s, s.rate)).collect();
        let left_of =
            |m: &[(EffectiveTerminal, f64)], e: &EffectiveTerminal| m.iter().find(|x| x.0.base == e.base).unwrap().1;
        fn set_left(m: &mut [(EffectiveTerminal, f64)], e: &EffectiveTerminal, v: f64) {
            m.iter_mut().find(|x| x.0.base == e.base).unwrap().1 = v;
        }
        let from_producers = |this: &mut Self,
                              prod_left: &mut Vec<(EffectiveTerminal, f64)>,
                              amount: f64,
                              at: (f64, f64)|
         -> (Vec<EffectiveTerminal>, f64) {
            let (takes, left) = this.lane_takes(amount, prod_left, drop_rate, &|rem: &[(EffectiveTerminal, f64)]| {
                let cands: Vec<usize> = (0..rem.len()).filter(|&i| rem[i].1 > 1e-9).collect();
                first_min_by(&cands, |&i| dist(center(rem[i].0.base), at)).map(|k| cands[k])
            });
            let parts = takes
                .into_iter()
                .map(|(pr, take, k)| {
                    if (take - pr.rate).abs() < 1e-9 && k <= pr.k {
                        pr
                    } else {
                        EffectiveTerminal { base: pr.base, rate: take, k }
                    }
                })
                .collect();
            (parts, left)
        };
        // Chains for [parts], at most [room] by visits (one per tile of the port they start from).
        let chains_of =
            |this: &Self, parts: &[EffectiveTerminal], room: i32, any_visits: bool| -> Vec<Vec<EffectiveTerminal>> {
                if parts.is_empty() {
                    return vec![];
                }
                let by_visits =
                    if any_visits { 1 } else { ceil_div(parts.iter().map(|e| e.k).sum(), this.tun.max_chain_visits) };
                let gn = by_visits
                    .min(room)
                    .max((ksum(parts.iter().map(|e| e.rate)) / belt_cap - 1e-9).ceil() as i32)
                    .max(1)
                    .min(parts.len() as i32);
                this.group_within(parts, gn, &center, &|_| 0.0)
            };
        let both = |a: &[EffectiveTerminal], b: &[EffectiveTerminal]| -> Vec<EffectiveTerminal> {
            a.iter().chain(b.iter()).cloned().collect()
        };
        // 0. One maker that both feeds consumers here and sends the rest out (no input port): one chain from it past its
        // consumers on to the output port, when that fits one belt.
        let sole_out = if outputs.len() == 1 && outputs[0].rate > 1e-9 { Some(outputs[0]) } else { None };
        if let Some(so) = &sole_out {
            if sources.is_empty()
                && producers.len() == 1
                && !consumers.is_empty()
                && !plan.seed_carriers.contains(&net.item)
                && producers[0].rate <= belt_cap + 1e-9
                && chains_of(self, &both(&consumers, &producers), i32::MAX, false).len() == 1
            {
                self.add_chain(net, both(&consumers, &producers), None, 0.0, Some(so), so.rate, rect_of);
                return;
            }
        }
        // 1. Output ports. An output chain fed from a single-belt input port (an item passing through a block of a
        // factory) waits for step 2: the consumers that port feeds join it, so the port stays one belt.
        let mut pending: IndexMap<usize, Vec<Pending>> = IndexMap::new();
        // An overflow (a 0/s output) is no chain of its own, which nothing would feed: it ends a chain from the
        // producers past the consumers (step 3), taking what they leave.
        let mut overflow_outs: VecDeque<EffectiveTerminal> =
            outputs.iter().filter(|o| o.rate <= 1e-9).cloned().collect();
        // 0b. One input port and makers here, no output but an overflow, all of it on one belt: one chain from the port
        // past every consumer, the makers dropping onto it too (route.port_one_chain).
        let live_src: Vec<&EffectiveTerminal> = sources.iter().filter(|s| s.rate > 1e-9).collect();
        let sole_src = if live_src.len() == 1 { Some(*live_src[0]) } else { None };
        if let Some(ss) = &sole_src {
            if self.tun.port_one_chain
                && !producers.is_empty()
                && !consumers.is_empty()
                && outputs.iter().all(|o| o.rate <= 1e-9)
                && !plan.seed_carriers.contains(&net.item)
                && ss.rate + ksum(producers.iter().map(|e| e.rate)) <= belt_cap + 1e-9
                && chains_of(self, &both(&consumers, &producers), i32::MAX, false).len() == 1
            {
                let o = overflow_outs.pop_front();
                self.add_chain(net, both(&consumers, &producers), Some(ss), ss.rate, o.as_ref(), 0.0, rect_of);
                self.log.push(format!(
                    "net {} ({}): one chain from its input port and its {} makers past {} consumers",
                    net.id,
                    net.item,
                    producers.len(),
                    consumers.len()
                ));
                return;
            }
        }
        // A loop's carrier (Py's barrels) going on to one other block: one chain from every maker here past every user
        // here and on to that port, so whatever the makers have to spare goes on.
        let carrier_out = if outputs.len() == 1
            && plan.seed_carriers.contains(&net.item)
            && outputs[0].rate > 1e-9
            && sources.is_empty()
            && !producers.is_empty()
        {
            Some(outputs[0])
        } else {
            None
        };
        for o in outputs.iter().filter(|o| o.rate > 1e-9 && carrier_out.as_ref().is_none_or(|c| c.base != o.base)) {
            let pieces = if single(o) { 1 } else { 1.max((o.rate / belt_cap - 1e-9).ceil() as i32) };
            for _ in 0..pieces {
                let r = o.rate / pieces as f64;
                let at = port_center(self, o);
                let (parts, missing) = from_producers(self, &mut prod_left, r, at);
                let mut src: Option<EffectiveTerminal> = None;
                let mut src_rate = 0.0;
                if missing > 1e-6 {
                    // A one-belt input port carries one item passing through: a second output takes another input port
                    // (one that covers it first), else it would need a second belt at that port.
                    let free = |s: &EffectiveTerminal| !single(s) || !pending.contains_key(&s.base);
                    let key = |s: &EffectiveTerminal| {
                        (left_of(&src_left, s) >= missing - 1e-9, free(s), left_of(&src_left, s))
                    };
                    for (s, v) in &src_left {
                        if *v <= 1e-9 {
                            continue;
                        }
                        let better = match &src {
                            None => true,
                            Some(b) => {
                                let (a1, a2, a3) = key(b);
                                let (b1, b2, b3) = key(s);
                                (a1, a2).cmp(&(b1, b2)).then(a3.total_cmp(&b3)).is_lt()
                            }
                        };
                        if better {
                            src = Some(*s);
                        }
                    }
                    if let Some(s) = &src {
                        src_rate = jmin(missing, left_of(&src_left, s));
                        let v = left_of(&src_left, s) - src_rate;
                        set_left(&mut src_left, s, v);
                    }
                }
                if missing - src_rate > 1e-6 {
                    self.log.push(format!(
                        "net {} ({}): output chain short of {}/s",
                        net.id,
                        net.item,
                        fixed(missing - src_rate, 2)
                    ));
                }
                match &src {
                    Some(s) if single(s) => pending.entry(s.base).or_default().push(Pending {
                        parts,
                        src_rate,
                        out: *o,
                        out_rate: r,
                    }),
                    _ => self.add_chain(net, parts, src.as_ref(), src_rate, Some(o), r, rect_of),
                }
            }
        }
        // 2. Consumers nearest each input port, fed by it.
        let mut need: Vec<(EffectiveTerminal, f64)> = consumers.iter().map(|c| (*c, c.rate)).collect();
        // Input ports no chain starts from (a 0/s port: a block's overflow coming into a factory's corridor).
        let mut idle_sources: VecDeque<EffectiveTerminal> = VecDeque::new();
        let mut sorted_sources = sources.clone();
        sorted_sources.sort_by(|a, b| left_of(&src_left, b).total_cmp(&left_of(&src_left, a)));
        for s in &sorted_sources {
            let mut left = left_of(&src_left, s);
            let at = port_center(self, s);
            let mut mine: Vec<EffectiveTerminal> = Vec::new();
            while left > 1e-9 {
                let cands: Vec<usize> = (0..need.len()).filter(|&i| need[i].1 > 1e-9).collect();
                let Some(ci) = first_min_by(&cands, |&i| dist(center(need[i].0.base), at)).map(|k| cands[k]) else {
                    break;
                };
                // Short of the consumer's need by a rounding crumb (under 1e-6/s): the port serves it whole. Short by a
                // small share of it (route.port_whole_share) with no other input port left to give the rest: whole too.
                let other_ports = src_left.iter().any(|(o, r)| o.base != s.base && *r > 1e-9);
                let nd = need[ci].1;
                let take = if nd - left <= 1e-6 || (!other_ports && nd - left <= self.tun.port_whole_share * nd) {
                    nd
                } else {
                    jmin(left, nd)
                };
                need[ci].1 = nd - take;
                left -= take;
                mine.push(part(&need[ci].0, take, pick_rate));
            }
            set_left(&mut src_left, s, left);
            // A link port is one belt: one chain (branches serve many consumers), so it pairs with its other end; an
            // item passing through runs past these consumers on to its output port.
            if single(s) {
                let ps = pending.shift_remove(&s.base).unwrap_or_default();
                let mine_rate = ksum(mine.iter().map(|e| e.rate));
                if let Some(through) = ps.first() {
                    self.add_chain(
                        net,
                        both(&mine, &through.parts),
                        Some(s),
                        through.src_rate + mine_rate,
                        Some(&through.out),
                        through.out_rate,
                        rect_of,
                    );
                } else if !mine.is_empty() {
                    // An overflow ends the chain the port feeds, past its consumers: what they leave goes out.
                    let o = overflow_outs.pop_front();
                    self.add_chain(net, mine.clone(), Some(s), mine_rate, o.as_ref(), 0.0, rect_of);
                } else {
                    idle_sources.push_back(*s);
                }
                // More outputs passing through this port still get chains: their output ports must exist.
                for p in ps.iter().skip(1) {
                    self.add_chain(net, p.parts.clone(), Some(s), p.src_rate, Some(&p.out), p.out_rate, rect_of);
                }
            } else {
                let room = self.port_tiles_of(port_of(s)).len() as i32;
                for group in chains_of(self, &mine, room, false) {
                    let r = ksum(group.iter().map(|e| e.rate));
                    self.add_chain(net, group, Some(s), r, None, 0.0, rect_of);
                }
            }
        }
        // Pass-through chains whose port fed no consumers here.
        for (sb, ps) in std::mem::take(&mut pending) {
            let s = *sources.iter().find(|e| e.base == sb).unwrap();
            for p in ps {
                self.add_chain(net, p.parts, Some(&s), p.src_rate, Some(&p.out), p.out_rate, rect_of);
            }
        }
        // 3. The rest from producers.
        let rest: Vec<EffectiveTerminal> =
            need.iter().filter(|(_, r)| *r > 1e-9).map(|(c, r)| part(c, *r, pick_rate)).collect();
        if let Some(co) = &carrier_out {
            let total = ksum(prod_left.iter().map(|(_, v)| *v));
            let at = port_center(self, co);
            let (parts, _) = from_producers(self, &mut prod_left, total, at);
            self.add_chain(net, both(&rest, &parts), None, 0.0, Some(co), co.rate, rect_of);
            return;
        }
        // An item with an overflow here: as few chains as its belts need, however many machines they pass, each ending at
        // an overflow.
        let any_visits = !overflow_outs.is_empty();
        for group in chains_of(self, &rest, i32::MAX, any_visits) {
            let at = (average(group.iter().map(|e| center(e.base).0)), average(group.iter().map(|e| center(e.base).1)));
            let (parts, missing) = from_producers(self, &mut prod_left, ksum(group.iter().map(|e| e.rate)), at);
            if missing > 1e-6 {
                self.log.push(format!("net {} ({}): chain short of {}/s supply", net.id, net.item, fixed(missing, 2)));
            }
            let o = overflow_outs.pop_front();
            self.add_chain(net, both(&group, &parts), None, 0.0, o.as_ref(), 0.0, rect_of);
        }
        // An overflow no producer-fed chain took: the producers' spare, else every producer, on to it.
        for o in std::mem::take(&mut overflow_outs) {
            let spare: Vec<EffectiveTerminal> =
                prod_left.iter().filter(|(_, v)| *v > 1e-9).map(|(e, v)| part(e, *v, drop_rate)).collect();
            let makers =
                if spare.is_empty() { producers.iter().map(|e| part(e, e.rate, drop_rate)).collect() } else { spare };
            // No producer here (a factory's corridor): the block's overflow port, coming in at 0/s, runs on to it.
            if !makers.is_empty() {
                self.add_chain(net, makers, None, 0.0, Some(&o), 0.0, rect_of);
            } else if let Some(s) = idle_sources.pop_front() {
                self.add_chain(net, vec![], Some(&s), 0.0, Some(&o), 0.0, rect_of);
            } else {
                self.log.push(format!("net {} ({}): an overflow with no producer", net.id, net.item));
            }
        }
        for (_, r) in prod_left.iter().filter(|(_, v)| *v > 1e-6) {
            self.log.push(format!("net {} ({}): {}/s of a producer has no chain", net.id, net.item, fixed(*r, 2)));
        }
        for (_, r) in src_left.iter().filter(|(_, v)| *v > 1e-6) {
            self.log.push(format!("net {} ({}): {}/s of an input port has no chain", net.id, net.item, fixed(*r, 2)));
        }
    }

    fn lane_cap(&self) -> f64 {
        self.tier.throughput / 2.0 * 0.98
    }

    /// What a chain needing [amount] takes from producers ([nearest] first, out of [remaining]), in pieces that each
    /// fit the room left on one of its two lanes: the drops then always split over the lanes as the lane check asks. A
    /// take that fits a lane whole goes there. Per piece: its producer, take and inserters; and what is short.
    #[allow(clippy::type_complexity)]
    fn lane_takes(
        &self,
        amount: f64,
        remaining: &mut [(EffectiveTerminal, f64)],
        drop_rate: f64,
        nearest: &dyn Fn(&[(EffectiveTerminal, f64)]) -> Option<usize>,
    ) -> (Vec<(EffectiveTerminal, f64, i32)>, f64) {
        let lane_cap = self.lane_cap();
        let mut bins = [0.0f64; 2];
        let mut got = Vec::new();
        let mut left = amount;
        while left > 1e-9 {
            let Some(pi) = nearest(remaining) else { break };
            let whole = jmin(left, remaining[pi].1);
            let fits: Vec<usize> = (0..2).filter(|&l| lane_cap - bins[l] >= whole - 1e-9).collect();
            let lane =
                first_min_by(&fits, |&l| bins[l]).map(|k| fits[k]).unwrap_or(if bins[0] <= bins[1] { 0 } else { 1 });
            let room = lane_cap - bins[lane];
            // Lanes full as packed (consumers between the drops free room on the way): the rest whole, as one take.
            let take = if room >= jmin(whole, 1.0) { jmin(whole, room) } else { whole };
            remaining[pi].1 -= take;
            bins[lane] += take;
            left -= take;
            // Each piece a terminal of its own, so its inserters drop what the lane it was packed on has room for.
            got.push((remaining[pi].0, take, inserter_count(take, drop_rate)));
        }
        (got, left)
    }

    /// [cs] in [g] chains by position ([group_consumers]), or more where a chain would carry more than a belt holds
    /// (what it takes plus [extra] for that many chains): consumers are not split.
    fn group_within(
        &self,
        cs: &[EffectiveTerminal],
        g: i32,
        center: &dyn Fn(usize) -> (f64, f64),
        extra: &dyn Fn(usize) -> f64,
    ) -> Vec<Vec<EffectiveTerminal>> {
        let mut n = g;
        loop {
            let groups = if n <= 1 { vec![cs.to_vec()] } else { Self::group_consumers(cs, n as usize, center) };
            if n as usize >= cs.len()
                || groups
                    .iter()
                    .all(|gr| ksum(gr.iter().map(|e| e.rate)) + extra(groups.len()) <= self.tier.throughput + 1e-9)
            {
                return groups;
            }
            n += 1;
        }
    }

    /// Capacity-balanced k-means of consumers into [g] chains, seeded with far-apart consumers.
    fn group_consumers(
        cs: &[EffectiveTerminal],
        g: usize,
        center: &dyn Fn(usize) -> (f64, f64),
    ) -> Vec<Vec<EffectiveTerminal>> {
        let pts: Vec<(f64, f64)> = cs.iter().map(|e| center(e.base)).collect();
        let mx = average(pts.iter().map(|p| p.0));
        let my = average(pts.iter().map(|p| p.1));
        let d = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() + (a.1 - b.1).abs();
        let idx: Vec<usize> = (0..pts.len()).collect();
        let mut seeds: Vec<usize> = vec![first_max_by(&idx, |&i| d(pts[i], (mx, my))).unwrap()];
        while seeds.len() < g {
            let rest: Vec<usize> = idx.iter().copied().filter(|i| !seeds.contains(i)).collect();
            let k = first_max_by(&rest, |&i| seeds.iter().map(|&s| d(pts[i], pts[s])).reduce(jmin).unwrap()).unwrap();
            seeds.push(rest[k]);
        }
        let mut centers: Vec<(f64, f64)> = seeds.iter().map(|&s| pts[s]).collect();
        let total = ksum(cs.iter().map(|e| e.rate));
        let capacity = jmax(cs.iter().map(|e| e.rate).reduce(jmax).unwrap(), total / g as f64 * 1.2);
        let mut assign = vec![0usize; cs.len()];
        for _ in 0..8 {
            let mut load = vec![0.0f64; g];
            let mut next = vec![0usize; cs.len()];
            let mut by_rate: Vec<usize> = (0..cs.len()).collect();
            by_rate.sort_by(|&a, &b| cs[b].rate.total_cmp(&cs[a].rate));
            for i in by_rate {
                let mut order: Vec<usize> = (0..g).collect();
                order.sort_by(|&a, &b| d(pts[i], centers[a]).total_cmp(&d(pts[i], centers[b])));
                let pick = order.iter().copied().find(|&c| load[c] + cs[i].rate <= capacity + 1e-9).unwrap_or(order[0]);
                next[i] = pick;
                load[pick] += cs[i].rate;
            }
            assign = next;
            for (c, center) in centers.iter_mut().enumerate() {
                let mine: Vec<usize> = (0..cs.len()).filter(|&i| assign[i] == c).collect();
                if !mine.is_empty() {
                    *center = (average(mine.iter().map(|&i| pts[i].0)), average(mine.iter().map(|&i| pts[i].1)));
                }
            }
        }
        (0..g)
            .map(|c| (0..cs.len()).filter(|&i| assign[i] == c).map(|i| cs[i]).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .collect()
    }

    /// A producer the chains split (a share of its output on each of several chains) goes whole to the chain with the
    /// largest share: in the game a machine cannot steer its output. The other chains get what they lose from their
    /// own producers running faster than planned. A producer stays split when its chains' other producers lack the
    /// spare speed, or its whole output would overfill the chain it goes to; its shares then drop after their chains'
    /// other producers (see [claimable]).
    fn keep_producers_whole(&mut self, drop_rate: f64, belt_cap: f64) {
        let plan = self.plan;
        let mut spare: HashMap<(i32, String), f64> = HashMap::new();
        fn spare_of(
            plan: &ProductionPlan,
            spare: &mut HashMap<(i32, String), f64>,
            machine: Option<i32>,
            item: &str,
        ) -> f64 {
            let Some(mid) = machine else { return 0.0 };
            let m = &plan.machines[mid as usize];
            *spare.entry((m.id, item.to_string())).or_insert_with(|| {
                if m.crafts <= 1e-12 {
                    0.0
                } else {
                    jmax(0.0, m.products.get(item).copied().unwrap_or(0.0) * (m.max_crafts / m.crafts - 1.0))
                }
            })
        }
        // (A machine's own return loop keeps its share: moved onto the loop, the rest would fill it.)
        let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
        for v in &self.vts {
            let t = &plan.terminals[v.base];
            if t.role == Role::Producer && t.machine.is_some() {
                groups.entry(v.base).or_default().push(v.id);
            }
        }
        let split: Vec<Vec<usize>> = groups
            .into_values()
            .filter(|ps| {
                let nets: IndexSet<usize> = ps.iter().map(|&v| self.vts[v].net).collect();
                nets.len() > 1 && ps.iter().all(|&v| !self.loop_nets.contains(&self.vts[v].net))
            })
            .collect();
        let in_split: HashSet<usize> = split.iter().flatten().copied().collect();
        for parts in &split {
            let major = parts[first_max_by(parts, |&v| self.vts[v].rate).unwrap()];
            let minors: Vec<usize> = parts.iter().copied().filter(|&v| v != major).collect();
            let chain_flow = |this: &Self, net: usize| {
                this.nets[net].source_rate
                    + ksum(
                        this.nets[net]
                            .terms
                            .iter()
                            .filter(|&&t| this.role(t) == Role::Producer)
                            .map(|&t| this.vts[t].rate),
                    )
            };
            let hold_back = |this: &mut Self| {
                this.vts[major].rank = 1;
                for &m in &minors {
                    this.vts[m].rank = 2;
                }
            };
            if chain_flow(self, self.vts[major].net) + ksum(minors.iter().map(|&m| self.vts[m].rate)) > belt_cap + 1e-9
            {
                hold_back(self);
                continue;
            }
            // Who covers each minor chain's loss: its other producers, by spare speed.
            let mut cover: Vec<(usize, f64)> = Vec::new();
            let mut ok = true;
            for &minor in &minors {
                let mut left = self.vts[minor].rate;
                let major_machine = self.machine_of(major);
                let mut others: Vec<usize> = self.nets[self.vts[minor].net]
                    .terms
                    .iter()
                    .copied()
                    .filter(|&o| {
                        self.role(o) == Role::Producer
                            && o != minor
                            && self.machine_of(o) != major_machine
                            && !in_split.contains(&o)
                    })
                    .collect();
                let keys: Vec<f64> =
                    others.iter().map(|&o| spare_of(plan, &mut spare, self.machine_of(o), self.item_of(o))).collect();
                let mut order: Vec<usize> = (0..others.len()).collect();
                order.sort_by(|&a, &b| keys[b].total_cmp(&keys[a]));
                others = order.iter().map(|&i| others[i]).collect();
                for o in others {
                    let covered = ksum(
                        cover
                            .iter()
                            .filter(|(c, _)| {
                                self.machine_of(*c) == self.machine_of(o) && self.item_of(*c) == self.item_of(o)
                            })
                            .map(|(_, t)| *t),
                    );
                    let take = jmin(left, spare_of(plan, &mut spare, self.machine_of(o), self.item_of(o)) - covered);
                    if take > 1e-9 {
                        cover.push((o, take));
                        left -= take;
                    }
                }
                if left > 1e-9 {
                    ok = false;
                    break;
                }
            }
            if !ok {
                hold_back(self);
                continue;
            }
            for &(o, take) in &cover {
                self.vts[o].rate += take;
                self.vts[o].k = self.vts[o].k.max(inserter_count(self.vts[o].rate, drop_rate));
                let s = spare_of(plan, &mut spare, self.machine_of(o), self.item_of(o));
                spare.insert((self.machine_of(o).unwrap(), self.item_of(o).to_string()), s - take);
            }
            for &minor in &minors {
                let ni = self.vts[minor].net;
                let mut n = (*self.nets[ni]).clone();
                n.terms.retain(|&t| t != minor);
                self.nets[ni] = Rc::new(n);
                self.vts[major].rate += self.vts[minor].rate;
                self.vts[minor].rate = 0.0;
            }
            self.vts[major].k = self.vts[major].k.max(inserter_count(self.vts[major].rate, drop_rate));
            self.log.push(format!(
                "{}: a producer split over {} chains goes whole to one; {}/s more from producers with spare speed",
                self.item_of(major),
                parts.len(),
                fixed(ksum(cover.iter().map(|c| c.1)), 2)
            ));
        }
    }

    /// route.last_user_below: marks each slow chain's biggest consumer to be visited last.
    fn mark_last_users(&mut self) {
        if self.tun.last_user_below <= 0.0 {
            return;
        }
        let plan = self.plan;
        let mut marked = 0;
        let mut loop_marked = 0;
        for ni in 0..self.nets.len() {
            let n = self.nets[ni].clone();
            if n.item2.is_some() || !n.out_tiles.is_empty() || self.loop_nets.contains(&n.idx) {
                continue;
            }
            let flow = n.source_rate
                + ksum(n.terms.iter().filter(|&&t| self.role(t) == Role::Producer).map(|&t| self.vts[t].rate));
            let cons: Vec<usize> = n.terms.iter().copied().filter(|&t| self.role(t) == Role::Consumer).collect();
            if flow >= self.tun.last_user_below || cons.len() < 2 {
                continue;
            }
            // (route.last_user_loop: the loop's own users first: a consumer making an item the chain's makers take.)
            let loop_users: Vec<usize> = if !self.tun.last_user_loop {
                vec![]
            } else {
                let takes: HashSet<&str> = n
                    .terms
                    .iter()
                    .filter(|&&t| self.role(t) == Role::Producer && self.machine_of(t).is_some())
                    .flat_map(|&t| {
                        plan.machines[self.machine_of(t).unwrap() as usize].demand.keys().map(|s| s.as_str())
                    })
                    .collect();
                cons.iter()
                    .copied()
                    .filter(|&c| {
                        self.machine_of(c).is_some_and(|m| {
                            plan.machines[m as usize].products.keys().any(|p| takes.contains(p.as_str()))
                        })
                    })
                    .collect()
            };
            let pool = if loop_users.is_empty() { &cons } else { &loop_users };
            let best = pool[first_max_by(pool, |&v| self.vts[v].rate).unwrap()];
            self.vts[best].last = true;
            if !loop_users.is_empty() {
                loop_marked += 1;
            }
            marked += 1;
        }
        if marked > 0 {
            self.log.push(format!(
                "{} slow chains visit their biggest consumer last (route.last_user_below {}){}",
                marked,
                java_double(self.tun.last_user_below),
                if self.tun.last_user_loop {
                    format!(", {} of them a loop's own user (route.last_user_loop)", loop_marked)
                } else {
                    String::new()
                }
            ));
        }
    }

    /// Two items per belt: merges pairs of single chains whose consumer machines mostly coincide and whose flow fits
    /// one lane each into one chain carrying one item per lane (slot 0 left, slot 1 right). A port-fed item takes slot
    /// 0; two port-fed items need an edge tile both ports allow. Chains with fixed-tile ports, output ports or
    /// single-belt ports keep a belt of their own, except input ports the plan pairs ([Port::pair_with]), which are
    /// merged whatever their consumers, even with lane sharing off, when each is one chain that fits a lane.
    fn pair_chains(&mut self) {
        let plan = self.plan;
        let lane_cap = self.lane_cap();
        let flow = |this: &Self, n: &RNet| {
            n.source_rate + ksum(n.terms.iter().filter(|&&t| this.role(t) == Role::Producer).map(|&t| this.vts[t].rate))
        };
        let consumers = |this: &Self, n: &RNet| -> IndexSet<i32> {
            n.terms.iter().filter(|&&t| this.role(t) == Role::Consumer).filter_map(|&t| this.machine_of(t)).collect()
        };
        // A later duplicate tile overwrites.
        let edge_ports = |n: &RNet| -> IndexMap<i32, i32> {
            let mut m = IndexMap::new();
            for i in 0..n.port_tiles.len() {
                m.insert(n.port_tiles[i], n.port_out[i]);
            }
            m
        };
        let mut chains_of: HashMap<i32, usize> = HashMap::new();
        for n in &self.nets {
            *chains_of.entry(n.plan_id).or_insert(0) += 1;
        }
        let cand: Vec<Rc<RNet>> = self
            .nets
            .iter()
            .filter(|n| {
                chains_of[&n.plan_id] == 1
                    && n.out_tiles.is_empty()
                    && flow(self, n) <= lane_cap
                    && consumers(self, n).len() >= 2
                    && n.port_out.iter().all(|&o| o >= 0)
                    && (n.src_port < 0 || !plan.ports[n.src_port as usize].single)
            })
            .cloned()
            .collect();
        struct Cand {
            a: Rc<RNet>,
            b: Rc<RNet>,
            score: f64,
        }
        let mut found: Vec<Cand> = Vec::new();
        for i in 0..cand.len() {
            for j in i + 1..cand.len() {
                let (a, b) = (&cand[i], &cand[j]);
                let (ca, cb) = (consumers(self, a), consumers(self, b));
                let shared = ca.iter().filter(|x| cb.contains(*x)).count();
                if shared < 2 {
                    continue;
                }
                let union = ca.len() + cb.iter().filter(|x| !ca.contains(*x)).count();
                let overlap = shared as f64 / union as f64;
                if overlap < self.tun.lane_share_overlap {
                    continue;
                }
                if !a.port_tiles.is_empty() && !b.port_tiles.is_empty() {
                    let pb = edge_ports(b);
                    if !edge_ports(a).iter().any(|(t, o)| pb.get(t) == Some(o)) {
                        continue;
                    }
                }
                found.push(Cand { a: a.clone(), b: b.clone(), score: overlap + 0.01 * shared as f64 });
            }
        }
        found.sort_by(|x, y| y.score.total_cmp(&x.score));
        let mut partner: HashMap<usize, Rc<RNet>> = HashMap::new();
        // Pairs the plan asks for come first.
        for n in self.nets.clone() {
            if n.src_port < 0 || plan.ports[n.src_port as usize].pair_with < 0 {
                continue;
            }
            let pw = plan.ports[n.src_port as usize].pair_with;
            let Some(m) = self.nets.iter().find(|m| m.src_port == pw).cloned() else { continue };
            let ok = [&n, &m].iter().all(|it| {
                chains_of[&it.plan_id] == 1
                    && it.out_tiles.is_empty()
                    && it.item2.is_none()
                    && flow(self, it) <= lane_cap
            });
            if ok && !partner.contains_key(&n.idx) && !partner.contains_key(&m.idx) {
                partner.insert(n.idx, m.clone());
                partner.insert(m.idx, n.clone());
            }
        }
        if !self.config.lane_sharing {
            found.clear();
        }
        for c in &found {
            if !partner.contains_key(&c.a.idx) && !partner.contains_key(&c.b.idx) {
                partner.insert(c.a.idx, c.b.clone());
                partner.insert(c.b.idx, c.a.clone());
            }
        }
        if partner.is_empty() {
            return;
        }
        let old = std::mem::take(&mut self.nets);
        let mut remap: HashMap<usize, usize> = HashMap::new();
        for n in &old {
            if remap.contains_key(&n.idx) {
                continue;
            }
            let idx = self.nets.len();
            let Some(p) = partner.get(&n.idx) else {
                remap.insert(n.idx, idx);
                self.nets.push(Rc::new(RNet { idx, ..(**n).clone() }));
                continue;
            };
            let (first, second) = if n.port_tiles.is_empty() && !p.port_tiles.is_empty() { (p, n) } else { (n, p) };
            remap.insert(first.idx, idx);
            remap.insert(second.idx, idx);
            for &t in &second.terms {
                self.vts[t].slot = 1;
            }
            let mut tiles = first.port_tiles.clone();
            let mut outs = first.port_out.clone();
            if !second.port_tiles.is_empty() {
                let pb = edge_ports(second);
                let keep: Vec<usize> = (0..first.port_tiles.len())
                    .filter(|&i| pb.get(&first.port_tiles[i]) == Some(&first.port_out[i]))
                    .collect();
                tiles = keep.iter().map(|&i| first.port_tiles[i]).collect();
                outs = keep.iter().map(|&i| first.port_out[i]).collect();
            }
            self.log.push(format!("shared belt: {} (left lane) with {} (right lane)", first.item, second.item));
            self.nets.push(Rc::new(RNet {
                idx,
                plan_id: first.plan_id,
                item: first.item.clone(),
                terms: first.terms.iter().chain(second.terms.iter()).copied().collect(),
                port_tiles: tiles,
                port_out: outs,
                hpwl: first.hpwl.max(second.hpwl),
                source_rate: first.source_rate,
                out_tiles: vec![],
                out_out: vec![],
                out_rate: 0.0,
                item2: Some(second.item.clone()),
                source_rate2: second.source_rate,
                src_port: first.src_port,
                out_port: -1,
                src_port2: second.src_port,
            }));
        }
        for v in self.vts.iter_mut() {
            v.net = remap[&v.net];
        }
        for a in self.allow_net.iter_mut() {
            if *a >= 0 {
                if let Some(&r) = remap.get(&(*a as usize)) {
                    *a = r as i32;
                }
            }
        }
    }

    // ---- cost functions ----
    fn placeable(&self, q: i32) -> bool {
        let a = self.allow_net[q as usize];
        (a == -1 || a == self.cur) && self.own_stamp[q as usize] != self.stamp
    }

    /// Cost of a belt-family entity on [q] that would take items from [dead_taken] chain ends pointing into it.
    fn belt_cost(&self, q: i32, dead_taken: i32) -> f32 {
        let qu = q as usize;
        (self.tun.belt_base as f32 + self.hist[qu])
            * (1.0f32 + self.p_fac * (self.occ_tile[qu] + dead_taken + self.occ_heat[qu]) as f32)
            + (if self.pin_count[qu] > 0 { self.tun.pin_reservation as f32 } else { 0.0 })
            + self.bias[qu]
            + self.belt_bias[qu]
            + (if self.guided && self.guide_stamp[qu] != self.guide_gen { self.guide_pen } else { 0.0 })
    }

    fn belt_cost0(&self, q: i32) -> f32 {
        self.belt_cost(q, self.dead_end_at[q as usize])
    }

    /// Marks the tiles of net [n]'s coarse cells and the cells around them, and how far its search may go.
    fn guide_for(&mut self, n: &RNet) {
        let cells = self.p.net_guides.get(&n.plan_id);
        self.guided = cells.is_some();
        self.bounded = false;
        let Some(cells) = cells else { return };
        self.guide_gen += 1;
        let c = self.p.guide_cell;
        for cell in cells {
            for y in (cell.y - 1) * c..(cell.y + 2) * c {
                for x in (cell.x - 1) * c..(cell.x + 2) * c {
                    if self.dims.in_full(x, y) {
                        let i = self.dims.idx(x, y) as usize;
                        self.guide_stamp[i] = self.guide_gen;
                    }
                }
            }
        }
        let b = self.p.guide_bound;
        if b <= 0 {
            return;
        }
        self.bounded = true;
        for cell in cells {
            for y in (cell.y - b) * c..(cell.y + b + 1) * c {
                for x in (cell.x - b) * c..(cell.x + b + 1) * c {
                    if self.dims.in_full(x, y) {
                        let i = self.dims.idx(x, y) as usize;
                        self.bound_stamp[i] = self.guide_gen;
                    }
                }
            }
        }
        // Its ports may lie further out than its coarse route's first cell (past what a block builds outside its box).
        let r = 2 * c + b * c;
        for &t in n.port_tiles.iter().chain(n.out_tiles.iter()) {
            let (x0, y0) = (self.dims.x(t), self.dims.y(t));
            for y in y0 - r..=y0 + r {
                for x in x0 - r..=x0 + r {
                    if self.dims.in_full(x, y) {
                        let i = self.dims.idx(x, y) as usize;
                        self.bound_stamp[i] = self.guide_gen;
                    }
                }
            }
        }
    }

    fn out_of_bound(&self, q: i32) -> bool {
        self.bounded && self.bound_stamp[q as usize] != self.guide_gen
    }

    /// Taken for heating: off the grid, a machine or obstacle, or used.
    fn walled(&self, t: i32) -> bool {
        !self.in_grid(t) || self.allow_net[t as usize] == -2 || self.occ_tile[t as usize] > 0
    }

    /// Aquilo: a belt on [q] heading [nd] with both side tiles taken can only be heated at its ends; one beside it whose
    /// other side is taken loses its last side tile. Without heating, 0.
    fn heat_wall(&self, q: i32, nd: i32) -> f32 {
        if !self.heat_on {
            return 0.0;
        }
        let l = (nd + 3) % 4;
        let r = (nd + 1) % 4;
        let mut c = if self.walled(q + self.d_idx[l as usize]) && self.walled(q + self.d_idx[r as usize]) {
            self.heat_wall_cost
        } else {
            0.0
        };
        for side in [l, r] {
            let n = q + self.d_idx[side as usize];
            if self.in_grid(n) && self.occ_belt[n as usize] > 0 && self.walled(n + self.d_idx[side as usize]) {
                c += self.heat_wall_cost / 2.0;
            }
        }
        c
    }

    /// The tile kept free beside option [o]'s inserter for a heat pipe: one of the two beside it across its swing (or,
    /// for a long-handed one, the tile it reaches over), not a machine or obstacle; one another inserter already keeps
    /// is shared, else the least used. -1 without heating or when none is possible.
    fn heat_slot_for(&self, o: usize) -> i32 {
        if !self.heat_on {
            return -1;
        }
        let ins = self.opt_ins[o];
        let d = self.options[o].ins_dir;
        // Beside a lattice row it is heated already.
        if (0..4).any(|k| {
            let t = ins + self.d_idx[k];
            self.in_grid(t) && self.heat_row[t as usize]
        }) {
            return -1;
        }
        let mut cands: Vec<i32> = Vec::new();
        for side in [d.cw(), d.ccw()] {
            let t = ins + self.d_idx[side.ordinal()];
            if self.in_grid(t) && self.allow_net[t as usize] != -2 {
                cands.push(t);
            }
        }
        if self.opt_long[o] {
            let t = (ins + self.opt_belt[o]) / 2;
            if self.in_grid(t) && self.allow_net[t as usize] != -2 {
                cands.push(t);
            }
        }
        let key = |t: i32| {
            let tu = t as usize;
            (if self.occ_heat[tu] > 0 { -10 } else { 0 })
                + self.occ_tile[tu] * 3
                + (if self.occ_belt[tu] > 0 { 1 } else { 0 })
        };
        let mut best: Option<(i32, i32)> = None;
        for t in cands {
            let k = key(t);
            if best.is_none_or(|(_, b)| k < b) {
                best = Some((t, k));
            }
        }
        best.map(|b| b.0).unwrap_or(-1)
    }

    fn ins_cost(&self, q: i32, long: bool) -> f32 {
        let qu = q as usize;
        ((if long { self.tun.long_inserter_base } else { self.tun.inserter_base }) as f32 + self.hist[qu])
            * (1.0f32 + self.p_fac * (self.occ_tile[qu] + self.occ_heat[qu]) as f32)
    }

    fn chest_cost(&self, q: i32) -> f32 {
        let qu = q as usize;
        (self.tun.chest_base as f32 + self.hist[qu]) * (1.0f32 + self.p_fac * self.occ_tile[qu] as f32)
    }

    fn chan_cost(&self, c: i32) -> f32 {
        let cu = c as usize;
        self.hist_chan[cu] + (1.0f32 + self.hist_chan[cu]) * self.p_fac * self.occ_chan[cu] as f32
    }

    /// Cost of a chain end pointing into [t2] in direction [d]: only belts there that would take its items count.
    fn dead_end_cost(&self, t2: i32, d: i32) -> f32 {
        if t2 < 0 || t2 >= self.n {
            return 0.0;
        }
        let a = self.belt_accept[(t2 * 4 + d) as usize];
        if a == 0 {
            0.0
        } else {
            (1.0f32 + self.hist[t2 as usize]) * self.p_fac * a as f32 * self.tun.dead_end_conflict as f32
        }
    }

    // ---- which way belt-family entities take items (the validator's rule) ----
    /// Directions of travel a belt (or underground entrance) facing [h] takes items from, as a bit mask.
    fn accept_mask(kind: i32, h: i32) -> i32 {
        match kind {
            AK_UG_OUT => (1 << ((h + 1) & 3)) | (1 << ((h + 3) & 3)), // sides only
            AK_SPLITTER => 1 << h,                                    // from behind only
            _ => 0xF & !(1 << ((h + 2) & 3)),                         // anything but head-on
        }
    }

    fn accept(&mut self, t: i32, kind: i32, h: i32, delta: i32) {
        let m = Self::accept_mask(kind, h);
        for d in 0..4 {
            if (m >> d) & 1 == 1 {
                self.belt_accept[(t * 4 + d) as usize] += delta;
            }
        }
    }

    /// Chain ends that an entity of [kind] facing [h] on [q] would take items from.
    fn dead_ends_taken(&self, q: i32, kind: i32, h: i32) -> i32 {
        let m = Self::accept_mask(kind, h);
        let mut c = 0;
        for d in 0..4 {
            if (m >> d) & 1 == 1 {
                c += self.dead_end_dir[(q * 4 + d) as usize];
            }
        }
        c
    }

    fn add_dead_end(&mut self, r: &mut Routed, t2: i32, d: i32) {
        r.dead_ends.push(t2 * 4 + d);
        self.dead_end_dir[(t2 * 4 + d) as usize] += 1;
        self.dead_end_at[t2 as usize] += 1;
    }

    fn remove_dead_end(&mut self, e: i32) {
        self.dead_end_dir[e as usize] -= 1;
        self.dead_end_at[(e >> 2) as usize] -= 1;
    }

    /// Chain ends pointing into [t] that a belt there would take items from.
    fn dead_end_conflicts(&self, t: i32) -> i32 {
        let mut c = 0;
        for d in 0..4 {
            let i = (t * 4 + d) as usize;
            if self.belt_accept[i] > 0 {
                c += self.dead_end_dir[i];
            }
        }
        c
    }

    // ---- state encoding ----
    fn st(tile: i32, dir: i32, kind: i32) -> i32 {
        (((tile << 2) | dir) << 1) | kind
    }

    // ---- chain order: a consumer slot may be claimed once the supply upstream of it covers its share ----
    fn share(&self, v: usize) -> f64 {
        self.vts[v].rate / self.vts[v].k as f64
    }

    // Within 1e-4 of the share (and 1e-6/s): rebalanced rates differ in their last digits, and an absolute 1e-9 left
    // such a consumer unclaimable for good.
    fn claimable(&self, v: usize) -> bool {
        let vt = &self.vts[v];
        let net = &self.nets[self.term_net[v]];
        self.need[v] > 0
            && (self.role(v) == Role::Producer || self.surplus[vt.slot] >= self.share(v) * (1.0 - 1e-4) - 1e-6)
            // A sushi belt passes every producer before any consumer: the surplus counts all its items as one, and
            // only then is each consumer's own item surely aboard (production loops included).
            && (self.role(v) == Role::Producer
                || !self.sushi_names.contains(&net.item)
                || net.terms.iter().all(|&t| self.role(t) != Role::Producer || self.need[t] <= 0))
            && (vt.rank == 0
                || !self.order_last[self.term_net[v]]
                || net.terms.iter().all(|&t| {
                    self.vts[t].rank >= vt.rank
                        || self.role(t) != Role::Producer
                        || self.item_of(t) != self.item_of(v)
                        || self.need[t] <= 0
                }))
            && (!vt.last
                || !self.user_last[self.term_net[v]]
                || net.terms.iter().all(|&t| t == v || self.role(t) != Role::Consumer || self.need[t] <= 0))
    }

    /// Routes chain [w]; if it fails with split producers' shares held back ([Vt::rank]), once more without that.
    fn route_chain(&mut self, w: usize) -> bool {
        if self.route_net(w) {
            return true;
        }
        if self.user_last[w] && self.nets[w].terms.iter().any(|&t| self.vts[t].last) {
            self.user_last[w] = false;
            self.log.push(format!(
                "chain {} ({}): routes only with its biggest consumer anywhere along it",
                w, self.nets[w].item
            ));
            self.rip_up(w);
            if self.route_net(w) {
                return true;
            }
        }
        if !self.order_last[w] || self.nets[w].terms.iter().all(|&t| self.vts[t].rank <= 0) {
            return false;
        }
        self.order_last[w] = false;
        self.log.push(format!(
            "chain {} ({}): routes only with its split producers' shares among its other producers",
            w, self.nets[w].item
        ));
        self.rip_up(w);
        self.route_net(w)
    }

    /// Lane option [o]'s inserter drops onto when the belt at its tile heads [d] and items enter it heading [into] (a
    /// curve when they differ), as the validator models it.
    fn drop_lane(&self, o: usize, d: i32, into: i32) -> usize {
        // Long-handed options sit two tiles from their belt, so compare by direction only.
        let dx = (self.dims.x(self.opt_belt[o]) - self.dims.x(self.opt_ins[o])).signum();
        let dy = (self.dims.y(self.opt_belt[o]) - self.dims.y(self.opt_ins[o])).signum();
        let swing = Dir::ALL.into_iter().find(|s| s.dx() == dx && s.dy() == dy).expect("a swing direction");
        crate::data::game_constants::drop_lane(swing, Dir::from_ordinal(into as usize), Dir::from_ordinal(d as usize))
            as usize
    }

    /// A producer option is usable only if its lane still has room, and on a shared belt only if it drops onto its
    /// item's lane; consumers take from either lane.
    fn lane_ok(&self, o: usize, d: i32, into: i32) -> bool {
        let v = self.opt_term[o];
        if self.role(v) != Role::Producer {
            return true;
        }
        let lane = self.drop_lane(o, d, into);
        if self.paired && lane != self.vts[v].slot {
            return false;
        }
        self.lane_load[lane] + self.share(v) <= self.lane_cap() + 1e-9
    }

    fn remaining_visits(&self, n: &RNet) -> i32 {
        n.terms.iter().map(|&t| self.need[t].max(0)).sum()
    }

    // ---- A* ----
    /// One leg: from [starts] to any option of a terminal still needing a visit. Returns the index into
    /// done_state/done_opt, or -1.
    fn search(&mut self, n: &RNet, starts: &[Start], final_: bool, leg1: bool, banned: &HashSet<i32>) -> i32 {
        let r = self.search_rounds(n, starts, final_, leg1, banned);
        if r >= 0 || !self.bounded {
            return r;
        }
        // Nothing within its corridor's bound: the whole factory.
        self.bounded = false;
        let r = self.search_rounds(n, starts, final_, leg1, banned);
        self.bounded = true;
        r
    }

    fn search_rounds(&mut self, n: &RNet, starts: &[Start], final_: bool, leg1: bool, banned: &HashSet<i32>) -> i32 {
        self.forbid_gen += 1;
        for _ in 0..=self.tun.repair_restarts {
            let r = self.search_once(n, starts, final_, leg1, banned);
            if r != REPAIR {
                return r;
            }
        }
        -1
    }

    fn push_done(&mut self, s: i32, o: i32, stub: i32, key: f32) {
        self.done_state.push(s);
        self.done_opt.push(o);
        self.done_stub.push(stub);
        let v = self.s_count + self.done_state.len() as i32 - 1;
        self.heap.push(key, v);
    }

    /// One A* pass; returns a done index, -1 for no path, or [REPAIR] when it forbade a state and should rerun.
    fn search_once(&mut self, n: &RNet, starts: &[Start], final_: bool, leg1: bool, banned: &HashSet<i32>) -> i32 {
        self.gen += 1;
        self.heap.clear();
        self.done_state.clear();
        self.done_opt.clear();
        self.done_stub.clear();
        let mut repaired = false;
        // Goal tiles and the L1 distance transform for the heuristic.
        self.goal_gen += 1;
        let gg = self.goal_gen;
        if leg1 {
            for s in starts {
                self.start_stamp[(s.state >> 3) as usize] = gg;
            }
        }
        let mut any_goal = false;
        if self.output_leg && self.closing {
            for (t, h) in self.close_goals() {
                self.goal_stamp[t as usize] = gg;
                self.out_dir_at[t as usize] = h;
                any_goal = true;
            }
        } else if self.output_leg {
            for (i, &t) in n.out_tiles.iter().enumerate() {
                self.goal_stamp[t as usize] = gg;
                self.out_dir_at[t as usize] = n.out_out[i];
                any_goal = true;
            }
        } else {
            for &t in &n.terms {
                if !self.claimable(t) || (self.leg_target >= 0 && t as i32 != self.leg_target) {
                    continue;
                }
                for k in 0..self.term_opts[t].len() {
                    let o = self.term_opts[t][k] as usize;
                    if !self.goal_usable(o, leg1) {
                        continue;
                    }
                    self.goal_stamp[self.opt_belt[o] as usize] = gg;
                    any_goal = true;
                    if self.stubs_on && !self.closing && self.role(t) == Role::Consumer {
                        for dd in 0..4 {
                            let x = self.opt_belt[o] + self.d_idx[dd];
                            if self.in_grid(x) {
                                self.stub_stamp[x as usize] = gg;
                            }
                        }
                    }
                }
            }
        }
        if !any_goal {
            return -1;
        }
        // Leg 1: a start option whose inserter tile is a goal's belt tile would void itself on the way.
        let usable_starts: Vec<Start> = if leg1 {
            let u: Vec<Start> = starts
                .iter()
                .filter(|s| s.opt < 0 || self.goal_stamp[self.opt_ins[s.opt as usize] as usize] != gg)
                .cloned()
                .collect();
            if u.is_empty() {
                starts.to_vec()
            } else {
                u
            }
        } else {
            starts.to_vec()
        };
        self.distance_transform();
        // Keep off the access tiles of consumers that cannot be served yet, or they are lost for later.
        for &t in &n.terms {
            if self.need[t] <= 0 || self.role(t) != Role::Consumer || self.claimable(t) {
                continue;
            }
            for k in 0..self.term_opts[t].len() {
                let o = self.term_opts[t][k] as usize;
                self.res_stamp[self.opt_belt[o] as usize] = gg;
                self.res_stamp[self.opt_ins[o] as usize] = gg;
            }
        }
        let res = self.tun.own_consumer_reservation as f32;
        let hk = self.h_weight * self.min_step;
        for s in &usable_starts {
            let tile = s.state >> 3;
            let su = s.state as usize;
            if self.forbid_stamp[su] == self.forbid_gen {
                continue;
            }
            if self.seen_gen[su] != self.gen || s.g < self.g_arr[su] {
                self.seen_gen[su] = self.gen;
                self.g_arr[su] = s.g;
                self.par[su] = -1;
                let key = s.g + hk * self.h(tile) as f32;
                self.heap.push(key, s.state);
            }
            if leg1 {
                self.start_opt[tile as usize] = s.opt;
            }
        }
        let mut budget = self.tun.max_expansions;
        let catalyst_out = !n.out_tiles.is_empty() && self.catalyst_net(n);
        while !self.heap.is_empty() {
            let s = self.heap.pop();
            if s >= self.s_count {
                let di = (s - self.s_count) as usize;
                let bad = self.valid_done(n, self.done_state[di], self.done_opt[di], final_, leg1, self.done_stub[di]);
                if bad == -1 {
                    return di as i32;
                }
                if bad >= 0 && self.forbid_stamp[bad as usize] != self.forbid_gen {
                    self.forbid_stamp[bad as usize] = self.forbid_gen;
                    repaired = true;
                }
                continue;
            }
            let su = s as usize;
            if self.closed_gen[su] == self.gen {
                continue;
            }
            self.closed_gen[su] = self.gen;
            budget -= 1;
            if budget < 0 {
                self.log.push(format!("net {}: search budget exhausted", n.plan_id));
                return -1;
            }
            self.expansions += 1;
            let t = s >> 3;
            let tu = t as usize;
            let d = (s >> 1) & 3;
            let kind = s & 1;
            let g_s = self.g_arr[su];
            let ps = self.par[su];

            // Output leg: a belt on a port tile facing out of the box (on a sushi loop: into the loop's first belt).
            if self.output_leg
                && kind == BELT
                && self.goal_stamp[tu] == gg
                && ps != -1
                && !banned.contains(&s)
                && (self.out_dir_at[tu] < 0 || self.out_dir_at[tu] == d)
            {
                let key = g_s + if self.closing { 0.0 } else { self.dead_end_cost(t + self.d_idx[d as usize], d) };
                self.push_done(s, -1, -1, key);
            }
            // Goal: a belt on an option's belt tile (not the very start state).
            if !self.output_leg && kind == BELT && self.goal_stamp[tu] == gg && ps != -1 && !banned.contains(&s) {
                let t2 = t + self.d_idx[d as usize];
                for k in self.at_belt_start[tu]..self.at_belt_start[tu + 1] {
                    let o = self.at_belt_list[k] as usize;
                    let term = self.opt_term[o];
                    // Items enter this tile heading the way the previous state heads: a curve when that differs.
                    let into = if ps != -1 { (ps >> 1) & 3 } else { d };
                    if self.term_net[term] != n.idx
                        || !self.claimable(term)
                        || (self.leg_target >= 0 && term as i32 != self.leg_target)
                        || !self.lane_ok(o, d, into)
                    {
                        continue;
                    }
                    let ins = self.opt_ins[o];
                    if !self.goal_usable(o, leg1) {
                        continue;
                    }
                    let extra: f32 = if final_ {
                        if self.in_grid(t2) && self.own_belt_stamp[t2 as usize] == self.stamp {
                            continue;
                        }
                        self.dead_end_cost(t2, d)
                    } else {
                        if !self.placeable(t2) || t2 == ins || !self.can_continue(t, d, t2) {
                            continue;
                        }
                        0.0
                    };
                    let key = g_s + self.ins_cost(ins, self.opt_long[o]) + extra;
                    self.push_done(s, o as i32, -1, key);
                }
            }
            // Goal through a dead-end splitter stub (B14): this belt becomes a splitter whose other half, beside it,
            // leads nowhere; a consumer's inserter picks from that half. Items must enter from behind. Not for a
            // catalyst that also leaves through a port: the stub fills only once the belt to the port has backed up.
            if self.stubs_on
                && !self.output_leg
                && !self.closing
                && !catalyst_out
                && kind == BELT
                && self.stub_stamp[tu] == gg
                && ps != -1
                && !banned.contains(&s)
                && ((ps >> 1) & 3) == d
            {
                self.stub_goals(n, s, t, d, g_s, final_, leg1);
            }

            // Belt step (B1).
            let q = t + self.d_idx[d as usize];
            if !self.placeable(q) || self.out_of_bound(q) {
                continue;
            }
            let res_q = if self.res_stamp[q as usize] == gg { res } else { 0.0 };
            for nd in 0..4 {
                if nd == (d + 2) % 4 {
                    continue;
                }
                if kind == UG_EXIT && nd != d && !self.tun.turn_after_ug_exit {
                    continue;
                }
                let cost = g_s
                    + self.belt_cost(q, self.dead_ends_taken(q, AK_BELT, nd))
                    + res_q
                    + (if nd != d { self.tun.turn_penalty as f32 } else { 0.0 })
                    + self.heat_wall(q, nd);
                self.relax(Self::st(q, nd, BELT), s, cost);
            }

            // Underground (B2, B3): entrance on q facing d, exit j tiles further.
            if self.ug_allowed && !self.no_belt_ug_end[q as usize] {
                let axis = if d == 1 || d == 3 { 0 } else { 1 };
                let bc = self.belt_cost(q, self.dead_ends_taken(q, AK_UG_IN, d)) + res_q;
                let (qx, qy) = (self.dims.x(q), self.dims.y(q));
                // Each tier has its own channels; the exit state keeps the cheaper, and the commit picks it again.
                for ti in 0..(if self.weave_ok { 2 } else { 1 }) {
                    let ch0 = ti * 2 * self.n + axis * self.n;
                    if self.own_chan_stamp[(ch0 + q) as usize] == self.stamp {
                        continue;
                    }
                    let mut chan_acc =
                        self.chan_cost(ch0 + q) + (if ti == 1 { self.tun.weave_penalty as f32 } else { 0.0 });
                    let mj = if ti == 0 { self.max_j } else { self.max_jw };
                    for j in 1..=mj {
                        let (ex, ey) = (qx + self.d_x[d as usize] * j, qy + self.d_y[d as usize] * j);
                        if !self.dims.in_full(ex, ey) {
                            break;
                        }
                        let e = q + self.d_idx[d as usize] * j;
                        let eu = e as usize;
                        if self.own_chan_stamp[(ch0 + e) as usize] == self.stamp
                            || self.no_tunnel[eu]
                            || self.no_belt_tunnel[eu]
                        {
                            break;
                        }
                        chan_acc += self.chan_cost(ch0 + e);
                        if !self.placeable(e) || self.out_of_bound(e) || self.no_belt_ug_end[eu] {
                            continue;
                        }
                        let cost = g_s
                            + bc
                            + self.belt_cost(e, self.dead_ends_taken(e, AK_UG_OUT, d))
                            + (if self.res_stamp[eu] == gg { res } else { 0.0 })
                            + (self.tun.ug_penalty + self.tun.ug_penalty_per_tile * j as f64) as f32
                            + chan_acc;
                        self.relax(Self::st(e, d, UG_EXIT), s, cost);
                    }
                }
            }
        }
        if repaired {
            REPAIR
        } else {
            -1
        }
    }

    /// A net whose item some machine both makes and takes (a catalyst on a belt).
    fn catalyst_net(&self, n: &RNet) -> bool {
        let makers: HashSet<i32> =
            n.terms.iter().filter(|&&t| self.role(t) == Role::Producer).filter_map(|&t| self.machine_of(t)).collect();
        n.terms
            .iter()
            .any(|&t| self.role(t) == Role::Consumer && self.machine_of(t).is_some_and(|m| makers.contains(&m)))
    }

    /// Goals reached through a dead-end splitter stub (B14) beside belt [t], which heads [d] (state [s], cost so far
    /// [g_s]): the splitter's second half goes on a free tile beside [t], its output leads nowhere, and a consumer's
    /// inserter picks from it.
    #[allow(clippy::too_many_arguments)]
    fn stub_goals(&mut self, n: &RNet, s: i32, t: i32, d: i32, g_s: f32, final_: bool, leg1: bool) {
        let t2 = t + self.d_idx[d as usize];
        for side in [(d + 1) & 3, (d + 3) & 3] {
            let b = t + self.d_idx[side as usize];
            if !self.in_grid(b) || !self.placeable(b) || !self.dims.in_box(self.dims.x(b), self.dims.y(b)) {
                continue;
            }
            let front = b + self.d_idx[d as usize];
            let back = b - self.d_idx[d as usize];
            // The stub's front stays a dead end, and nothing of this chain may feed its back.
            if self.in_grid(front) && (self.own_belt_stamp[front as usize] == self.stamp || front == t2) {
                continue;
            }
            if self.in_grid(back)
                && self.own_belt_stamp[back as usize] == self.stamp
                && self.own_dir[back as usize] == d
            {
                continue;
            }
            // Anything belt-like behind the stub would feed foreign items into the splitter.
            let foreign = if self.in_grid(back) && self.occ_belt[back as usize] > 0 {
                self.tun.dead_end_conflict as f32 * 10.0
            } else {
                0.0
            };
            let half = self.belt_cost(b, self.dead_ends_taken(b, AK_SPLITTER, d))
                + self.tun.splitter_cost as f32
                + self.tun.stub_cost as f32
                + foreign
                + (if self.in_grid(front) { self.dead_end_cost(front, d) } else { 0.0 });
            let bu = b as usize;
            for k in self.at_belt_start[bu]..self.at_belt_start[bu + 1] {
                let o = self.at_belt_list[k] as usize;
                let term = self.opt_term[o];
                if self.role(term) != Role::Consumer
                    || self.term_net[term] != n.idx
                    || !self.claimable(term)
                    || (self.leg_target >= 0 && term as i32 != self.leg_target)
                {
                    continue;
                }
                let ins = self.opt_ins[o];
                if !self.goal_usable(o, leg1) || ins == t || ins == t2 || ins == front {
                    continue;
                }
                let extra: f32 = if final_ {
                    if self.in_grid(t2) && self.own_belt_stamp[t2 as usize] == self.stamp {
                        continue;
                    }
                    self.dead_end_cost(t2, d)
                } else {
                    if !self.placeable(t2) || !self.can_continue(t, d, t2) {
                        continue;
                    }
                    0.0
                };
                let key = g_s + self.ins_cost(ins, self.opt_long[o]) + half + extra;
                self.push_done(s, o as i32, b, key);
            }
        }
    }

    /// A goal option is usable if its inserter tile is free of this net and, in leg 1, not a start tile.
    fn goal_usable(&self, o: usize, leg1: bool) -> bool {
        let ins = self.opt_ins[o] as usize;
        self.own_stamp[ins] != self.stamp && !(leg1 && self.start_stamp[ins] == self.goal_gen)
    }

    /// Look-ahead for a leg's end: from [t2] (where the head at [t] points) the next leg must have somewhere to go.
    fn can_continue(&self, t: i32, d: i32, t2: i32) -> bool {
        for dd in 0..4 {
            let x = t2 + self.d_idx[dd];
            if x != t && self.placeable(x) {
                return true;
            }
        }
        if !self.ug_allowed {
            return false;
        }
        let axis = if d == 1 || d == 3 { 0 } else { 1 };
        let (x0, y0) = (self.dims.x(t2), self.dims.y(t2));
        for ti in 0..(if self.weave_ok { 2 } else { 1 }) {
            let ch0 = ti * 2 * self.n + axis * self.n;
            if self.own_chan_stamp[(ch0 + t2) as usize] == self.stamp {
                continue;
            }
            let mj = if ti == 0 { self.max_j } else { self.max_jw };
            for j in 1..=mj {
                if !self.dims.in_full(x0 + self.d_x[d as usize] * j, y0 + self.d_y[d as usize] * j) {
                    break;
                }
                let e = t2 + self.d_idx[d as usize] * j;
                if self.own_chan_stamp[(ch0 + e) as usize] == self.stamp
                    || self.no_tunnel[e as usize]
                    || self.no_belt_tunnel[e as usize]
                {
                    break;
                }
                if self.placeable(e) && !self.no_belt_ug_end[e as usize] {
                    return true;
                }
            }
        }
        false
    }

    fn relax(&mut self, ns: i32, from: i32, g: f32) {
        let nu = ns as usize;
        if self.closed_gen[nu] == self.gen || self.forbid_stamp[nu] == self.forbid_gen {
            return;
        }
        if self.seen_gen[nu] == self.gen && g >= self.g_arr[nu] {
            return;
        }
        self.seen_gen[nu] = self.gen;
        self.g_arr[nu] = g;
        self.par[nu] = from;
        let key = g + self.h_weight * self.min_step * self.h(ns >> 3) as f32;
        self.heap.push(key, ns);
    }

    /// L1 distance from tile [t] to the nearest goal tile, for the A* heuristic.
    pub(crate) fn h(&self, t: i32) -> i32 {
        if !self.few_goals {
            return self.dist[t as usize];
        }
        let (x, y) = (t % self.fw, t / self.fw);
        let mut best = i32::MAX;
        for k in 0..self.goal_count {
            let g = self.goal_list[k];
            let v = (g % self.fw - x).abs() + (g / self.fw - y).abs();
            if v < best {
                best = v;
            }
        }
        best
    }

    /// L1 distance from every tile to the nearest goal tile (two-pass chamfer), unless there are few goals ([h]).
    pub(crate) fn distance_transform(&mut self) {
        let big = 1 << 20;
        // A corridor net heads for one or two port tiles: their distance is cheaper than a pass over the whole factory.
        self.goal_count = 0;
        self.few_goals = true;
        for i in 0..self.n as usize {
            if self.goal_stamp[i] == self.goal_gen {
                if self.goal_count == self.goal_list.len() {
                    self.few_goals = false;
                    break;
                }
                self.goal_list[self.goal_count] = i as i32;
                self.goal_count += 1;
            }
        }
        if self.few_goals {
            return;
        }
        for i in 0..self.n as usize {
            self.dist[i] = if self.goal_stamp[i] == self.goal_gen { 0 } else { big };
        }
        let fh = self.dims.full_h as usize;
        let fw = self.fw as usize;
        for y in 0..fh {
            for x in 0..fw {
                let i = y * fw + x;
                let mut v = self.dist[i];
                if x > 0 {
                    v = v.min(self.dist[i - 1] + 1);
                }
                if y > 0 {
                    v = v.min(self.dist[i - fw] + 1);
                }
                self.dist[i] = v;
            }
        }
        for y in (0..fh).rev() {
            for x in (0..fw).rev() {
                let i = y * fw + x;
                let mut v = self.dist[i];
                if x < fw - 1 {
                    v = v.min(self.dist[i + 1] + 1);
                }
                if y < fh - 1 {
                    v = v.min(self.dist[i + fw] + 1);
                }
                self.dist[i] = v;
            }
        }
    }

    /// Path states in order, from the start to [s].
    fn path_states(&self, s: i32) -> Vec<i32> {
        let mut out = Vec::new();
        let mut c = s;
        while c != -1 {
            out.push(c);
            c = self.par[c as usize];
        }
        out.reverse();
        out
    }

    /// Checks a found leg against what the state graph cannot see: the path may not cross itself, run over the inserter
    /// tiles it claims, or end pointing back into itself. Returns -1 if valid, else a path state to forbid before
    /// searching again (-2 if there is none to blame).
    fn valid_done(&mut self, _n: &RNet, s: i32, o: i32, final_: bool, leg1: bool, stub: i32) -> i32 {
        self.path_gen += 1;
        let pg = self.path_gen;
        let states = self.path_states(s);
        // Later legs start on the previous head (already committed) or on a new branch tile (not yet).
        let skip_first = !leg1 && self.own_stamp[(states[0] >> 3) as usize] == self.stamp;
        for (i, &st) in states.iter().enumerate() {
            let t = st >> 3;
            let d = (st >> 1) & 3;
            if i == 0 && skip_first {
                continue;
            }
            if self.path_stamp[t as usize] == pg {
                return self.path_first[t as usize];
            }
            self.path_stamp[t as usize] = pg;
            self.path_first[t as usize] = st;
            if (st & 1) == UG_EXIT {
                let ent = (states[i - 1] >> 3) + self.d_idx[d as usize];
                if self.path_stamp[ent as usize] == pg {
                    return st;
                }
                self.path_stamp[ent as usize] = pg;
                self.path_first[ent as usize] = st;
                let axis = if d == 1 || d == 3 { 0 } else { 1 };
                let mut c = ent;
                loop {
                    let ci = (axis * self.n + c) as usize;
                    if self.path_chan_stamp[ci] == pg {
                        return st;
                    }
                    self.path_chan_stamp[ci] = pg;
                    if c == t {
                        break;
                    }
                    c += self.d_idx[d as usize];
                }
            }
        }
        let last = *states.last().unwrap();
        let t2 = (last >> 3) + self.d_idx[((last >> 1) & 3) as usize];
        if o < 0 {
            // Output leg: only the path itself must be clean.
            return if self.path_stamp[t2 as usize] == pg { self.path_first[t2 as usize] } else { -1 };
        }
        let ins = self.opt_ins[o as usize];
        if self.path_stamp[ins as usize] == pg {
            return self.path_first[ins as usize];
        }
        if leg1 {
            let so = self.start_opt[(states[0] >> 3) as usize];
            if so >= 0 && self.opt_ins[so as usize] == ins {
                return -2;
            }
            if so >= 0 && self.path_stamp[self.opt_ins[so as usize] as usize] == pg {
                return self.path_first[self.opt_ins[so as usize] as usize];
            }
        }
        if self.path_stamp[t2 as usize] == pg {
            return self.path_first[t2 as usize];
        }
        if !final_ && t2 == ins {
            return -2;
        }
        if stub >= 0 {
            // The stub and the dead end in front of it must stay off this leg's own path.
            if self.path_stamp[stub as usize] == pg {
                return self.path_first[stub as usize];
            }
            let front = stub + self.d_idx[((last >> 1) & 3) as usize];
            if self.in_grid(front) && self.path_stamp[front as usize] == pg {
                return self.path_first[front as usize];
            }
        }
        -1
    }

    // ---- commit / rip-up ----
    fn occupy(&mut self, r: &mut Routed, t: i32, belt: bool) {
        let tu = t as usize;
        self.occ_tile[tu] += 1;
        if belt {
            self.occ_belt[tu] += 1;
            self.own_belt_stamp[tu] = self.stamp;
        }
        self.own_stamp[tu] = self.stamp;
        r.tiles.push(t);
    }

    fn claim(&mut self, r: &mut Routed, o: usize, d: i32, into: i32) {
        r.claims.push(o as i32);
        let hs = self.heat_slot_for(o);
        if hs >= 0 {
            self.occ_heat[hs as usize] += 1;
        }
        r.heat_slots.push(hs);
        self.occupy(r, self.opt_ins[o], false);
        let v = self.opt_term[o];
        self.need[v] -= 1;
        let producer = self.role(v) == Role::Producer;
        let sh = self.share(v);
        self.surplus[self.vts[v].slot] += if producer { sh } else { -sh };
        if producer {
            let lane = self.drop_lane(o, d, into);
            self.lane_load[lane] += sh;
        } else if self.paired {
            let slot = self.vts[v].slot;
            self.lane_load[slot] = jmax(0.0, self.lane_load[slot] - sh);
        } else {
            let total = self.lane_load[0] + self.lane_load[1];
            if total > 1e-12 {
                let keep = jmax(0.0, 1.0 - sh / total);
                self.lane_load[0] *= keep;
                self.lane_load[1] *= keep;
            }
        }
    }

    /// Takes a route's occupancy off the grids.
    fn release(&mut self, r: &Routed) {
        for &e in &r.belts {
            let t = e >> 2;
            self.occ_tile[t as usize] -= 1;
            self.occ_belt[t as usize] -= 1;
            self.accept(t, AK_BELT, e & 3, -1);
        }
        for &e in &r.ug_in {
            let t = e >> 2;
            self.occ_tile[t as usize] -= 1;
            self.occ_belt[t as usize] -= 1;
            self.accept(t, AK_UG_IN, e & 3, -1);
        }
        for &e in &r.ug_out {
            let t = e >> 2;
            self.occ_tile[t as usize] -= 1;
            self.occ_belt[t as usize] -= 1;
            self.accept(t, AK_UG_OUT, e & 3, -1);
        }
        for &o in &r.claims {
            self.occ_tile[self.opt_ins[o as usize] as usize] -= 1;
        }
        for &h in &r.heat_slots {
            if h >= 0 {
                self.occ_heat[h as usize] -= 1;
            }
        }
        for &c in &r.chans {
            self.occ_chan[c as usize] -= 1;
        }
        for sp in &r.splitters {
            self.occ_tile[sp[1] as usize] -= 1;
            self.occ_belt[sp[1] as usize] -= 1;
            self.accept(sp[1], AK_SPLITTER, sp[2], -1);
        }
        for &e in &r.dead_ends {
            self.remove_dead_end(e);
        }
    }

    fn rip_up(&mut self, i: usize) {
        if let Some(r) = self.routed[i].take() {
            self.release(&r);
        }
    }

    /// Puts a ripped-up chain's route back as it was (endgame rollback).
    fn restore(&mut self, i: usize, r: Option<Rc<Routed>>) {
        let Some(r) = r else { return };
        for &e in &r.belts {
            let t = e >> 2;
            self.occ_tile[t as usize] += 1;
            self.occ_belt[t as usize] += 1;
            self.accept(t, AK_BELT, e & 3, 1);
        }
        for &e in &r.ug_in {
            let t = e >> 2;
            self.occ_tile[t as usize] += 1;
            self.occ_belt[t as usize] += 1;
            self.accept(t, AK_UG_IN, e & 3, 1);
        }
        for &e in &r.ug_out {
            let t = e >> 2;
            self.occ_tile[t as usize] += 1;
            self.occ_belt[t as usize] += 1;
            self.accept(t, AK_UG_OUT, e & 3, 1);
        }
        for &o in &r.claims {
            self.occ_tile[self.opt_ins[o as usize] as usize] += 1;
        }
        for &h in &r.heat_slots {
            if h >= 0 {
                self.occ_heat[h as usize] += 1;
            }
        }
        for &c in &r.chans {
            self.occ_chan[c as usize] += 1;
        }
        for sp in &r.splitters {
            self.occ_tile[sp[1] as usize] += 1;
            self.occ_belt[sp[1] as usize] += 1;
            self.accept(sp[1], AK_SPLITTER, sp[2], 1);
        }
        for &e in &r.dead_ends {
            self.dead_end_dir[e as usize] += 1;
            self.dead_end_at[(e >> 2) as usize] += 1;
        }
        self.routed[i] = Some(r);
    }

    /// Tier for an underground from [ent] to [ex] heading [d]: the one the search priced lower (main on a tie).
    fn ug_tier_for(&self, ent: i32, ex: i32, d: i32) -> i32 {
        if !self.weave_ok {
            return 0;
        }
        let axis = if d == 1 || d == 3 { 0 } else { 1 };
        let mut j = 0;
        let mut c = ent;
        while c != ex {
            c += self.d_idx[d as usize];
            j += 1;
        }
        let mut best = 0;
        let mut best_cost = f32::MAX;
        for ti in 0..=1 {
            if j > (if ti == 0 { self.max_j } else { self.max_jw }) {
                continue;
            }
            let ch0 = ti * 2 * self.n + axis * self.n;
            let mut cost = if ti == 1 { self.tun.weave_penalty as f32 } else { 0.0 };
            let mut c = ent;
            let mut ok = true;
            loop {
                if self.own_chan_stamp[(ch0 + c) as usize] == self.stamp {
                    ok = false;
                    break;
                }
                cost += self.chan_cost(ch0 + c);
                if c == ex {
                    break;
                }
                c += self.d_idx[d as usize];
            }
            if ok && cost < best_cost {
                best_cost = cost;
                best = ti;
            }
        }
        best
    }

    /// Commits a found leg: belts, undergrounds, the goal option and options the path passed on the way.
    fn commit_leg(&mut self, n: &RNet, r: &mut Routed, s: i32, goal_opt: i32, leg1: bool, stub: i32) {
        let states = self.path_states(s);
        // 1. Occupy every path tile first, so no claim below can take a tile the belt runs over.
        for (i, &st) in states.iter().enumerate() {
            let t = st >> 3;
            let d = (st >> 1) & 3;
            if i == 0 && !leg1 {
                if self.own_stamp[t as usize] == self.stamp {
                    continue;
                }
                // A branch: a splitter across the trunk tile and this tile.
                r.splitters.push([self.branch_from[&t], t, d]);
                self.occupy(r, t, true);
                self.own_dir[t as usize] = d;
                self.accept(t, AK_SPLITTER, d, 1);
                continue;
            }
            if (st & 1) == UG_EXIT {
                let ent = (states[i - 1] >> 3) + self.d_idx[d as usize];
                let ti = self.ug_tier_for(ent, t, d);
                r.ug_in.push(ent * 4 + d);
                self.occupy(r, ent, true);
                self.own_dir[ent as usize] = -1;
                self.accept(ent, AK_UG_IN, d, 1);
                r.ug_out.push(t * 4 + d);
                self.occupy(r, t, true);
                self.own_dir[t as usize] = d;
                self.accept(t, AK_UG_OUT, d, 1);
                r.ug_tier.push(ti);
                let ch0 = ti * 2 * self.n + (if d == 1 || d == 3 { 0 } else { 1 }) * self.n;
                let mut c = ent;
                loop {
                    let ci = ch0 + c;
                    self.occ_chan[ci as usize] += 1;
                    self.own_chan_stamp[ci as usize] = self.stamp;
                    r.chans.push(ci);
                    if c == t {
                        break;
                    }
                    c += self.d_idx[d as usize];
                }
            } else {
                r.belts.push(t * 4 + d);
                self.occupy(r, t, true);
                self.own_dir[t as usize] = d;
                self.accept(t, AK_BELT, d, 1);
            }
        }
        let last = *states.last().unwrap();
        let next = (last >> 3) + self.d_idx[((last >> 1) & 3) as usize]; // where the chain continues (or dead-ends)
        if stub >= 0 {
            // Dead-end splitter (B14): the head belt becomes a splitter; its second half leads nowhere.
            let hd = (last >> 1) & 3;
            r.splitters.push([last >> 3, stub, hd]);
            self.occupy(r, stub, true);
            self.own_dir[stub as usize] = hd;
            self.accept(stub, AK_SPLITTER, hd, 1);
            let front = stub + self.d_idx[hd as usize];
            if self.in_grid(front) {
                self.add_dead_end(r, front, hd);
                if self.own_stamp[front as usize] != self.stamp {
                    self.own_stamp[front as usize] = self.stamp;
                    r.reserved.push(front);
                }
            }
        }
        // Passing claims skip an inserter tile another net holds when the terminal has a free option further on.
        let mut last_free: HashMap<usize, usize> = HashMap::new();
        for (i, &st) in states.iter().enumerate() {
            if i == 0 || (st & 1) != BELT {
                continue;
            }
            let tu = (st >> 3) as usize;
            for k in self.at_belt_start[tu]..self.at_belt_start[tu + 1] {
                let o = self.at_belt_list[k] as usize;
                let ins = self.opt_ins[o];
                if self.term_net[self.opt_term[o]] == n.idx
                    && self.occ_tile[ins as usize] == 0
                    && self.allow_net[ins as usize] != -2
                    && ins != next
                {
                    last_free.insert(self.opt_term[o], i);
                }
            }
        }
        // 2. Claims in path order: the start option, options passed on the way, then the goal.
        for (i, &st) in states.iter().enumerate() {
            if (st & 1) != BELT {
                continue;
            }
            let t = st >> 3;
            let d = (st >> 1) & 3;
            if i == 0 {
                if leg1 {
                    let so = self.start_opt[t as usize];
                    if so >= 0 {
                        self.claim(r, so as usize, d, d);
                    } else {
                        r.source_tile = t;
                    }
                }
                continue;
            }
            let into = (states[i - 1] >> 1) & 3;
            if goal_opt >= 0 {
                let go = goal_opt as usize;
                if i == states.len() - 1
                    && self.claimable(self.opt_term[go])
                    && self.own_stamp[self.opt_ins[go] as usize] != self.stamp
                    && self.lane_ok(go, d, into)
                {
                    self.claim(r, go, d, into);
                }
            }
            let tu = t as usize;
            for k in self.at_belt_start[tu]..self.at_belt_start[tu + 1] {
                let o = self.at_belt_list[k] as usize;
                let term = self.opt_term[o];
                if self.term_net[term] != n.idx || !self.claimable(term) || !self.lane_ok(o, d, into) {
                    continue;
                }
                // Nothing drops onto the splitter a stub turns the head into.
                if stub >= 0 && i == states.len() - 1 && self.role(term) != Role::Consumer {
                    continue;
                }
                let ins = self.opt_ins[o];
                if self.own_stamp[ins as usize] == self.stamp || self.allow_net[ins as usize] == -2 || ins == next {
                    continue;
                }
                if self.occ_tile[ins as usize] > 0 && last_free.get(&term).is_some_and(|&lf| lf >= i) {
                    continue;
                }
                self.claim(r, o, d, into);
            }
        }
        // More consumers may pick from the stub's half.
        if stub >= 0 {
            let hd = (last >> 1) & 3;
            let su = stub as usize;
            for k in self.at_belt_start[su]..self.at_belt_start[su + 1] {
                let o = self.at_belt_list[k] as usize;
                let term = self.opt_term[o];
                if o as i32 == goal_opt
                    || self.role(term) != Role::Consumer
                    || self.term_net[term] != n.idx
                    || !self.claimable(term)
                {
                    continue;
                }
                let ins = self.opt_ins[o];
                if self.own_stamp[ins as usize] == self.stamp
                    || self.allow_net[ins as usize] == -2
                    || ins == next
                    || self.occ_tile[ins as usize] > 0
                {
                    continue;
                }
                self.claim(r, o, hd, hd);
            }
        }
    }

    /// Routes one net, trying other start producers (and start options) when the chain gets stuck.
    fn route_net(&mut self, ni: usize) -> bool {
        let n = self.nets[ni].clone();
        if self.tun.keep_chain_order {
            if let Some(remembered) = self.net_order[n.idx].clone() {
                let start = if !n.port_tiles.is_empty() { -1 } else { remembered[0] as i32 };
                self.order = Some(remembered);
                let ok = self.route_net_from(&n, start, None);
                self.order = None;
                if ok {
                    return true;
                }
            }
        }
        if !n.port_tiles.is_empty() {
            return self.route_net_from(&n, -1, None);
        }
        let producers = self.ranked_producers(&n);
        let mut tries = 0;
        for &pt in &producers {
            if tries >= self.tun.start_attempts {
                break;
            }
            // With k > 1 and no other producer to head for, leg 1 must start on one option so the terminal's other
            // options can be its goals; otherwise start on all of them at once.
            let others = producers.iter().any(|&x| x != pt);
            let choices: Vec<Option<Vec<i32>>> = if self.term_k[pt] > 1 && !others {
                self.rank_options_far_first(&n, &self.term_opts[pt].clone())
                    .into_iter()
                    .take(4)
                    .map(|o| Some(vec![o]))
                    .collect()
            } else {
                vec![None]
            };
            for c in choices {
                let t = tries;
                tries += 1;
                if t >= self.tun.start_attempts + 3 {
                    break;
                }
                if self.route_net_from(&n, pt as i32, c) {
                    return true;
                }
            }
        }
        false
    }

    /// Routes one net as a chain from producer [start_term] (-1: from its port), on [start_opts] or all its options.
    fn route_net_from(&mut self, n: &Rc<RNet>, start_term: i32, start_opts: Option<Vec<i32>>) -> bool {
        self.stamp += 1;
        self.cur = n.idx as i32;
        self.closing = self.sushi_names.contains(&n.item);
        self.loop_start = -1;
        self.guide_for(n);
        // Weaving undergrounds of a slower tier only on chains whose flow fits one of its lanes (each item its own lane
        // on a lane pair): which lane the items ride on is up to the inserters and belts upstream.
        let chain_flow = n.source_rate
            + ksum(n.terms.iter().filter(|&&t| self.role(t) == Role::Producer).map(|&t| self.vts[t].rate));
        let lane_most = if n.item2.is_some() { jmax(n.source_rate, n.source_rate2) } else { chain_flow };
        self.weave_ok = self
            .weave
            .as_ref()
            .is_some_and(|w| self.ug_allowed && lane_most <= w.throughput / 2.0 * self.tun.weave_belt_share);
        for &t in &n.terms {
            self.need[t] = self.term_k[t];
        }
        self.paired = n.item2.is_some();
        self.surplus = [n.source_rate, n.source_rate2];
        if self.paired {
            self.lane_load = [n.source_rate, n.source_rate2];
        } else {
            self.lane_load = [n.source_rate / 2.0, n.source_rate / 2.0];
        }
        let mut r = Routed::new();
        self.routed[n.idx] = None;

        let mut starts: Vec<Start> = Vec::new();
        if start_term < 0 {
            // A lane pair's port with another port right beside it leaves the stitch no room to join the pair's belts:
            // such tiles cost a lot.
            let near_ports: Vec<i32> = self
                .nets
                .iter()
                .filter(|m| m.idx != n.idx && (self.paired || m.item2.is_some()))
                .filter_map(|m| self.routed[m.idx].as_ref().map(|r| r.source_tile).filter(|&t| t >= 0))
                .collect();
            for (i, &t) in n.port_tiles.iter().enumerate() {
                if !self.placeable(t) {
                    continue;
                }
                let crowded = near_ports
                    .iter()
                    .any(|&q| (self.dims.x(q) - self.dims.x(t)).abs() + (self.dims.y(q) - self.dims.y(t)).abs() == 1);
                let c = self.belt_cost0(t) + (if crowded { 60.0 } else { 0.0 });
                // A shared belt, or one whose port moves onto the ring, enters straight from the edge (lanes stay put).
                let straight = self.paired
                    || (self.config.ports_on_ring
                        && n.port_out[i] >= 0
                        && self.dims.in_box(self.dims.x(t), self.dims.y(t)));
                for d in 0..4 {
                    if d != n.port_out[i] && (!straight || d == (n.port_out[i] + 2) % 4) {
                        starts.push(Start { state: Self::st(t, d, BELT), g: c, opt: -1 });
                    }
                }
            }
        } else {
            let st = start_term as usize;
            let opts: Vec<i32> = start_opts
                .unwrap_or_else(|| self.term_opts[st].clone())
                .into_iter()
                .filter(|&o| self.placeable(self.opt_belt[o as usize]) && self.placeable(self.opt_ins[o as usize]))
                .collect();
            for o in opts {
                let ou = o as usize;
                let c = self.belt_cost0(self.opt_belt[ou]) + self.ins_cost(self.opt_ins[ou], self.opt_long[ou]);
                for d in 0..4 {
                    let v = self.opt_term[ou];
                    if !self.paired || self.role(v) != Role::Producer || self.drop_lane(ou, d, d) == self.vts[v].slot {
                        starts.push(Start { state: Self::st(self.opt_belt[ou], d, BELT), g: c, opt: o });
                    }
                }
            }
        }
        // A sushi loop runs back into its first belt: start where a belt can stand behind it.
        if self.closing {
            let closable: Vec<Start> = starts
                .iter()
                .filter(|st| {
                    let (t, d) = (st.state >> 3, (st.state >> 1) & 3);
                    self.feeder_tile(t, d)
                        .is_some_and(|q| self.placeable(q) && (st.opt < 0 || self.opt_ins[st.opt as usize] != q))
                })
                .cloned()
                .collect();
            if !closable.is_empty() {
                starts = closable;
            }
        }
        if starts.is_empty() {
            return self.fail(n, "no free start tile".into(), r);
        }

        // Legs are committed on a stack; when a leg finds no path, the previous one is undone and its goal state banned,
        // so the chain can end that leg somewhere that does not trap it. A chain fed only by its port may branch
        // anywhere; producers on it must all be passed first.
        if start_term < 0 && n.terms.iter().all(|&t| self.role(t) != Role::Producer) {
            r.branch_from_belt = 0;
        }
        let mut legs: Vec<LegRec> = Vec::new();
        let mut leg1 = true;
        let mut current: Vec<Start> = starts;
        let mut banned: HashSet<i32> = HashSet::new();
        let mut backtracks = 0;
        loop {
            // The start option counts as visited while searching leg 1; claim() books it on commit.
            if leg1 && start_term >= 0 {
                let st = start_term as usize;
                self.need[st] -= 1;
                self.surplus[self.vts[st].slot] += self.share(st);
            }
            let goes_on = !n.out_tiles.is_empty() || self.closing;
            self.output_leg = goes_on && n.terms.iter().all(|&t| self.need[t] <= 0);
            // The last terminal ends the chain only when there is no output port (or loop start) to go on to.
            let final_ = self.output_leg || (self.remaining_visits(n) == 1 && !goes_on);
            // Following a remembered order: head for the first terminal in it that still needs a visit.
            self.leg_target = match &self.order {
                Some(o) => {
                    o.iter().copied().find(|&t| self.need[t] > 0 && self.claimable(t)).map(|t| t as i32).unwrap_or(-1)
                }
                None => -1,
            };
            let head = if leg1 { -1 } else { current[0].state };
            let starts: Vec<Start> = if leg1 {
                current.clone()
            } else {
                let mut v = current.clone();
                v.extend(self.branch_starts(&r, head));
                v
            };
            let found = self.search(n, &starts, final_, leg1, &banned);
            self.leg_target = -1;
            let was_output_leg = self.output_leg;
            self.output_leg = false;
            if leg1 && start_term >= 0 {
                let st = start_term as usize;
                self.need[st] += 1;
                self.surplus[self.vts[st].slot] -= self.share(st);
            }
            if found < 0 {
                if !legs.is_empty() && backtracks < self.tun.max_backtracks {
                    backtracks += 1;
                    let mut last = legs.pop().unwrap();
                    self.undo_leg(&mut r, last.belts, last.ug_in, last.ug_out, last.chans, last.claims, last.tiles);
                    while r.splitters.len() > last.splitters {
                        let sp = r.splitters.pop().unwrap();
                        self.occ_belt[sp[1] as usize] -= 1;
                        self.own_belt_stamp[sp[1] as usize] = 0;
                        self.accept(sp[1], AK_SPLITTER, sp[2], -1);
                    }
                    while r.dead_ends.len() > last.dead_ends {
                        let e = r.dead_ends.pop().unwrap();
                        self.remove_dead_end(e);
                    }
                    while r.reserved.len() > last.reserved {
                        let t = r.reserved.pop().unwrap();
                        self.own_stamp[t as usize] = 0;
                    }
                    r.branch_from_belt = last.branch_from_belt;
                    self.lane_load = last.lanes;
                    r.source_tile = last.source_tile;
                    last.banned.insert(last.done);
                    current = last.starts;
                    leg1 = last.leg1;
                    banned = last.banned;
                    continue;
                }
                let detail = n
                    .terms
                    .iter()
                    .filter(|&&t| self.need[t] > 0)
                    .map(|&t| {
                        let free = self.term_opts[t]
                            .iter()
                            .filter(|&&o| {
                                self.own_stamp[self.opt_ins[o as usize] as usize] != self.stamp
                                    && self.own_stamp[self.opt_belt[o as usize] as usize] != self.stamp
                            })
                            .count();
                        format!(
                            "t{} {} need {} free opts {}/{} share {} slot {} claimable {}",
                            t,
                            role_letter(self.role(t)),
                            self.need[t],
                            free,
                            self.term_opts[t].len(),
                            java_double(self.share(t)),
                            self.vts[t].slot,
                            self.claimable(t)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let reach = if legs.is_empty() {
                    // Diagnostic: belt-step reachability from the start tiles over tiles this net may use.
                    let mut seen: HashSet<i32> = HashSet::new();
                    let mut q: VecDeque<i32> = VecDeque::new();
                    for st0 in &current {
                        let t = st0.state >> 3;
                        if seen.insert(t) {
                            q.push_back(t);
                        }
                    }
                    while let Some(c) = q.pop_front() {
                        for dd in 0..4 {
                            let x = c + self.d_idx[dd];
                            if self.in_grid(x) && self.placeable(x) && seen.insert(x) {
                                q.push_back(x);
                            }
                        }
                    }
                    let g: usize = n
                        .terms
                        .iter()
                        .filter(|&&t| self.claimable(t))
                        .map(|&t| {
                            self.term_opts[t].iter().filter(|&&o| seen.contains(&self.opt_belt[o as usize])).count()
                        })
                        .sum();
                    format!(" starts {} reach {} goals reachable {}", current.len(), seen.len(), g)
                } else {
                    String::new()
                };
                let why = format!(
                    "leg {} found no path after {} backtracks (surplus {}, final {}): {}{}",
                    legs.len() + 1,
                    backtracks,
                    fixed(0.0 + self.surplus[0] + self.surplus[1], 2),
                    final_,
                    detail,
                    reach
                );
                return self.fail(n, why, r);
            }
            let fu = found as usize;
            let s = self.done_state[fu];
            legs.push(LegRec {
                starts: current.clone(),
                leg1,
                belts: r.belts.len(),
                ug_in: r.ug_in.len(),
                ug_out: r.ug_out.len(),
                chans: r.chans.len(),
                claims: r.claims.len(),
                tiles: r.tiles.len(),
                source_tile: r.source_tile,
                banned: std::mem::take(&mut banned),
                done: s,
                splitters: r.splitters.len(),
                dead_ends: r.dead_ends.len(),
                reserved: r.reserved.len(),
                branch_from_belt: r.branch_from_belt,
                lanes: self.lane_load,
            });
            // A leg that starts on a branch leaves the old head as a leaf.
            let mut first = s;
            while self.par[first as usize] != -1 {
                first = self.par[first as usize];
            }
            let branched = !leg1 && (first >> 3) != (head >> 3);
            let (go, gs) = (self.done_opt[fu], self.done_stub[fu]);
            self.commit_leg(n, &mut r, s, go, leg1, gs);
            if leg1 {
                self.loop_start = first;
            }
            if branched {
                let hd = (head >> 1) & 3;
                let t2 = (head >> 3) + self.d_idx[hd as usize];
                if self.in_grid(t2) {
                    self.add_dead_end(&mut r, t2, hd);
                    if self.own_stamp[t2 as usize] != self.stamp {
                        self.own_stamp[t2 as usize] = self.stamp;
                        r.reserved.push(t2);
                    }
                }
            }
            if r.branch_from_belt < 0 && n.terms.iter().all(|&t| !(self.role(t) == Role::Producer && self.need[t] > 0))
            {
                r.branch_from_belt = r.belts.len() as i32;
            }
            leg1 = false;
            if was_output_leg && !self.closing {
                r.out_tile = s >> 3;
            }
            if n.terms.iter().all(|&t| self.need[t] <= 0)
                && ((n.out_tiles.is_empty() && !self.closing) || was_output_leg)
            {
                let hd = (s >> 1) & 3;
                let t2 = (s >> 3) + self.d_idx[hd as usize];
                if self.in_grid(t2) && !self.closing {
                    self.add_dead_end(&mut r, t2, hd);
                }
                r.ok = true;
                let mut order: Vec<usize> = Vec::new();
                for &o in &r.claims {
                    let t = self.opt_term[o as usize];
                    if !order.contains(&t) {
                        order.push(t);
                    }
                }
                self.net_order[n.idx] = Some(order);
                self.routed[n.idx] = Some(Rc::new(r));
                return true;
            }
            current = vec![Start { state: s, g: 0.0, opt: -1 }];
        }
    }

    /// The tile behind belt tile [t] heading [d] (where a belt runs straight into it), if on the grid.
    fn feeder_tile(&self, t: i32, d: i32) -> Option<i32> {
        let (x, y) = (self.dims.x(t) - self.d_x[d as usize], self.dims.y(t) - self.d_y[d as usize]);
        self.dims.in_full(x, y).then(|| t - self.d_idx[d as usize])
    }

    /// Where a sushi loop's last belt may stand to run into its first ([loop_start]): behind it heading its way, or
    /// beside it heading into it (the first belt then curves; nothing else feeds it). Each with that heading.
    fn close_goals(&self) -> Vec<(i32, i32)> {
        if self.loop_start < 0 {
            return vec![];
        }
        let (s, d0) = (self.loop_start >> 3, (self.loop_start >> 1) & 3);
        [d0, (d0 + 1) % 4, (d0 + 3) % 4]
            .into_iter()
            .filter_map(|h| self.feeder_tile(s, h).map(|q| (q, h)))
            .filter(|&(q, _)| self.placeable(q) && !self.out_of_bound(q))
            .collect()
    }

    /// Branch starts (B9): a splitter on a straight trunk belt placed after every producer was visited, with its second
    /// half beside it; the branch leaves from that half. The leg's search picks a branch only when it beats continuing
    /// from the head.
    fn branch_starts(&mut self, r: &Routed, head: i32) -> Vec<Start> {
        self.branch_from.clear();
        if !self.config.trick("B9") || r.branch_from_belt < 0 || self.closing {
            return vec![];
        }
        let mut out = Vec::new();
        let head_tile = head >> 3;
        let claimed_belts: HashSet<i32> = r.claims.iter().map(|&o| self.opt_belt[o as usize]).collect();
        let split_tiles: HashSet<i32> = r.splitters.iter().flat_map(|sp| [sp[0], sp[1]]).collect();
        for k in r.branch_from_belt as usize..r.belts.len() {
            let e = r.belts[k];
            let b = e >> 2;
            let h = e & 3;
            if b == head_tile || claimed_belts.contains(&b) || split_tiles.contains(&b) {
                continue;
            }
            let behind = b - self.d_idx[h as usize];
            let front = b + self.d_idx[h as usize];
            if !self.in_grid(behind)
                || self.own_belt_stamp[behind as usize] != self.stamp
                || self.own_dir[behind as usize] != h
                || split_tiles.contains(&behind)
            {
                continue;
            }
            if !self.in_grid(front) || self.own_belt_stamp[front as usize] != self.stamp {
                continue;
            }
            for side in [(h + 1) % 4, (h + 3) % 4] {
                let s_tile = b + self.d_idx[side as usize];
                if !self.placeable(s_tile) || !self.placeable(s_tile + self.d_idx[h as usize]) {
                    continue;
                }
                let back = s_tile - self.d_idx[h as usize];
                if self.in_grid(back) && self.own_belt_stamp[back as usize] == self.stamp {
                    continue;
                }
                // Anything belt-like behind the second half would feed foreign items into the splitter.
                let foreign = if self.in_grid(back) && self.occ_belt[back as usize] > 0 {
                    self.tun.dead_end_conflict as f32 * 10.0
                } else {
                    0.0
                };
                out.push(Start {
                    state: Self::st(s_tile, h, BELT),
                    g: self.belt_cost0(s_tile) + self.tun.splitter_cost as f32 + foreign,
                    opt: -1,
                });
                self.branch_from.insert(s_tile, b);
            }
        }
        out
    }

    /// Takes back everything committed after the given list sizes (one or more legs).
    #[allow(clippy::too_many_arguments)]
    fn undo_leg(
        &mut self,
        r: &mut Routed,
        belts: usize,
        ug_in: usize,
        ug_out: usize,
        chans: usize,
        claims: usize,
        tiles: usize,
    ) {
        while r.claims.len() > claims {
            let o = r.claims.pop().unwrap() as usize;
            let hs = r.heat_slots.pop().unwrap();
            if hs >= 0 {
                self.occ_heat[hs as usize] -= 1;
            }
            let v = self.opt_term[o];
            self.need[v] += 1;
            let sh = self.share(v);
            self.surplus[self.vts[v].slot] -= if self.role(v) == Role::Producer { sh } else { -sh };
        }
        while r.belts.len() > belts {
            let e = r.belts.pop().unwrap();
            let t = e >> 2;
            self.occ_belt[t as usize] -= 1;
            self.own_belt_stamp[t as usize] = 0;
            self.accept(t, AK_BELT, e & 3, -1);
        }
        while r.ug_in.len() > ug_in {
            let e = r.ug_in.pop().unwrap();
            let t = e >> 2;
            self.occ_belt[t as usize] -= 1;
            self.own_belt_stamp[t as usize] = 0;
            self.accept(t, AK_UG_IN, e & 3, -1);
        }
        while r.ug_out.len() > ug_out {
            let e = r.ug_out.pop().unwrap();
            let t = e >> 2;
            self.occ_belt[t as usize] -= 1;
            self.own_belt_stamp[t as usize] = 0;
            self.accept(t, AK_UG_OUT, e & 3, -1);
        }
        r.ug_tier.truncate(ug_out.min(r.ug_tier.len()));
        while r.chans.len() > chans {
            let c = r.chans.pop().unwrap();
            self.occ_chan[c as usize] -= 1;
            self.own_chan_stamp[c as usize] = 0;
        }
        while r.tiles.len() > tiles {
            let t = r.tiles.pop().unwrap();
            self.occ_tile[t as usize] -= 1;
            self.own_stamp[t as usize] = 0;
        }
    }

    fn fail(&mut self, n: &RNet, why: String, r: Routed) -> bool {
        self.log.push(format!("net {} ({}): {}", n.plan_id, n.item, why));
        self.release(&r);
        self.routed[n.idx] = None;
        false
    }

    fn machine_center_of(&self, m: i32) -> Tile {
        let pm = self.p.placement.machines.iter().find(|pm| pm.id == m).expect("a placed machine");
        let r = self.p.placement.rect(self.plan, pm);
        Tile::new(r.x + r.w / 2, r.y + r.h / 2)
    }

    fn machine_center(&self, term: usize) -> Tile {
        self.machine_center_of(self.machine_of(term).expect("a machine terminal"))
    }

    fn consumer_centroid(&self, n: &RNet) -> (f64, f64) {
        let cs: Vec<Tile> =
            n.terms.iter().filter(|&&t| self.role(t) == Role::Consumer).map(|&t| self.machine_center(t)).collect();
        (average(cs.iter().map(|t| t.x as f64)), average(cs.iter().map(|t| t.y as f64)))
    }

    /// Producers by distance from the consumers, farthest first, so the chain flows towards them.
    fn ranked_producers(&self, n: &RNet) -> Vec<usize> {
        let (cx, cy) = self.consumer_centroid(n);
        let mut ps: Vec<(usize, f64)> = n
            .terms
            .iter()
            .copied()
            .filter(|&t| self.role(t) == Role::Producer && !self.term_opts[t].is_empty())
            .map(|t| {
                let c = self.machine_center(t);
                (t, (c.x as f64 - cx).abs() + (c.y as f64 - cy).abs())
            })
            .collect();
        ps.sort_by(|a, b| b.1.total_cmp(&a.1));
        ps.into_iter().map(|p| p.0).collect()
    }

    fn rank_options_far_first(&self, n: &RNet, opts: &[i32]) -> Vec<i32> {
        let (cx, cy) = self.consumer_centroid(n);
        // Called between attempts: the stamp and current chain still belong to the last one, so only the static
        // allowance counts here (route_net_from checks the rest).
        let open = |q: i32| self.allow_net[q as usize] == -1 || self.allow_net[q as usize] == n.idx as i32;
        let mut os: Vec<(i32, f64)> = opts
            .iter()
            .copied()
            .filter(|&o| open(self.opt_belt[o as usize]) && open(self.opt_ins[o as usize]))
            .map(|o| {
                let t = self.dims.tile(self.opt_belt[o as usize]);
                (o, (t.x as f64 - cx).abs() + (t.y as f64 - cy).abs())
            })
            .collect();
        os.sort_by(|a, b| b.1.total_cmp(&a.1));
        os.into_iter().map(|o| o.0).collect()
    }

    // ---- sinks (I7) ----
    fn solve_sinks(&mut self) {
        for (o, chest) in std::mem::take(&mut self.sink_claims) {
            let a = self.idx(o.ins_tile) as usize;
            let b = self.idx(chest) as usize;
            self.occ_tile[a] -= 1;
            self.occ_tile[b] -= 1;
        }
        let entries: Vec<(i32, Vec<AccessOption>)> = self.sink_options.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (term, opts) in entries {
            let k = self.sink_k[&term];
            let mut used: HashSet<i32> = HashSet::new();
            let keys: Vec<f32> = opts
                .iter()
                .map(|o| {
                    self.ins_cost(self.idx(o.ins_tile), false) + self.chest_cost(self.idx(Self::sink_chest_tile(o)))
                })
                .collect();
            let mut ranked: Vec<usize> = (0..opts.len()).collect();
            ranked.sort_by(|&a, &b| keys[a].total_cmp(&keys[b]));
            let mut taken = 0;
            for oi in ranked {
                if taken == k {
                    break;
                }
                let o = &opts[oi];
                let a = self.idx(o.ins_tile);
                let b = self.idx(Self::sink_chest_tile(o));
                if used.contains(&a) || used.contains(&b) {
                    continue;
                }
                used.insert(a);
                used.insert(b);
                self.occ_tile[a as usize] += 1;
                self.occ_tile[b as usize] += 1;
                self.sink_claims.push((o.clone(), Self::sink_chest_tile(o)));
                taken += 1;
            }
            if taken < k {
                self.log.push(format!("sink terminal {}: only {} of {} options", term, taken, k));
            }
        }
    }

    fn sink_chest_tile(o: &AccessOption) -> Tile {
        o.belt_tile
    }

    // ---- iteration loop ----
    pub(crate) fn overuse_at(&self, t: i32) -> i32 {
        let tu = t as usize;
        0.max(self.occ_tile[tu] - 1)
            + self.dead_end_conflicts(t)
            + self.pipes.as_ref().map(|p| p.adjacency_overuse(self, t)).unwrap_or(0)
            + (if self.occ_heat[tu] > 0 { self.occ_tile[tu] } else { 0 })
    }

    fn total_overuse(&self) -> i32 {
        let mut o = 0;
        for t in 0..self.n {
            o += self.overuse_at(t);
        }
        for c in 0..self.ch as usize {
            o += 0.max(self.occ_chan[c] - 1);
        }
        o + self.pipes.as_ref().map(|p| p.channel_overuse()).unwrap_or(0)
    }

    fn touches_overuse(&self, i: usize) -> bool {
        let Some(r) = &self.routed[i] else { return true };
        r.tiles.iter().any(|&t| self.overuse_at(t) > 0)
            || r.chans.iter().any(|&c| self.occ_chan[c as usize] > 1)
            || r.dead_ends.iter().any(|&e| self.belt_accept[e as usize] > 0)
    }

    /// Whether chain [w] (>= 0) or fluid net -1 - [w] is routed.
    fn ok_w(&self, w: i32) -> bool {
        if w >= 0 {
            self.routed[w as usize].as_ref().is_some_and(|r| r.ok)
        } else {
            self.pipes.as_ref().unwrap().ok((-1 - w) as usize)
        }
    }

    fn pipe_touches_overuse(&self, i: usize) -> bool {
        self.pipes.as_ref().unwrap().touches_overuse(self, i)
    }

    fn reroute_w(&mut self, w: i32) {
        if w >= 0 {
            self.rip_up(w as usize);
            self.route_chain(w as usize);
        } else {
            self.with_pipes(|pr, pf| {
                pr.rip_up(pf, (-1 - w) as usize);
                pr.route(pf, (-1 - w) as usize);
            });
        }
    }

    /// Runs [f] on the pipe router and this path finder (the router is taken out while it runs).
    pub(crate) fn with_pipes<T>(&mut self, f: impl FnOnce(&mut PipeRouter, &mut Self) -> T) -> T {
        let mut pr = self.pipes.take().expect("pipe routing");
        let out = f(&mut pr, self);
        self.pipes = Some(pr);
        out
    }

    fn failed_fluids(&self) -> Vec<i32> {
        self.pipes.as_ref().map(|p| p.failed()).unwrap_or_default()
    }

    fn unrouted(&self) -> Vec<usize> {
        self.nets.iter().filter(|n| !self.routed[n.idx].as_ref().is_some_and(|r| r.ok)).map(|n| n.idx).collect()
    }

    fn add_history(&mut self) {
        for t in 0..self.n {
            let o = self.overuse_at(t);
            if o > 0 {
                self.hist[t as usize] += (self.tun.h_fac * o as f64) as f32;
            }
        }
        for c in 0..self.ch as usize {
            let o = self.occ_chan[c] - 1;
            if o > 0 {
                self.hist_chan[c] += (self.tun.h_fac * o as f64) as f32;
            }
        }
        if let Some(pr) = self.pipes.as_mut() {
            pr.update_history();
        }
    }

    pub fn run(mut self) -> RouteResult {
        let t0 = Instant::now();
        if self.config.fluids.mode == "pipes" {
            self.pipes = Some(PipeRouter::new(&self));
        }
        let fluid_count = self.pipes.as_ref().map(|p| p.count()).unwrap_or(0);
        // Belt chains (>= 0) and fluid nets (encoded as -1 - i), longest first.
        let mut order: Vec<(i32, i32)> = self.nets.iter().map(|n| (n.idx as i32, n.hpwl)).collect();
        for i in 0..fluid_count {
            order.push((-1 - i as i32, self.pipes.as_ref().unwrap().hpwl(i)));
        }
        order.sort_by(|a, b| b.1.cmp(&a.1));
        let order: Vec<i32> = order.into_iter().map(|o| o.0).collect();
        let mut best = i32::MAX;
        let mut since_best = 0;
        // Routes of the best iteration: negotiation can wander off from it, and the endgame starts there.
        let mut best_routes: Option<Vec<Option<Rc<Routed>>>> = None;
        let mut best_pipes: Option<Vec<Option<Rc<crate::route::pipes::PRouted>>>> = None;
        // History as it stood at the best iteration: later detours smear it away from the real hotspots.
        let mut hist_best = self.hist.clone();
        let mut hist_chan_best = self.hist_chan.clone();
        let mut iter = 0;
        let mut overuse = i32::MAX;
        let mut unrouted: Vec<usize> = self.nets.iter().map(|n| n.idx).collect();
        let mut failed_fluids: Vec<i32> = vec![];
        let stop_negotiation = || past(self.p.deadline) || past(self.p.negotiation_deadline);
        while iter < self.tun.max_iterations && !stop_negotiation() {
            iter += 1;
            let todo: Vec<i32> = if iter <= self.tun.full_reroute_iterations {
                order.clone()
            } else {
                order
                    .iter()
                    .copied()
                    .filter(|&w| {
                        !self.ok_w(w)
                            || (if w >= 0 {
                                self.touches_overuse(w as usize)
                            } else {
                                self.pipe_touches_overuse((-1 - w) as usize)
                            })
                    })
                    .collect()
            };
            for w in todo {
                self.reroute_w(w);
            }
            self.solve_sinks();
            unrouted = self.unrouted();
            failed_fluids = self.failed_fluids();
            overuse = self.total_overuse();
            let score = overuse + self.tun.unrouted_penalty * (unrouted.len() + failed_fluids.len()) as i32;
            self.trace.push(score);
            let tl = self.trace.len();
            if past(self.p.soft_deadline) && tl >= 5 && self.trace[tl - 1] as f64 > self.trace[tl - 5] as f64 * 0.9 {
                self.log.push(format!(
                    "iter {}: past the soft deadline and no longer converging ({} -> {}): stop",
                    iter,
                    self.trace[tl - 5],
                    self.trace[tl - 1]
                ));
                break;
            }
            if self.tun.trace_detail {
                self.log_iteration(iter, unrouted.len());
            }
            if overuse == 0 && unrouted.is_empty() && failed_fluids.is_empty() {
                break;
            }
            if score < best {
                best = score;
                since_best = 0;
                best_routes = Some(self.routed.clone());
                best_pipes = self.pipes.as_ref().map(|p| p.saved_all());
                hist_best.copy_from_slice(&self.hist);
                hist_chan_best.copy_from_slice(&self.hist_chan);
            } else {
                since_best += 1;
                if since_best >= self.tun.stagnation_stop {
                    break;
                }
            }
            // History and present-congestion factor.
            self.add_history();
            self.p_fac = (self.p_fac * self.tun.p_mult as f32).min(self.tun.p_fac_max as f32);
        }
        let negotiation_work = self.expansions;
        if overuse + self.tun.unrouted_penalty * (unrouted.len() + failed_fluids.len()) as i32 > best {
            if let Some(br) = &best_routes {
                for i in 0..self.nets.len() {
                    self.rip_up(i);
                }
                if self.pipes.is_some() {
                    self.with_pipes(|pr, pf| {
                        for i in 0..pr.count() {
                            pr.rip_up(pf, i);
                        }
                    });
                }
                for (i, r) in br.iter().enumerate() {
                    self.restore(i, r.clone());
                }
                if let Some(bp) = &best_pipes {
                    self.with_pipes(|pr, pf| {
                        for (i, r) in bp.iter().enumerate() {
                            pr.restore(pf, i, r.clone());
                        }
                    });
                }
                self.solve_sinks();
                unrouted = self.unrouted();
                failed_fluids = self.failed_fluids();
                overuse = self.total_overuse();
                self.log.push(format!(
                    "back to the best iteration: overuse {}, unrouted {}",
                    overuse,
                    unrouted.len() + failed_fluids.len()
                ));
            }
        }
        if (overuse > 0 || !unrouted.is_empty() || !failed_fluids.is_empty())
            && overuse
                <= self
                    .tun
                    .endgame_max_overuse
                    .max((self.tun.endgame_overuse_per_chain * self.nets.len() as f64) as i32)
            && (unrouted.len() + failed_fluids.len()) as i32 <= self.tun.endgame_max_unrouted
        {
            let before = format!("overuse {}, unrouted {}", overuse, unrouted.len() + failed_fluids.len());
            let budget = if self.p.untimed_endgame {
                None
            } else {
                Some((negotiation_work as f64 * self.tun.endgame_time_factor) as i64)
            };
            let rounds = self.endgame(&order, budget);
            unrouted = self.unrouted();
            failed_fluids = self.failed_fluids();
            overuse = self.total_overuse();
            self.log.push(format!(
                "endgame from {}: {} rounds, now overuse {}, unrouted {}",
                before,
                rounds,
                overuse,
                unrouted.len() + failed_fluids.len()
            ));
        }
        let success = overuse == 0 && unrouted.is_empty() && failed_fluids.is_empty();
        if !success {
            self.log_failures();
        }
        // Congestion map for the placer: history at the best iteration plus the conflicts still left.
        let mut history: IndexMap<Tile, f64> = IndexMap::new();
        for y in 0..self.h {
            for x in 0..self.w {
                let i = self.dims.idx(x, y);
                let mut left = self.overuse_at(i);
                let mut hc = 0.0f32;
                for k in 0..4 {
                    let c = (k * self.n + i) as usize;
                    left += 0.max(self.occ_chan[c] - 1);
                    hc += hist_chan_best[c];
                }
                let v = (hist_best[i as usize] + hc) as f64 + self.tun.feedback_overuse_weight * left as f64;
                if v > 0.0 {
                    history.insert(Tile::new(x, y), v);
                }
            }
        }
        let ents = self.entities();
        let n = self.n;
        let mut failed_nets: Vec<i32> = unrouted.iter().map(|&i| self.nets[i].plan_id).collect();
        failed_nets.extend(failed_fluids.iter().copied());
        let mut sources: Vec<SourceSpec> = Vec::new();
        for nt in &self.nets {
            let Some(r) = self.routed[nt.idx].as_ref().filter(|r| r.source_tile >= 0) else { continue };
            let t = self.dims.tile(r.source_tile);
            match &nt.item2 {
                None => sources
                    .push(SourceSpec { port: nt.src_port, ..SourceSpec::new(t, nt.item.clone(), nt.source_rate) }),
                Some(item2) => {
                    if nt.source_rate > 0.0 {
                        sources.push(SourceSpec {
                            lane: 0,
                            port: nt.src_port,
                            ..SourceSpec::new(t, nt.item.clone(), nt.source_rate)
                        });
                    }
                    if nt.source_rate2 > 0.0 {
                        sources.push(SourceSpec {
                            lane: 1,
                            port: nt.src_port2,
                            ..SourceSpec::new(t, item2.clone(), nt.source_rate2)
                        });
                    }
                }
            }
        }
        if let Some(pr) = &self.pipes {
            sources.extend(pr.sources(&self));
        }
        let mut outputs: Vec<OutputSpec> = self
            .nets
            .iter()
            .filter_map(|nt| {
                self.routed[nt.idx].as_ref().filter(|r| r.out_tile >= 0).map(|r| OutputSpec {
                    port: nt.out_port,
                    ..OutputSpec::new(self.dims.tile(r.out_tile), nt.item.clone(), nt.out_rate)
                })
            })
            .collect();
        if let Some(pr) = &self.pipes {
            outputs.extend(pr.outputs(&self));
        }
        // (Each conflict tile once, in row-major order.)
        let conflicts: Vec<Tile> = if success {
            vec![]
        } else {
            let mut c: BTreeSet<i32> = BTreeSet::new();
            for t in 0..n {
                if self.overuse_at(t) > 0 {
                    c.insert(t);
                }
            }
            for chn in 0..self.ch {
                if self.occ_chan[chn as usize] > 1 {
                    c.insert(chn % n);
                }
            }
            if let Some(pr) = &self.pipes {
                for t in pr.channel_conflicts(&self) {
                    c.insert(t);
                }
            }
            for nt in &self.nets {
                if self.routed[nt.idx].as_ref().is_some_and(|r| r.ok) {
                    continue;
                }
                for m in self.distinct_machines(nt) {
                    c.insert(self.idx(self.machine_center_of(m)));
                }
            }
            c.iter().map(|&t| self.dims.tile(t)).collect()
        };
        let unreached =
            if success { vec![] } else { self.pipes.as_ref().map(|p| p.unreached_tiles(&self)).unwrap_or_default() };
        let conflict_nets: IndexMap<Tile, Vec<i32>> = if success {
            IndexMap::new()
        } else {
            let mut m: IndexMap<Tile, Vec<i32>> = IndexMap::new();
            for t in 0..n {
                if self.overuse_at(t) > 0 && m.len() < 40 {
                    let mut ids: Vec<i32> = Vec::new();
                    let mut add = |id: i32| {
                        if !ids.contains(&id) {
                            ids.push(id);
                        }
                    };
                    for nt in &self.nets {
                        if let Some(r) = &self.routed[nt.idx] {
                            if r.tiles.contains(&t) || r.dead_ends.iter().any(|&e| e >> 2 == t) {
                                add(nt.plan_id);
                            }
                        }
                    }
                    if let Some(pr) = &self.pipes {
                        for id in pr.plan_nets_near(&self, t) {
                            add(id);
                        }
                    }
                    ids.sort_unstable();
                    m.insert(self.dims.tile(t), ids);
                }
            }
            for chn in 0..self.ch {
                if self.occ_chan[chn as usize] > 1 && m.len() < 40 {
                    let t = self.dims.tile(chn % n);
                    if !m.contains_key(&t) {
                        let mut ids: Vec<i32> = Vec::new();
                        for nt in &self.nets {
                            if self.routed[nt.idx].as_ref().is_some_and(|r| r.chans.contains(&chn))
                                && !ids.contains(&nt.plan_id)
                            {
                                ids.push(nt.plan_id);
                            }
                        }
                        m.insert(t, ids);
                    }
                }
            }
            m
        };
        let chain_stats: Vec<ChainStat> = self
            .nets
            .iter()
            .filter_map(|nt| {
                let r = self.routed[nt.idx].as_ref().filter(|r| r.ok)?;
                let mut pts: Vec<Tile> =
                    self.distinct_machines(nt).into_iter().map(|m| self.machine_center_of(m)).collect();
                if r.source_tile >= 0 {
                    pts.push(self.dims.tile(r.source_tile));
                }
                let hp = (pts.iter().map(|t| t.x).max().unwrap() - pts.iter().map(|t| t.x).min().unwrap())
                    + (pts.iter().map(|t| t.y).max().unwrap() - pts.iter().map(|t| t.y).min().unwrap());
                let machines: IndexSet<Option<i32>> = nt.terms.iter().map(|&t| self.machine_of(t)).collect();
                Some(ChainStat {
                    item: nt.item.clone(),
                    terminals: machines.len() as i32 + if nt.port_tiles.is_empty() { 0 } else { 1 },
                    hpwl: hp,
                    tiles: (r.belts.len() + r.ug_in.len() + r.ug_out.len()) as i32,
                })
            })
            .collect();
        let stats = RouteStats {
            belts: ents.iter().filter(|e| e.kind == Kind::Belt).count() as i32,
            undergrounds: ents.iter().filter(|e| e.kind == Kind::UgIn).count() as i32,
            inserters: ents.iter().filter(|e| e.kind == Kind::Inserter).count() as i32,
        };
        let mut log = std::mem::take(&mut self.log);
        log.push(format!("trace {}", kotlin_list(self.trace.iter())));
        RouteResult {
            success,
            entities: ents,
            iterations: iter,
            overuse: if overuse == i32::MAX { -1 } else { overuse },
            history,
            raw_history: self.hist.clone(),
            failed_nets,
            sources,
            outputs,
            conflicts,
            unreached,
            conflict_nets,
            di: self.di.clone(),
            stats,
            chains: self.nets.len() as i32,
            chain_stats,
            millis: t0.elapsed().as_millis() as i64,
            log,
        }
    }

    /// The machines of a chain's terminals, each once, in order.
    fn distinct_machines(&self, n: &RNet) -> Vec<i32> {
        let mut ms: Vec<i32> = Vec::new();
        for &t in &n.terms {
            if let Some(m) = self.machine_of(t) {
                if !ms.contains(&m) {
                    ms.push(m);
                }
            }
        }
        ms
    }

    /// route.trace_detail: what collides after iteration [iter].
    fn log_iteration(&mut self, iter: i32, unrouted: usize) {
        let (mut tile_o, mut dead_o, mut chan_o) = (0, 0, 0);
        for t in 0..self.n {
            tile_o += 0.max(self.occ_tile[t as usize] - 1);
            dead_o += self.dead_end_conflicts(t);
        }
        for c in 0..self.ch as usize {
            chan_o += 0.max(self.occ_chan[c] - 1);
        }
        let belt_tiles: usize = self
            .nets
            .iter()
            .map(|n| self.routed[n.idx].as_ref().map(|r| r.belts.len() + r.ug_in.len() + r.ug_out.len()).unwrap_or(0))
            .sum();
        // What collides: belt/belt, belt/inserter, inserter/inserter, anything with a sink, pin tiles.
        let (mut bb, mut bi, mut ii, mut sk, mut pins) = (0, 0, 0, 0, 0);
        let sink_tiles: HashSet<i32> =
            self.sink_claims.iter().flat_map(|(o, c)| [self.idx(o.ins_tile), self.idx(*c)]).collect();
        for t in 0..self.n {
            let tu = t as usize;
            if self.occ_tile[tu] > 1 {
                let ins = self.occ_tile[tu] - self.occ_belt[tu];
                if sink_tiles.contains(&t) {
                    sk += 1;
                } else if self.occ_belt[tu] >= 2 && ins == 0 {
                    bb += 1;
                } else if self.occ_belt[tu] >= 1 && ins >= 1 {
                    bi += 1;
                } else {
                    ii += 1;
                }
                if self.pin_count[tu] > 0 {
                    pins += 1;
                }
            }
        }
        self.log.push(format!(
            "iter {}: tile {} (belt/belt {}, belt/ins {}, ins/ins {}, sink {}, on pin tiles {}) dead {} chan {} unrouted {} beltTiles {} pFac {}",
            iter, tile_o, bb, bi, ii, sk, pins, dead_o, chan_o, unrouted, belt_tiles, java_float(self.p_fac)
        ));
    }

    /// When routing failed: the first overused tiles and channels and who uses them.
    fn log_failures(&mut self) {
        let mut reported = 0;
        let mut lines = Vec::new();
        for t in 0..self.n {
            if self.overuse_at(t) > 0 {
                let r0 = reported;
                reported += 1;
                if r0 >= 12 {
                    continue;
                }
                let mut users: Vec<String> = self
                    .nets
                    .iter()
                    .filter(|n| self.routed[n.idx].as_ref().is_some_and(|r| r.tiles.contains(&t)))
                    .map(|n| format!("net{}/{}", n.plan_id, n.idx))
                    .collect();
                users.extend(
                    self.sink_claims
                        .iter()
                        .filter(|(o, c)| self.idx(o.ins_tile) == t || self.idx(*c) == t)
                        .map(|(o, _)| format!("sink{}", o.terminal)),
                );
                users.extend(
                    self.nets
                        .iter()
                        .filter(|n| {
                            self.routed[n.idx].as_ref().is_some_and(|r| r.dead_ends.iter().any(|&e| e >> 2 == t))
                        })
                        .map(|n| format!("deadend{}/{}", n.plan_id, n.idx)),
                );
                let tu = t as usize;
                lines.push(format!(
                    "overused {}: occ {} belt {} deadEnd {} users {}",
                    self.dims.tile(t),
                    self.occ_tile[tu],
                    self.occ_belt[tu],
                    self.dead_end_at[tu],
                    kotlin_list(users)
                ));
            }
        }
        for c in 0..self.ch {
            let cu = c as usize;
            if self.occ_chan[cu] > 1 {
                let users: Vec<String> = self
                    .nets
                    .iter()
                    .filter(|n| self.routed[n.idx].as_ref().is_some_and(|r| r.chans.contains(&c)))
                    .map(|n| {
                        let cnt = self.routed[n.idx].as_ref().unwrap().chans.iter().filter(|&&x| x == c).count();
                        format!("net{}/{}x{}", n.plan_id, n.idx, cnt)
                    })
                    .collect();
                lines.push(format!(
                    "overused channel {}axis {} at {}: {} users {} hist {}",
                    if c >= 2 * self.n { "weave " } else { "" },
                    (c / self.n) % 2,
                    self.dims.tile(c % self.n),
                    self.occ_chan[cu],
                    kotlin_list(users),
                    java_float(self.hist_chan[cu])
                ));
            }
        }
        self.log.extend(lines);
    }

    // ---- endgame ----
    /// LNS endgame. Negotiation that stalls on a few conflicts keeps rerouting each net alone against the rest, and
    /// each comes back to the same tiles. Rip up every chain and pipe net near the conflicts, reroute them together in
    /// a shuffled order and negotiate among them for a few iterations; the region grows every few rounds that do not
    /// clear it. A round that ends worse than it started is undone. [budget]: A* expansions it may use (none: no
    /// limit but its rounds). Returns the rounds used.
    fn endgame(&mut self, order: &[i32], budget: Option<i64>) -> i32 {
        let n = self.n;
        let mut rnd = SplittableRandom::new(
            31i64
                .wrapping_mul(n as i64)
                .wrapping_add(self.nets.len() as i64)
                .wrapping_add(1_000_003i64.wrapping_mul(self.p.endgame_seed)),
        );
        let start_work = self.expansions;
        let mut round = 0;
        while round < self.tun.endgame_rounds
            && !past(self.p.deadline)
            && budget.is_none_or(|b| self.expansions - start_work < b)
        {
            let start = self.endgame_score();
            let seed_tiles = self.endgame_seeds();
            if seed_tiles.is_empty() {
                break;
            }
            round += 1;
            let r = self.tun.endgame_radius + (round - 1) / 4 * 2;
            let mut region = vec![false; n as usize];
            for &t in &seed_tiles {
                let (x0, y0) = (self.dims.x(t), self.dims.y(t));
                for y in y0 - r..=y0 + r {
                    for x in x0 - r..=x0 + r {
                        if self.dims.in_full(x, y) {
                            region[self.dims.idx(x, y) as usize] = true;
                        }
                    }
                }
            }
            let mut victims: Vec<i32> = order
                .iter()
                .copied()
                .filter(|&w| {
                    !self.ok_w(w)
                        || if w >= 0 {
                            let rr = self.routed[w as usize].as_ref().unwrap();
                            rr.tiles.iter().any(|&t| region[t as usize])
                                || rr.dead_ends.iter().any(|&e| region[(e >> 2) as usize])
                        } else {
                            self.pipes.as_ref().unwrap().touches_region((-1 - w) as usize, &region)
                        }
                })
                .collect();
            #[allow(clippy::type_complexity)]
            let saved: Vec<(i32, Option<Rc<Routed>>, Option<Rc<crate::route::pipes::PRouted>>)> = victims
                .iter()
                .map(|&w| {
                    if w >= 0 {
                        (w, self.routed[w as usize].clone(), None)
                    } else {
                        (w, None, self.pipes.as_ref().unwrap().saved((-1 - w) as usize))
                    }
                })
                .collect();
            for &w in &victims {
                self.rip_up_w(w);
            }
            rnd.shuffle(&mut victims);
            for &w in &victims {
                if w >= 0 {
                    self.route_chain(w as usize);
                } else {
                    self.with_pipes(|pr, pf| {
                        pr.route(pf, (-1 - w) as usize);
                    });
                }
            }
            for _ in 0..self.tun.endgame_iterations {
                self.solve_sinks();
                let mut todo: Vec<i32> = victims
                    .iter()
                    .copied()
                    .filter(|&w| {
                        !self.ok_w(w)
                            || (if w >= 0 {
                                self.touches_overuse(w as usize)
                            } else {
                                self.pipe_touches_overuse((-1 - w) as usize)
                            })
                    })
                    .collect();
                if todo.is_empty() {
                    break;
                }
                self.add_history();
                rnd.shuffle(&mut todo);
                for w in todo {
                    self.reroute_w(w);
                }
            }
            self.solve_sinks();
            if self.endgame_score() > start {
                for &w in &victims {
                    self.rip_up_w(w);
                }
                for &w in &victims {
                    let (_, r, pr) = saved.iter().find(|s| s.0 == w).unwrap().clone();
                    if w >= 0 {
                        self.restore(w as usize, r);
                    } else {
                        self.with_pipes(|p, pf| p.restore(pf, (-1 - w) as usize, pr));
                    }
                }
                self.solve_sinks();
            }
        }
        round
    }

    fn rip_up_w(&mut self, w: i32) {
        if w >= 0 {
            self.rip_up(w as usize);
        } else {
            self.with_pipes(|pr, pf| pr.rip_up(pf, (-1 - w) as usize));
        }
    }

    fn endgame_score(&self) -> i32 {
        self.total_overuse() + self.tun.unrouted_penalty * (self.unrouted().len() + self.failed_fluids().len()) as i32
    }

    fn endgame_seeds(&self) -> Vec<i32> {
        let mut s: Vec<i32> = Vec::new();
        for t in 0..self.n {
            if self.overuse_at(t) > 0 {
                s.push(t);
            }
        }
        for c in 0..self.ch {
            if self.occ_chan[c as usize] > 1 {
                s.push(c % self.n);
            }
        }
        if let Some(pr) = &self.pipes {
            s.extend(pr.channel_conflicts(self));
        }
        for nt in &self.nets {
            if self.routed[nt.idx].as_ref().is_some_and(|r| r.ok) {
                continue;
            }
            for m in self.distinct_machines(nt) {
                s.push(self.idx(self.machine_center_of(m)));
            }
            if let Some(&t) = nt.port_tiles.first() {
                s.push(t);
            }
        }
        if let Some(pr) = &self.pipes {
            for i in 0..pr.count() {
                if !pr.ok(i) {
                    s.extend(pr.seed_tiles(i));
                }
            }
        }
        let mut seen: HashSet<i32> = HashSet::new();
        s.retain(|t| seen.insert(*t));
        s
    }

    // ---- emission ----
    fn choose_inserter(&self, share: f64, from_belt: bool, long: bool, onto_belt: bool) -> String {
        if long {
            return "long-handed-inserter".to_string();
        }
        // Belt stacking: what goes onto a belt goes in stacks.
        if onto_belt && self.config.belt_stack_size > 1 {
            return STACK_INSERTER.to_string();
        }
        let g = &self.g;
        let mut allowed: Vec<&String> =
            self.config.inserters.allowed.iter().filter(|i| *i != "long-handed-inserter").collect();
        allowed.sort_by_key(|i| g.inserter(i).tier_cost);
        let rate = |i: &str| inserter_rate(g, i, self.config, from_belt, onto_belt);
        if let Some(i) = allowed.iter().find(|i| rate(i) >= share - 1e-9) {
            return (*i).clone();
        }
        let best = first_max_by(&allowed, |i| rate(i)).expect("an allowed inserter");
        allowed[best].clone()
    }

    /// [name], or an allowed inserter of its reach with slots for [filters] filters: the game drops an inserter given
    /// more than it has (Py logistic science: a long-handed inserter, 3 slots, with a 7-item blacklist never got built,
    /// its slaughterhouse's pineal glands never left, and the whole factory stood).
    fn with_filter_slots(&mut self, name: &str, filters: i32) -> String {
        let g = self.g.clone();
        let spec = g.inserter(name);
        if filters <= spec.filter_slots {
            return name.to_string();
        }
        let cands: Vec<&crate::data::game_constants::InserterSpec> = self
            .config
            .inserters
            .allowed
            .iter()
            .filter_map(|i| g.inserters.get(i))
            .filter(|s| s.reach == spec.reach && s.filter_slots >= filters && s.base_rate >= spec.base_rate - 1e-9)
            .collect();
        match first_min_by(&cands, |s| s.tier_cost as f64) {
            Some(i) => cands[i].name.clone(),
            None => {
                self.log.push(format!(
                    "no allowed inserter of reach {} has {} filter slots ({} has {}): the game drops it",
                    spec.reach, filters, name, spec.filter_slots
                ));
                name.to_string()
            }
        }
    }

    /// An inserter taking from a machine with several item products is filtered to the one it carries.
    fn filter_for(&self, machine: Option<i32>, item: &str) -> Option<String> {
        let m = machine?;
        (self.plan.machines[m as usize].item_products().len() > 1).then(|| item.to_string())
    }

    fn entities(&mut self) -> Vec<PlacedEntity> {
        let g = self.g.clone();
        let plan = self.plan;
        let mut out: Vec<PlacedEntity> = Vec::new();
        for m in &self.p.placement.machines {
            let inst = &plan.machines[m.id as usize];
            let oriented = orientable(&g, inst);
            out.push(PlacedEntity {
                recipe: Some(inst.recipe.clone()),
                mirror: oriented && m.mirror,
                w: inst.w,
                h: inst.h,
                ..PlacedEntity::new(
                    inst.machine.clone(),
                    Kind::Machine,
                    m.x,
                    m.y,
                    if oriented { m.rot } else { Dir::N },
                )
            });
            if self.config.fluids.mode == "infinity-pipe" {
                // Test shortcut: every used connection gets its own infinity pipe (a drain on outputs).
                for c in self.p.placement.connections(&g, plan, m) {
                    if c.fluid.is_some() {
                        out.push(PlacedEntity {
                            fluid: c.fluid.clone(),
                            drain: c.flow == Flow::Output,
                            ..PlacedEntity::new(INFINITY_PIPE, Kind::InfinityPipe, c.tile.x, c.tile.y, Dir::N)
                        });
                    }
                }
            }
        }
        for link in self.di.clone() {
            let share = link.flow / link.tiles.len() as f64;
            let name = self.choose_inserter(share, false, link.long, false);
            let filter = self.filter_for(Some(link.producer), &link.item);
            let named = self.with_filter_slots(&name, if filter.is_some() { 1 } else { 0 });
            // (With its item's net, so that a catalyst's other supply is known by it too: see add_loop_gates.)
            let net = plan.nets.iter().find(|n| n.item == link.item && !n.fluid).map(|n| n.id);
            for t in &link.tiles {
                out.push(PlacedEntity {
                    item: filter.clone(),
                    net,
                    ..PlacedEntity::new(named.clone(), Kind::Inserter, t.x, t.y, link.ins_dir)
                });
            }
        }
        let nets = self.nets.clone();
        for n in &nets {
            let Some(r) = self.routed[n.idx].clone() else { continue };
            let net = Some(n.plan_id);
            let add = |out: &mut Vec<PlacedEntity>, e: i32, kind: Kind, name: &str| {
                let t = self.dims.tile(e >> 2);
                out.push(PlacedEntity {
                    net,
                    ..PlacedEntity::new(name, kind, t.x, t.y, Dir::from_ordinal((e & 3) as usize))
                });
            };
            let under_splitter: HashSet<i32> = r.splitters.iter().map(|s| s[0]).collect();
            for &b in &r.belts {
                if !under_splitter.contains(&(b >> 2)) {
                    add(&mut out, b, Kind::Belt, &self.tier.belt);
                }
            }
            for sp in &r.splitters {
                let (a, b) = (self.dims.tile(sp[0]), self.dims.tile(sp[1]));
                out.push(PlacedEntity {
                    net,
                    ..PlacedEntity::new(
                        self.tier.splitter.clone(),
                        Kind::Splitter,
                        a.x.min(b.x),
                        a.y.min(b.y),
                        Dir::from_ordinal(sp[2] as usize),
                    )
                });
            }
            let ug_name = |k: usize| -> String {
                if r.ug_tier[k] == 1 {
                    self.weave.as_ref().unwrap().underground.clone()
                } else {
                    self.tier.underground.clone()
                }
            };
            for (k, &e) in r.ug_in.iter().enumerate() {
                add(&mut out, e, Kind::UgIn, &ug_name(k));
            }
            for (k, &e) in r.ug_out.iter().enumerate() {
                add(&mut out, e, Kind::UgOut, &ug_name(k));
            }
            for &o in &r.claims {
                let opt = self.options[o as usize].clone();
                let v = self.opt_term[o as usize];
                let role = self.role(v);
                let machine = self.machine_of(v);
                let vitem = self.item_of(v).to_string();
                // Off a sushi loop an inserter waits for its own items to come by among the others: one fit for three
                // times its rate (flow model, a loop of 0.5/s items: a plain inserter got 0.37/s of circuits).
                let share = self.vts[v].rate / self.vts[v].k as f64;
                let share =
                    if role == Role::Consumer && self.sushi_names.contains(&vitem) { 3.0 * share } else { share };
                let name = self.choose_inserter(share, role == Role::Consumer, opt.long, role == Role::Producer);
                // A recycler takes whatever it is given: its inserters are filtered to what it should recycle.
                let mixed_out =
                    role == Role::Producer && (self.mixed_names.contains(&vitem) || self.sushi_names.contains(&vitem));
                let belt_of = |p: &String| plan.mixed.get(p).or_else(|| plan.sushi.get(p));
                // Onto a mixed belt: one inserter takes every product that goes there, the machine's others left out: a
                // filter of the one product when only one goes there (fewest filters), else a blacklist of the others.
                let products: Vec<String> = if mixed_out {
                    plan.machines[machine.unwrap() as usize].item_products().keys().cloned().collect()
                } else {
                    vec![]
                };
                let mut to_mixed: Vec<String> =
                    products.iter().filter(|p| belt_of(p).is_some_and(|m| *m == vitem)).cloned().collect();
                to_mixed.sort();
                let item: Option<String> = if role == Role::Consumer {
                    machine.filter(|&m| plan.machines[m as usize].machine == "recycler").map(|_| vitem.clone())
                } else if mixed_out {
                    // (By the game's name: a raw by-product is "stone#byproduct" here, "stone" to the machine and the game.)
                    if to_mixed.len() == 1 && products.len() > 1 {
                        Some(game_name(&to_mixed[0]).to_string())
                    } else {
                        None
                    }
                } else {
                    self.filter_for(machine, &vitem)
                };
                let blacklist0: Option<Vec<String>> = if !mixed_out || to_mixed.len() == 1 {
                    None
                } else {
                    let mut bl: Vec<String> = Vec::new();
                    for p in products.iter().filter(|p| belt_of(p).is_none_or(|m| *m != vitem)) {
                        let gn = game_name(p).to_string();
                        if !bl.contains(&gn) {
                            bl.push(gn);
                        }
                    }
                    bl.sort();
                    (!bl.is_empty()).then_some(bl)
                };
                // A blacklist longer than any allowed inserter of this reach has slots: the products that do go onto
                // the mixed belt as a whitelist, when that is shorter (the game drops an inserter given too many).
                let whitelist: Option<Vec<String>> = match &blacklist0 {
                    Some(bl) => {
                        let wf = self.with_filter_slots(&name, bl.len() as i32);
                        if g.inserter(&wf).filter_slots < bl.len() as i32 {
                            let mut wl: Vec<String> = Vec::new();
                            for p in &to_mixed {
                                let gn = game_name(p).to_string();
                                if !wl.contains(&gn) {
                                    wl.push(gn);
                                }
                            }
                            wl.sort();
                            (wl.len() < bl.len()).then_some(wl)
                        } else {
                            None
                        }
                    }
                    None => None,
                };
                let blacklist = if whitelist.is_none() { blacklist0 } else { None };
                // Off a sushi belt: a whitelist of the machine's own items there (an assembler takes only what its
                // recipe needs anyway; a burner would take any fuel aboard), when an allowed inserter has the slots.
                let whitelist = if role == Role::Consumer && self.sushi_names.contains(&vitem) {
                    let mut wl: Vec<String> = Vec::new();
                    for k in plan.machines[machine.unwrap() as usize].demand.keys() {
                        let gn = game_name(k).to_string();
                        if plan.sushi.get(k) == Some(&vitem) && !wl.contains(&gn) {
                            wl.push(gn);
                        }
                    }
                    wl.sort();
                    let wf = self.with_filter_slots(&name, wl.len() as i32);
                    (g.inserter(&wf).filter_slots >= wl.len() as i32).then_some(wl)
                } else {
                    whitelist
                };
                // Spoilage: out of a machine of several products that holds something spoiling, an inserter leaves the
                // other products in (a blacklist) and so takes its own and the spoilage.
                let spoil_out = blacklist.is_none()
                    && item.is_some()
                    && role == Role::Producer
                    && self.config.spoilage.mode == "drain"
                    && machine.is_some_and(|m| spoil_prone(&plan.machines[m as usize]));
                if spoil_out {
                    let it = item.as_ref().unwrap();
                    let mut others: Vec<String> = plan.machines[machine.unwrap() as usize]
                        .item_products()
                        .keys()
                        .filter(|k| *k != it)
                        .cloned()
                        .collect();
                    others.sort();
                    let named = self.with_filter_slots(&name, others.len() as i32);
                    out.push(PlacedEntity {
                        net,
                        blacklist: Some(others),
                        ..PlacedEntity::new(named, Kind::Inserter, opt.ins_tile.x, opt.ins_tile.y, opt.ins_dir)
                    });
                    continue;
                }
                let filters = if item.is_some() {
                    1
                } else {
                    blacklist.as_ref().map(|b| b.len()).or(whitelist.as_ref().map(|w| w.len())).unwrap_or(0) as i32
                };
                let named = self.with_filter_slots(&name, filters);
                out.push(PlacedEntity {
                    item,
                    net,
                    blacklist,
                    whitelist,
                    ..PlacedEntity::new(named, Kind::Inserter, opt.ins_tile.x, opt.ins_tile.y, opt.ins_dir)
                });
            }
        }
        if let Some(pr) = &self.pipes {
            out.extend(pr.entities(self));
        }
        for (o, chest) in self.sink_claims.clone() {
            let e = self.eff[&o.terminal];
            let term = &plan.terminals[e.base];
            out.push(PlacedEntity {
                item: self.filter_for(term.machine, &term.item),
                ..PlacedEntity::new(
                    self.choose_inserter(e.rate / e.k as f64, false, false, false),
                    Kind::Inserter,
                    o.ins_tile.x,
                    o.ins_tile.y,
                    o.ins_dir,
                )
            });
            out.push(PlacedEntity::new(self.config.sinks.chest.clone(), Kind::Chest, chest.x, chest.y, Dir::N));
        }
        out
    }
}

/// Routes [problem]: see [PathFinder].
pub fn route(problem: &RouteProblem) -> RouteResult {
    PathFinder::new(problem).run()
}
