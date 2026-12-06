//! Port of src/main/kotlin/search/Trial.kt: one trial at a box size. Place (stage 2), route with up to N feedback
//! rounds (stage 3), port ends, controls, harness, beacons, drains, heat and power (stage 4), validate.
//!
//! Every stage reports what it made to an observer ([TrialEvent]): the golden tests compare those with the recorded
//! traces (tests/golden/trials), and a run's live view shows them.

use crate::config::{RunConfiguration, Tuning};
use crate::data::{game, game_name, RootData};
use crate::geom::{border_tiles, GroundTile, Kind, Layout, PlacedEntity, Rect, Tile};
use crate::place::{
    di_clusters, static_obstacles, AnnealOpts, AnnealStats, Annealer, Cluster, PlaceModel, PlacedMachine, Placement,
};
use crate::plan::modules::{beacon_need, machine_modules, needs_modules};
use crate::plan::{beacon_spec, inserter_rate, BeaconSpec, ProductionPlan, Role};
use crate::power::{
    beacon_lattice, beacon_needs, build_harness, heat_lattice_tiles, pick_beacon_spots, place_beacons, place_heat_pipes,
    place_poles, pole_candidates, pole_lattice, BeaconResult, Harness, HeatResult,
};
use crate::route::loop_gates::add_loop_gates;
use crate::route::port_ends::{with_port_ends, PortEnds};
use crate::route::ring_ports::{ring_ports, RingedPorts};
use crate::route::spoilage::{place_drains, DrainResult};
use crate::route::surplus_control::{add_surplus_control, SurplusControl};
use crate::route::sushi_gates::add_sushi_gates;
use crate::route::{route, RouteProblem, RouteResult};
use crate::util::random::SplittableRandom;
use crate::util::{jmax, kotlin_list, ksum};
use crate::validate::{
    recipe_info_from, validate, ErrorType, HeatSpec, MachineSpec, OutputSpec, SourceSpec, ValidationError, ValidationSpec,
};
use indexmap::{IndexMap, IndexSet};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

/// What the validator should expect of this plan on this placement.
#[allow(clippy::too_many_arguments)]
pub fn validation_spec<'a>(
    data: &'a RootData,
    plan: &ProductionPlan,
    config: &'a RunConfiguration,
    placement: &Placement,
    sources: &[SourceSpec],
    require_power: bool,
    outside_allowed: &HashSet<Tile>,
    outputs: &[OutputSpec],
) -> ValidationSpec<'a> {
    let recipe_info = recipe_info_from(data);
    let targets: HashSet<&str> = config.targets.iter().map(|t| t.name.as_str()).collect();
    let mut machines: HashMap<Tile, MachineSpec> = HashMap::new();
    for pm in &placement.machines {
        let inst = &plan.machines[pm.id as usize];
        let info = recipe_info(&inst.recipe, Some(&inst.machine)).expect("recipe facts");
        let item_products = inst.item_products();
        let belt_of = |k: &String| plan.mixed.get(k).or_else(|| plan.sushi.get(k));
        // Inserters move only item products; fluids leave through pipes. Products that leave on a mixed belt count as
        // one product, the belt's name: one inserter takes them all.
        let mut grouped: IndexMap<String, Vec<f64>> = IndexMap::new();
        for (k, v) in &item_products {
            grouped.entry(belt_of(k).cloned().unwrap_or_else(|| k.clone())).or_default().push(*v);
        }
        let items: IndexMap<String, f64> = grouped.into_iter().map(|(k, vs)| (k, ksum(vs.iter().copied()))).collect();
        let mut product = inst.product.clone();
        let mut best: Option<f64> = None;
        for (k, v) in &items {
            if best.is_none_or(|b| *v > b) {
                best = Some(*v);
                product = k.clone();
            }
        }
        // Fuel counts as an ingredient (coal for stone furnaces, nutrients for biochambers). What comes by sushi belt
        // counts as one ingredient, the belt's name, as it does in [demand].
        let ingredients: IndexSet<String> =
            info.ingredients.iter().chain(inst.demand.keys()).map(|i| plan.sushi.get(i).unwrap_or(i).clone()).collect();
        let mut demand: IndexMap<String, f64> = IndexMap::new();
        for (k, v) in &inst.demand {
            *demand.entry(plan.sushi.get(k).cloned().unwrap_or_else(|| k.clone())).or_insert(0.0) += v;
        }
        let sink_ts: Vec<_> =
            plan.terminals.iter().filter(|t| t.machine == Some(pm.id) && t.role == Role::Sink).collect();
        let mut sinks: IndexMap<String, Vec<f64>> = IndexMap::new();
        for t in &sink_ts {
            sinks.entry(t.item.clone()).or_default().push(t.rate);
        }
        let mut filter_aliases: IndexMap<String, String> = IndexMap::new();
        for p in item_products.keys().chain(inst.demand.keys()) {
            if let Some(m) = belt_of(p) {
                filter_aliases.insert(p.clone(), m.clone());
                filter_aliases.insert(game_name(p).to_string(), m.clone());
            }
        }
        // Intermediates up to [ProductionPlan::headroom] of full speed, targets flat out (outputs to the edge are
        // interchangeable: a port fed by one machine fewer is made up by the other port).
        let u = if item_products.keys().any(|k| targets.contains(k.as_str())) { 1.0 } else { plan.headroom };
        let top = jmax(inst.crafts, u * inst.max_crafts);
        let full_rates: IndexMap<String, f64> = if inst.crafts > 1e-12 && top > inst.crafts + 1e-12 {
            items.iter().map(|(k, v)| (k.clone(), v * top / inst.crafts)).collect()
        } else {
            IndexMap::new()
        };
        let spec = MachineSpec {
            product,
            ingredients,
            output_rate: ksum(items.values().copied()),
            sink_rate: ksum(sink_ts.iter().map(|t| t.rate)),
            demand,
            needs_fluid: inst.needs_fluid.clone(),
            fluid_in: inst.fluid_in.clone(),
            fluid_out: inst.fluid_out.clone(),
            fluid_demand: Some(inst.fluid_demand.clone()),
            products: if items.len() > 1 { items.clone() } else { IndexMap::new() },
            filter_aliases,
            sushi_makes: item_products.keys().filter(|k| plan.sushi.contains_key(*k)).cloned().collect(),
            sushi_takes: inst.demand.keys().filter(|k| plan.sushi.contains_key(*k)).cloned().collect(),
            sinks: sinks.into_iter().map(|(k, vs)| (k, ksum(vs.iter().copied()))).collect(),
            beacon_need: beacon_need(inst.crafts, &inst.beacon_crafts),
            full_rates,
        };
        machines.insert(Tile::new(pm.x, pm.y), spec);
    }
    let in_box = |t: &Tile| (0..placement.w).contains(&t.x) && (0..placement.h).contains(&t.y);
    let mut outside: HashSet<Tile> = outside_allowed.clone();
    outside.extend(sources.iter().map(|s| s.tile).chain(outputs.iter().map(|o| o.tile)).filter(|t| !in_box(t)));
    ValidationSpec {
        machines,
        sources: sources.to_vec(),
        outputs: outputs.to_vec(),
        pole_ring: if config.power.allow_outside_ring { 1 } else { 0 },
        outside_allowed: outside,
        require_power,
        fluid_mode: config.fluids.mode.clone(),
        check_rates: true,
        split_tolerance: config.split_output_tolerance,
        inserter_rate: Box::new(move |name, from_belt, to_belt| inserter_rate(&game(), name, config, from_belt, to_belt)),
        recipe_info: Box::new(recipe_info),
        beacon: beacon_spec(data, config).expect("beacon"),
        heat: None,
        belt_stack: config.belt_stack_size,
        spoilage: config.spoilage.mode == "drain",
    }
}

fn verr(type_: ErrorType, tile: Tile, message: String) -> ValidationError {
    ValidationError { type_, tile, message }
}

/// One-belt ports of [plan] (links between blocks of a factory) that [sources] and [outputs] leave out: a block
/// layout without one cannot be stitched.
pub fn missing_link_ports<'p>(
    plan: &'p ProductionPlan,
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
) -> Vec<&'p crate::plan::Port> {
    let have: HashSet<i32> = sources.iter().map(|s| s.port).chain(outputs.iter().map(|o| o.port)).collect();
    plan.ports.iter().filter(|p| p.single && !have.contains(&p.id)).collect()
}

/// A lane pair's port (two items on one belt) with another port right beside it, or none: the stitch joins the pair's
/// two belts next to the supplier or, failing that, right in front of the port, which needs the tiles beside it.
pub fn crowded_lane_pair<'s>(sources: &'s [SourceSpec], outputs: &[OutputSpec]) -> Option<&'s SourceSpec> {
    let tiles: Vec<Tile> = sources.iter().map(|s| s.tile).chain(outputs.iter().map(|o| o.tile)).collect();
    sources.iter().find(|s| s.lane >= 0 && tiles.iter().any(|t| *t != s.tile && t.manhattan(s.tile) == 1))
}

/// score = W * H + lambda * belts + mu * undergrounds + nu * inserters (lower is better).
pub fn score(layout: &Layout, config: &RunConfiguration) -> f64 {
    layout.w as f64 * layout.h as f64
        + config.score.belt * layout.count(Kind::Belt) as f64
        + config.score.underground * (layout.count(Kind::UgIn) + layout.count(Kind::UgOut)) as f64
        + config.score.inserter * layout.count(Kind::Inserter) as f64
}

/// A trial's routing at a glance: how many rounds it routed and what its closest round still had wrong.
#[derive(Clone, Debug, PartialEq)]
pub struct AttemptSummary {
    /// Routing runs: placement feedback rounds plus spread and near-miss retries.
    pub rounds: i32,
    /// Tile conflicts left in the closest run (0 when it routed).
    pub overuse: i32,
    /// Plan nets the closest run left unrouted.
    pub failed_nets: Vec<i32>,
    /// The closest run's conflict tiles and the plan nets that meet on each.
    pub hotspots: IndexMap<Tile, Vec<i32>>,
}

#[derive(Clone, Debug)]
pub struct TrialResult {
    pub success: bool,
    pub w: i32,
    pub h: i32,
    pub seed: i64,
    pub layout: Option<Layout>,
    pub placement: Option<Placement>,
    pub errors: Vec<ValidationError>,
    pub route: Option<RouteResult>,
    pub score: f64,
    /// Where it stopped: "placement", "route", "beacons", "power", "validate" or "ok".
    pub stage: String,
    pub anneal_t0: f64,
    pub millis: i64,
    pub notes: Vec<String>,
    /// Where inputs enter and outputs leave the finished layout (on the ring when ports_on_ring is set).
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
    /// How routing went, for progress output.
    pub summary: Option<AttemptSummary>,
    /// Aquilo: the heat pipe tiles (on the ring) where heat must be brought in.
    pub heat_ports: Vec<Tile>,
}

impl TrialResult {
    pub fn area(&self) -> i32 {
        self.w * self.h
    }
}

/// What a trial's stages made, in order.
#[derive(Debug)]
pub enum TrialEvent<'e> {
    /// The box, seed, static obstacles, beacon spots, and whether the pole and beacon lattices are on.
    Model { w: i32, h: i32, seed: i64, statics: &'e [Tile], spots: &'e [Tile], lattice: bool, beacon_lattice: bool },
    Clusters(&'e [Cluster]),
    /// How placement started ("columns", "warm", "random or rows", "none") and where.
    Start { kind: &'static str, placement: Option<Placement> },
    Anneal { stats: &'e AnnealStats, placement: Placement },
    /// A routing run: "round N", "spread N", "near miss N" or "reroute N".
    Route { label: String, result: &'e RouteResult },
    Spread { moved: usize, placement: Placement },
    Nudge { moved: Option<usize>, placement: Placement },
    Ringed { attempt: i32, ringed: &'e RingedPorts },
    Ends(&'e PortEnds),
    /// Surplus control, then modules, then loop gates.
    Control { ctl0: &'e SurplusControl, ctl1: &'e SurplusControl, ctl: &'e SurplusControl },
    Harness(Option<&'e Harness>),
    Beacons(Option<&'e BeaconResult>),
    Drains(Option<&'e DrainResult>),
    Heat0(Option<&'e HeatResult>),
    Poles { poles: &'e [PlacedEntity], wires: &'e [(usize, usize)], ok: bool, uncovered: &'e [Tile] },
    Heat1(Option<&'e HeatResult>),
    Layout { layout: &'e Layout, errors: &'e [ValidationError] },
}

/// Where a trial runs: the job and the box.
pub struct TrialSetup<'a> {
    pub data: &'a RootData,
    pub plan: &'a ProductionPlan,
    pub config: &'a RunConfiguration,
    pub tuning: &'a Tuning,
    pub w: i32,
    pub h: i32,
    pub seed: i64,
    /// Seeds the placement (scaled from a larger box); [TrialSetup::warm_t0] then replaces the sampled starting
    /// temperature.
    pub warm: Option<&'a Placement>,
    pub warm_t0: Option<f64>,
    pub deadline: Option<Instant>,
    /// The pole lattice (power.mode "lattice", or set cover falling back).
    pub lattice: bool,
    /// Keep beacon spots free before placement (beacons.mode lattice, or set cover falling back).
    pub beacon_lattice: bool,
    /// The router's endgame without a work budget (its rounds alone bound it); the golden tests run trials so.
    pub untimed_endgame: bool,
}

impl<'a> TrialSetup<'a> {
    pub fn new(
        data: &'a RootData,
        plan: &'a ProductionPlan,
        config: &'a RunConfiguration,
        tuning: &'a Tuning,
        w: i32,
        h: i32,
        seed: i64,
    ) -> Self {
        TrialSetup {
            data,
            plan,
            config,
            tuning,
            w,
            h,
            seed,
            warm: None,
            warm_t0: None,
            deadline: None,
            lattice: config.power.mode == "lattice",
            beacon_lattice: config.beacons.as_ref().is_some_and(|b| b.mode == "lattice"),
            untimed_endgame: false,
        }
    }
}

fn past(t: Option<Instant>) -> bool {
    t.is_some_and(|t| Instant::now() >= t)
}

fn max_moves(plan: &ProductionPlan, tuning: &Tuning) -> i64 {
    tuning.place.max_moves.min(tuning.place.moves_per_machine * plan.machines.len().max(5) as i64)
}

/// The machine footprints of [p] as placed (turned machines swap width and height).
fn machine_rects(plan: &ProductionPlan, p: &Placement) -> Vec<Rect> {
    p.machines
        .iter()
        .map(|pm| {
            let m = &plan.machines[pm.id as usize];
            let r = pm.rot.ordinal() % 2 == 1;
            Rect::new(pm.x, pm.y, if r { m.h } else { m.w }, if r { m.w } else { m.h })
        })
        .collect()
}

fn placed_tiles(p: &Placement) -> IndexMap<usize, Tile> {
    p.machines.iter().map(|m| (m.id as usize, Tile::new(m.x, m.y))).collect()
}

/// Adds [v] to the bias of every tile of the square [u] + ([lo]..=[hi]) in both axes.
fn bias_around(bias: &mut HashMap<Tile, f64>, u: Tile, lo: i32, hi: i32, v: f64) {
    for dy in lo..=hi {
        for dx in lo..=hi {
            *bias.entry(Tile::new(u.x + dx, u.y + dy)).or_insert(0.0) += v;
        }
    }
}

/// One trial at a box size: place (stage 2), route with up to N feedback rounds (stage 3), harness and power
/// (stage 4), validate. See [TrialSetup] for a warm start.
pub fn run_trial(s: &TrialSetup, observe: &mut dyn FnMut(TrialEvent<'_>)) -> TrialResult {
    let (data, plan, config, given) = (s.data, s.plan, s.config, s.tuning);
    let (w, h, seed) = (s.w, s.h, s.seed);
    // Aquilo: everything needs a heat pipe beside it, so machines keep more room around them and belts keep off the
    // tiles around machines (where inserters stand and heat pipes go between them).
    let mut tuning = given.clone();
    if config.heat.mode != "off" {
        tuning.place.access_demand = given.place.access_demand * 2.0;
        tuning.route.pin_reservation = given.route.pin_reservation * 4.0;
    }
    let tuning = &tuning;
    let t0 = Instant::now();
    let mut notes: Vec<String> = Vec::new();
    let g = game();
    let lattice_tiles = if s.lattice { pole_lattice(w, h, &config.power.pole) } else { vec![] };
    let pole_size = g.pole(&config.power.pole).size;
    // Aquilo heat lattice: rows of heat pipe laid first; machines and belts keep off them (belts pass under).
    let heat_rows = heat_lattice_tiles(config, w, h);
    let mut statics: IndexSet<Tile> = static_obstacles(config, plan, w, h);
    for t in &lattice_tiles {
        for dy in 0..pole_size {
            for dx in 0..pole_size {
                statics.insert(Tile::new(t.x + dx, t.y + dy));
            }
        }
    }
    statics.extend(heat_rows.iter().copied());
    let static_list: Vec<Tile> = statics.iter().copied().collect();
    // Beacons: spots kept free like the pole lattice, machines pulled next to them (see power/beacons.rs).
    let bspec: Option<BeaconSpec> =
        beacon_spec(data, config).expect("beacon").filter(|_| plan.machines.iter().any(|m| m.beacons > 0));
    let beacon_spots: Vec<Tile> = match (&bspec, s.beacon_lattice) {
        (Some(b), true) => {
            let bc = config.beacons.as_ref().unwrap();
            beacon_lattice(w, h, b, plan, bc.per_machine, bc.pitch, &statics)
        }
        _ => vec![],
    };
    let spot_tiles = |spots: &[Tile]| -> Vec<Tile> {
        let b = bspec.as_ref().unwrap();
        spots.iter().flat_map(|t| Rect::new(t.x, t.y, b.size, b.size).tiles()).collect()
    };
    let mut model_obstacles = static_list.clone();
    if !beacon_spots.is_empty() {
        model_obstacles.extend(spot_tiles(&beacon_spots));
    }
    let model = PlaceModel::new(&g, plan, config, &tuning.place, w, h, model_obstacles, &beacon_spots, bspec.as_ref());
    observe(TrialEvent::Model {
        w,
        h,
        seed,
        statics: &static_list,
        spots: &beacon_spots,
        lattice: s.lattice,
        beacon_lattice: s.beacon_lattice,
    });
    // The router keeps only the spots that serve the placed machines; the others are free for belts and pipes.
    let used_spots = |p: &Placement| -> Vec<Tile> {
        if beacon_spots.is_empty() {
            return vec![];
        }
        pick_beacon_spots(bspec.as_ref().unwrap(), &beacon_needs(plan, &placed_tiles(p)), &machine_rects(plan, p), &beacon_spots)
    };
    let obstacles_for = |p: &Placement| -> Vec<Tile> {
        let mut o = static_list.clone();
        let used = used_spots(p);
        if !used.is_empty() {
            o.extend(spot_tiles(&used));
        }
        o
    };
    let mut an = Annealer::new(model, SplittableRandom::new(seed), &tuning.place);

    // Every routing run counts towards the summary; the closest one (fewest conflicts, unrouted chains weighted) is
    // what the progress output shows.
    let mut runs = 0;
    let mut closest: Option<(i32, i32, Vec<i32>, IndexMap<Tile, Vec<i32>>)> = None;
    let penalty = tuning.route.unrouted_penalty;
    let weight = |r: &RouteResult| r.overuse + penalty * r.failed_nets.len() as i32;
    let mut consider = |r: &RouteResult, runs: &mut i32| {
        *runs += 1;
        let wr = weight(r);
        if closest.as_ref().is_none_or(|c| wr < c.0) {
            closest = Some((wr, r.overuse, r.failed_nets.clone(), r.conflict_nets.clone()));
        }
    };
    macro_rules! summary {
        () => {
            closest.as_ref().map(|c| AttemptSummary {
                rounds: runs,
                overuse: c.1.max(0),
                failed_nets: c.2.clone(),
                hotspots: c.3.clone(),
            })
        };
    }
    macro_rules! fail {
        ($stage:expr, $route:expr, $errors:expr, $layout:expr) => {
            TrialResult {
                success: false,
                w,
                h,
                seed,
                layout: $layout,
                placement: if an.model.placed() { Some(an.model.placement()) } else { None },
                errors: $errors,
                route: $route,
                score: f64::MAX,
                stage: $stage.to_string(),
                anneal_t0: an.last_t0(),
                millis: t0.elapsed().as_millis() as i64,
                notes: notes.clone(),
                sources: vec![],
                outputs: vec![],
                summary: summary!(),
                heat_ports: vec![],
            }
        };
    }

    // Column starts (all seeds, or even ones with "mixed") are refined cool so their structure survives; the others
    // start warm from a larger box's best placement when there is one, else at random.
    let pt = &tuning.place;
    assert!(["random", "columns", "mixed"].contains(&pt.initial.as_str()), "place.initial must be random, columns or mixed");
    let clusters: Vec<Cluster> = if pt.clusters {
        di_clusters(plan, config.trick("I6") && config.inserters.allowed.iter().any(|i| i == "long-handed-inserter"), pt.cells, false)
    } else if pt.duos && config.beacons.is_none() && config.heat.mode == "off" {
        di_clusters(plan, false, true, true)
    } else {
        vec![]
    };
    observe(TrialEvent::Clusters(&clusters));
    if !clusters.is_empty() {
        let mut kinds: IndexMap<String, i32> = IndexMap::new();
        for c in &clusters {
            *kinds.entry(c.kind.clone()).or_insert(0) += 1;
        }
        let counts: Vec<String> = kinds.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
        notes.push(format!("{} direct-insertion clusters ({{{}}})", clusters.len(), counts.join(", ")));
        an.set_clusters(clusters.clone());
    }
    let columns = clusters.is_empty()
        && (pt.initial == "columns" || (pt.initial == "mixed" && seed % 2 == 0))
        && an.initial_columns(plan);
    let warmed = clusters.is_empty() && !columns && s.warm.is_some() && {
        let p = legalize(s.warm.unwrap(), &mut an.model);
        an.initial_from(&p)
    };
    let started = columns || warmed || an.initial_random(500) || an.initial_rows(plan);
    let kind = if columns {
        "columns"
    } else if warmed {
        "warm"
    } else if started {
        "random or rows"
    } else {
        "none"
    };
    observe(TrialEvent::Start { kind, placement: if an.model.placed() { Some(an.model.placement()) } else { None } });
    if !started {
        return fail!("placement", None, vec![], None);
    }
    if columns {
        notes.push("column start".to_string());
    }
    let budget = max_moves(plan, tuning);
    let stats0 = if columns {
        an.anneal(&AnnealOpts {
            start_range: Some(pt.column_start_range),
            refine: true,
            t0_scale: pt.column_t0_scale,
            ..AnnealOpts::new(budget)
        })
    } else if warmed && s.warm_t0.is_none() {
        // A given placement without a temperature of its own (merged factory blocks): refine it, keep its shape.
        an.anneal(&AnnealOpts { start_range: Some(3), refine: true, t0_scale: pt.column_t0_scale, ..AnnealOpts::new(budget) })
    } else {
        an.anneal(&AnnealOpts {
            t0: if warmed { s.warm_t0.map(|t| t / tuning.search.warm_t0_divisor) } else { None },
            start_range: if warmed { Some(4) } else { None },
            ..AnnealOpts::new(budget)
        })
    };
    observe(TrialEvent::Anneal { stats: &stats0, placement: an.model.placement() });

    fn new_problem<'b>(
        plan: &'b ProductionPlan,
        config: &'b RunConfiguration,
        rt: &'b crate::config::RouteTuning,
        p: &'b Placement,
        obstacles: Vec<Tile>,
        untimed_endgame: bool,
    ) -> RouteProblem<'b> {
        let mut pr = RouteProblem::new(plan, config, rt, p);
        pr.obstacles = obstacles;
        pr.untimed_endgame = untimed_endgame;
        pr
    }
    let untimed = s.untimed_endgame;

    // Routing with feedback to the placer.
    let mut routed: Option<RouteResult> = None;
    let mut history: IndexMap<Tile, f64> = IndexMap::new();
    // The round that came closest, kept so a near miss is not lost to the next re-anneal.
    let mut best_placement: Option<Placement> = None;
    let mut best_score = i32::MAX;
    let mut best_conflicts: Vec<Tile> = vec![];
    for round in 0..=pt.feedback_rounds {
        if past(s.deadline) {
            return fail!("route", routed, vec![], None);
        }
        let placement = an.model.placement();
        let r = route(&new_problem(plan, config, &tuning.route, &placement, obstacles_for(&placement), untimed));
        observe(TrialEvent::Route { label: format!("round {}", round), result: &r });
        consider(&r, &mut runs);
        if r.success {
            routed = Some(r);
            break;
        }
        let sc = r.overuse + penalty * r.failed_nets.len() as i32;
        if sc < best_score {
            best_score = sc;
            best_placement = Some(placement.clone());
            best_conflicts = r.conflicts.clone();
        }
        let why: Vec<String> = r
            .failed_nets
            .iter()
            .filter_map(|f| {
                let (a, b) = (format!("net {} ", f), format!("net {}:", f));
                r.log.iter().rev().find(|l| l.starts_with(&a) || l.starts_with(&b)).cloned()
            })
            .collect();
        let why2: Vec<String> = r
            .failed_nets
            .iter()
            .filter_map(|f| {
                let a = format!("net {} ", f);
                r.log.iter().rev().find(|l| l.starts_with(&a)).cloned()
            })
            .collect();
        let last3: Vec<&String> = r.log.iter().skip(r.log.len().saturating_sub(3)).collect();
        notes.push(format!(
            "round {}: overuse {}, failed nets {} {} why: {} {}",
            round,
            r.overuse,
            kotlin_list(r.failed_nets.iter()),
            kotlin_list(last3),
            why.join(" | "),
            why2.join(" | ")
        ));
        if round == pt.feedback_rounds {
            routed = Some(r);
            break;
        }
        for (t, v) in r.history.iter() {
            *history.entry(*t).or_insert(0.0) += *v;
        }
        an.model.set_history(&history, pt.beta2);
        let stats = an.anneal(&AnnealOpts {
            t0: Some(an.last_t0() / pt.feedback_t0_divisor),
            max_moves: budget / 2,
            start_range: Some(3),
            refine: false,
            t0_scale: 1.0,
        });
        observe(TrialEvent::Anneal { stats: &stats, placement: an.model.placement() });
        routed = Some(r);
    }
    let mut result = routed.expect("a routing round");
    // Not close yet: spread the machines around the remaining conflicts apart and route again.
    if !result.success && best_placement.is_some() && best_score > pt.near_miss_max && best_score <= pt.spread_max {
        for attempt in 1..=pt.spread_attempts {
            if past(s.deadline) || !an.initial_from(best_placement.as_ref().unwrap()) {
                break;
            }
            let moved = spread_around(&mut an.model, &best_conflicts, pt.spread_radius);
            let placement = an.model.placement();
            observe(TrialEvent::Spread { moved, placement: placement.clone() });
            if moved == 0 {
                break;
            }
            let mut pr = new_problem(plan, config, &tuning.route, &placement, obstacles_for(&placement), untimed);
            pr.endgame_seed = 100 + attempt as i64;
            let again = route(&pr);
            observe(TrialEvent::Route { label: format!("spread {}", attempt), result: &again });
            consider(&again, &mut runs);
            notes.push(format!(
                "spread retry {} ({}): moved {} machines, overuse {}, failed nets {}",
                attempt,
                best_score,
                moved,
                again.overuse,
                kotlin_list(again.failed_nets.iter())
            ));
            let ok = again.success;
            let sc = again.overuse + penalty * again.failed_nets.len() as i32;
            let conflicts = again.conflicts.clone();
            result = again;
            if ok {
                break;
            }
            if sc < best_score {
                best_score = sc;
                best_placement = Some(placement);
                best_conflicts = conflicts;
            }
        }
    }
    if !result.success && best_score <= pt.near_miss_max && best_placement.is_some() {
        let f = pt.near_miss_endgame_factor;
        let mut rt = tuning.route.clone();
        rt.endgame_rounds = (tuning.route.endgame_rounds as f64 * f) as i32;
        rt.endgame_time_factor = tuning.route.endgame_time_factor * f;
        for attempt in 1..=pt.near_miss_attempts {
            if past(s.deadline) || !an.initial_from(best_placement.as_ref().unwrap()) {
                break;
            }
            let moved = nudge_near(&mut an, &best_conflicts);
            let placement = an.model.placement();
            observe(TrialEvent::Nudge { moved, placement: placement.clone() });
            let mut pr = new_problem(plan, config, &rt, &placement, obstacles_for(&placement), untimed);
            pr.endgame_seed = attempt as i64;
            let again = route(&pr);
            observe(TrialEvent::Route { label: format!("near miss {}", attempt), result: &again });
            consider(&again, &mut runs);
            notes.push(format!(
                "near miss ({}) retry {}{}: overuse {}, failed nets {}",
                best_score,
                attempt,
                moved.map(|m| format!(" moving machine {}", m)).unwrap_or_default(),
                again.overuse,
                kotlin_list(again.failed_nets.iter())
            ));
            let ok = again.success;
            result = again;
            if ok {
                break;
            }
        }
    }
    if !result.success {
        return fail!("route", Some(result), vec![], None);
    }
    let placement = an.model.placement();
    let spots = used_spots(&placement);
    let obstacles = obstacles_for(&placement);

    // Harness (test mode) and power, with up to two warm reroutes that keep tiles free near unpowered entities.
    let mut bias: HashMap<Tile, f64> = HashMap::new();
    let reroute = |bias: &HashMap<Tile, f64>, result: &RouteResult| -> RouteResult {
        let mut pr = new_problem(plan, config, &tuning.route, &placement, obstacles.clone(), untimed);
        pr.tile_bias = bias.clone();
        pr.warm_history = Some(result.raw_history.clone());
        route(&pr)
    };
    // Power and beacons get two reroutes; heating (Aquilo) and spoilage drains (Gleba) up to four.
    let attempts = if config.heat.mode == "off" && config.spoilage.mode == "off" { 2 } else { 4 };
    let reserved_tiles: IndexSet<Tile> = config.reserved_rects(w, h).iter().flat_map(|r| r.tiles()).collect();
    for attempt in 0..=attempts {
        let ringed0 = if config.ports_on_ring {
            ring_ports(&result.entities, &result.sources, &result.outputs, w, h, &g.belt_tier(&config.belt_tier).belt)
        } else {
            RingedPorts { entities: result.entities.clone(), sources: result.sources.clone(), outputs: result.outputs.clone() }
        };
        // Port ends that belong to the block (route::port_ends): chests, requesters and voids just outside the box.
        observe(TrialEvent::Ringed { attempt, ringed: &ringed0 });
        let ends = with_port_ends(&ringed0.entities, &ringed0.sources, &ringed0.outputs, plan, config, w, h);
        observe(TrialEvent::Ends(&ends));
        let ringed = RingedPorts { entities: ends.entities.clone(), sources: ends.sources.clone(), outputs: ends.outputs.clone() };
        // Crackers work only on what other machines leave of their oil (a tank and red wires, see surplus control).
        let ctl0 = add_surplus_control(&ringed.entities, plan, config, w, h, &[Rect::new(0, 0, w, h)]);
        // Modules in the machines' own slots (same order, so circuit wire indices stay valid).
        let ctl1 = if config.beacons.is_none()
            && config.quality_production.is_none()
            && !plan.machines.iter().any(|m| needs_modules(data, &m.machine))
        {
            ctl0.clone()
        } else {
            SurplusControl {
                entities: ctl0
                    .entities
                    .iter()
                    .map(|e| {
                        let r = e.recipe.as_ref().and_then(|r| data.recipes.get(r));
                        match r {
                            Some(r) if e.kind == Kind::Machine => {
                                let ms = machine_modules(data, config, r, &e.name);
                                PlacedEntity { modules: if ms.is_empty() { None } else { Some(ms) }, ..e.clone() }
                            }
                            _ => e.clone(),
                        }
                    })
                    .collect(),
                circuit_wires: ctl0.circuit_wires.clone(),
                notes: ctl0.notes.clone(),
            }
        };
        // A catalyst's machine takes from its own return loop first (route::loop_gates).
        let mixed: HashSet<&String> = plan.mixed.values().chain(plan.sushi.values()).collect();
        let loops = add_loop_gates(&ctl1.entities, &ctl1.circuit_wires, &|n: i32| {
            plan.nets.get(n as usize).filter(|_| n >= 0).map(|x| x.item.clone()).filter(|i| !mixed.contains(i))
        });
        // Each maker onto a sushi loop puts its item on only while the loop holds few of it (route::sushi_gates).
        let gates = add_sushi_gates(&loops.entities, &loops.circuit_wires, plan);
        let mut ctl_notes = ctl1.notes.clone();
        ctl_notes.extend(loops.notes.iter().cloned());
        ctl_notes.extend(gates.notes.iter().cloned());
        let ctl = SurplusControl { entities: gates.entities, circuit_wires: gates.circuit_wires, notes: ctl_notes };
        if attempt == 0 {
            notes.extend(ctl.notes.iter().cloned());
        }
        observe(TrialEvent::Control { ctl0: &ctl0, ctl1: &ctl1, ctl: &ctl });
        let harness = if config.test_mode {
            Some(build_harness(&ringed.sources, &ctl.entities, w, h, config, &ringed.outputs))
        } else {
            None
        };
        observe(TrialEvent::Harness(harness.as_ref()));
        if let Some(hn) = &harness {
            notes.extend(hn.warnings.iter().cloned());
        }
        let mut outside: IndexSet<Tile> = IndexSet::new();
        if let Some(hn) = &harness {
            outside.extend(hn.tiles.iter().copied());
        }
        outside.extend(ends.outside.iter().copied());
        // Beacons before poles (they need power too): free lattice spots, more where machines are short, unused ones out.
        let harness_entities: &[PlacedEntity] = harness.as_ref().map(|hn| hn.entities.as_slice()).unwrap_or(&[]);
        let beacons: Option<BeaconResult> = bspec.as_ref().map(|b| {
            let es: Vec<PlacedEntity> = ctl.entities.iter().chain(harness_entities).cloned().collect();
            place_beacons(&es, b, &beacon_needs(plan, &placed_tiles(&placement)), &spots, w, h, &reserved_tiles)
        });
        observe(TrialEvent::Beacons(beacons.as_ref()));
        if let Some(b) = beacons.as_ref().filter(|b| !b.ok()) {
            notes.push(format!("beacons attempt {}: {} machine(s) short", attempt, b.short.len()));
            if attempt < 2 {
                // Keep tiles near the short machines free and reroute, as for unpowered entities.
                let bs = bspec.as_ref().unwrap();
                let r = bs.size + bs.supply;
                for u in &b.short {
                    bias_around(&mut bias, *u, -r, r + 2, 0.5);
                }
                let again = reroute(&bias, &result);
                observe(TrialEvent::Route { label: format!("reroute {}", attempt), result: &again });
                if again.success {
                    result = again;
                }
                continue;
            }
            if !s.beacon_lattice {
                notes.push("beacons by set cover failed; falling back to the beacon lattice".to_string());
                let p = placement.clone();
                let again = TrialSetup {
                    tuning: given,
                    warm: Some(&p),
                    warm_t0: Some(an.last_t0()),
                    beacon_lattice: true,
                    ..TrialSetup { ..*s }
                };
                return run_trial(&again, observe);
            }
        }
        // Gleba: a drain (filter inserter into a chest) at every belt end where spoilage could collect; where one has no
        // room, reroute keeping room there, as for unpowered entities.
        let beacon_entities: &[PlacedEntity] = beacons.as_ref().map(|b| b.beacons.as_slice()).unwrap_or(&[]);
        let drains: Option<DrainResult> = if config.spoilage.mode != "drain" {
            None
        } else {
            let es: Vec<PlacedEntity> = ctl.entities.iter().chain(harness_entities).chain(beacon_entities).cloned().collect();
            let mut blocked: IndexSet<Tile> = obstacles.iter().copied().collect();
            blocked.extend(reserved_tiles.iter().copied());
            blocked.extend(outside.iter().copied());
            let srcs: &[SourceSpec] = if config.test_mode { &[] } else { &ringed.sources };
            let spec = validation_spec(data, plan, config, &placement, srcs, false, &HashSet::new(), &ringed.outputs);
            Some(place_drains(&es, config, w, h, &blocked, &spec))
        };
        observe(TrialEvent::Drains(drains.as_ref()));
        if let Some(d) = drains.as_ref().filter(|d| !d.ok) {
            if attempt < attempts {
                notes.push(format!("spoilage attempt {}: {} belt end(s) without room for a drain", attempt, d.stuck.len()));
                for u in &d.stuck {
                    bias_around(&mut bias, *u, -2, 2, 1.0);
                }
                let again = reroute(&bias, &result);
                observe(TrialEvent::Route { label: format!("reroute {}", attempt), result: &again });
                if again.success {
                    result = again;
                }
                continue;
            }
        }
        let drain_entities: &[PlacedEntity] = drains.as_ref().map(|d| d.drains.as_slice()).unwrap_or(&[]);
        let built: Vec<PlacedEntity> =
            ctl.entities.iter().chain(harness_entities).chain(beacon_entities).chain(drain_entities).cloned().collect();
        // Aquilo: heat pipes beside everything that freezes, joined to the heat port (see power/heat.rs); where some
        // stay cold, reroute keeping room around them, as for unpowered entities. Before the poles, which do not freeze
        // (unless heat.poles: then after them, so they are heated too).
        let heat_first = config.heat.mode != "off" && !config.heat.poles;
        let heat_of = |es: &[PlacedEntity]| {
            place_heat_pipes(es, w, h, &heat_port_tiles(&config.heat.edge, w, h), config.heat.poles, true, config.heat.ports, &heat_rows)
        };
        let heat0 = if heat_first { Some(heat_of(&built)) } else { None };
        observe(TrialEvent::Heat0(heat0.as_ref()));
        if let Some(h0) = heat0.as_ref().filter(|h0| !h0.ok) {
            if attempt < attempts {
                notes.push(format!("heat attempt {}: {} entities cold", attempt, h0.cold.len()));
                for u in &h0.cold {
                    bias_around(&mut bias, u.tile(), -2, 2, 1.0);
                }
                let again = reroute(&bias, &result);
                observe(TrialEvent::Route { label: format!("reroute {}", attempt), result: &again });
                if again.success {
                    result = again;
                }
                continue;
            }
        }
        // Crossings may have turned belt runs into underground hops (same list order, so wire indices hold).
        let entities: Vec<PlacedEntity> = heat0.as_ref().map(|h0| h0.entities.clone()).unwrap_or_else(|| built.clone());
        let heat_pipes0: Vec<PlacedEntity> = heat0.as_ref().map(|h0| h0.pipes.clone()).unwrap_or_default();
        let sources: Vec<SourceSpec> = if config.test_mode { vec![] } else { ringed.sources.clone() };
        let (poles, wires, ok, uncovered): (Vec<PlacedEntity>, Vec<(usize, usize)>, bool, Vec<Tile>) =
            if config.power.mode == "none" {
                (vec![], vec![], true, vec![])
            } else {
                let es: Vec<PlacedEntity> = entities.iter().chain(&heat_pipes0).cloned().collect();
                let ps = if s.lattice {
                    place_poles(&es, &[], &config.power.pole, &lattice_tiles)
                } else {
                    let mut extra: Vec<Tile> = Vec::new();
                    for t in &outside {
                        for dy in -2..=2 {
                            for dx in -2..=2 {
                                extra.push(Tile::new(t.x + dx, t.y + dy));
                            }
                        }
                    }
                    let cands: Vec<Tile> = pole_candidates(w, h, config.power.allow_outside_ring, &extra)
                        .into_iter()
                        .filter(|t| !reserved_tiles.contains(t))
                        .collect();
                    place_poles(&es, &cands, &config.power.pole, &[])
                };
                let unc: Vec<Tile> = ps.uncovered.iter().map(|e| e.tile()).collect();
                (ps.poles, ps.wires, ps.ok, unc)
            };
        observe(TrialEvent::Poles { poles: &poles, wires: &wires, ok, uncovered: &uncovered });
        if !ok && config.power.mode == "set-cover" && !s.lattice && attempt < 2 {
            notes.push(format!("power attempt {}: {} uncovered", attempt, uncovered.len()));
            for u in &uncovered {
                bias_around(&mut bias, *u, -3, 3, 0.5);
            }
            let again = reroute(&bias, &result);
            observe(TrialEvent::Route { label: format!("reroute {}", attempt), result: &again });
            if again.success {
                result = again;
            }
            continue;
        }
        if !ok && config.power.mode == "set-cover" && !s.lattice {
            notes.push("set cover failed twice; falling back to the pole lattice".to_string());
            let p = placement.clone();
            let again = TrialSetup {
                tuning: given,
                warm: Some(&p),
                warm_t0: Some(an.last_t0()),
                lattice: true,
                ..TrialSetup { ..*s }
            };
            return run_trial(&again, observe);
        }
        let heat1 = if config.heat.mode != "off" && !heat_first {
            let es: Vec<PlacedEntity> = entities.iter().chain(&poles).cloned().collect();
            Some(heat_of(&es))
        } else {
            None
        };
        observe(TrialEvent::Heat1(heat1.as_ref()));
        if let Some(h1) = heat1.as_ref().filter(|h1| !h1.ok) {
            if attempt < attempts {
                notes.push(format!("heat attempt {}: {} entities cold", attempt, h1.cold.len()));
                for u in &h1.cold {
                    bias_around(&mut bias, u.tile(), -2, 2, 1.0);
                }
                let again = reroute(&bias, &result);
                observe(TrialEvent::Route { label: format!("reroute {}", attempt), result: &again });
                if again.success {
                    result = again;
                }
                continue;
            }
        }
        let heat = heat0.as_ref().or(heat1.as_ref());
        let offset = entities.len();
        let mut all: Vec<PlacedEntity> = match &heat1 {
            Some(h1) => h1.entities.clone(),
            None => entities.iter().chain(&poles).cloned().collect(),
        };
        all.extend(heat_pipes0.iter().cloned());
        if let Some(h1) = &heat1 {
            all.extend(h1.pipes.iter().cloned());
        }
        let marks: Vec<GroundTile> = if config.marker_tile == "none" {
            vec![]
        } else {
            config.reserved_rects(w, h).iter().flat_map(|r| border_tiles(r, &config.marker_tile)).collect()
        };
        let layout = Layout {
            w,
            h,
            entities: all,
            wires: wires.iter().map(|(a, b)| (a + offset, b + offset)).collect(),
            label: format!("factorio-optimizer {}x{} seed {}", w, h, seed),
            tiles: marks,
            circuit_wires: ctl.circuit_wires.clone(),
        };
        // Outside the box: harness, poles in the ring, and ring ports (in test mode the inputs are fed, not listed).
        let in_box = |t: &Tile| (0..w).contains(&t.x) && (0..h).contains(&t.y);
        let mut outside_allowed: HashSet<Tile> = outside.iter().copied().collect();
        outside_allowed.extend(poles.iter().flat_map(|p| p.rect().tiles()).filter(|t| !in_box(t)));
        outside_allowed.extend(ringed.sources.iter().map(|s| s.tile));
        if let Some(ht) = heat {
            outside_allowed.extend(ht.ports.iter().copied());
            outside_allowed.extend(ht.pipes.iter().map(|p| p.tile()).filter(|t| !in_box(t)));
        }
        let mut spec = validation_spec(
            data,
            plan,
            config,
            &placement,
            &sources,
            config.power.mode != "none",
            &outside_allowed,
            &ringed.outputs,
        );
        spec.heat = heat.map(|ht| HeatSpec { ports: ht.ports.iter().copied().collect(), poles: config.heat.poles });
        if let Some(ht) = heat {
            if !ht.ok {
                notes.push(format!("heat: {} entities stay cold", ht.cold.len()));
            }
            notes.push(format!("heat ports at {}", kotlin_list(ht.ports.iter())));
        }
        // A port that must be one belt (a link between blocks of a factory) is one belt: its other end is one belt.
        let mut by_port: IndexMap<i32, Vec<Tile>> = IndexMap::new();
        for (p, t) in ringed.sources.iter().map(|s| (s.port, s.tile)).chain(ringed.outputs.iter().map(|o| (o.port, o.tile))) {
            if p >= 0 && plan.ports[p as usize].single {
                by_port.entry(p).or_default().push(t);
            }
        }
        let mut extra_errors: Vec<ValidationError> = Vec::new();
        for (p, ts) in &by_port {
            let distinct: IndexSet<Tile> = ts.iter().copied().collect();
            if distinct.len() > 1 {
                extra_errors.push(verr(
                    ErrorType::Unsupported,
                    ts[0],
                    format!("{} must be one belt at its port, uses {}", plan.ports[*p as usize].item, distinct.len()),
                ));
            }
        }
        // ... and it is there at all: stitching joins every link between blocks at its ports.
        for p in missing_link_ports(plan, &ringed.sources, &ringed.outputs) {
            extra_errors.push(verr(
                ErrorType::Unsupported,
                Tile::new(0, 0),
                format!("{} {} port {} has no belt", p.item, if p.output { "output" } else { "input" }, p.id),
            ));
        }
        if let Some(sp) = crowded_lane_pair(&ringed.sources, &ringed.outputs) {
            extra_errors.push(verr(
                ErrorType::Unsupported,
                sp.tile,
                format!("a port beside the {} lane pair's port", sp.item),
            ));
        }
        for m in &ends.missing {
            extra_errors.push(verr(ErrorType::Unsupported, Tile::new(0, 0), m.clone()));
        }
        let mut errors = validate(&layout, &spec);
        errors.extend(extra_errors);
        observe(TrialEvent::Layout { layout: &layout, errors: &errors });
        if beacons.as_ref().is_some_and(|b| !b.ok()) {
            return fail!("beacons", Some(result), errors, Some(layout));
        }
        if !ok {
            return fail!("power", Some(result), errors, Some(layout));
        }
        if !errors.is_empty() {
            return fail!("validate", Some(result), errors, Some(layout));
        }
        let sc = score(&layout, config);
        return TrialResult {
            success: true,
            w,
            h,
            seed,
            layout: Some(layout),
            placement: Some(placement.clone()),
            errors,
            route: Some(result),
            score: sc,
            stage: "ok".to_string(),
            anneal_t0: an.last_t0(),
            millis: t0.elapsed().as_millis() as i64,
            notes: notes.clone(),
            sources: ringed.sources,
            outputs: ringed.outputs,
            summary: summary!(),
            heat_ports: heat.map(|ht| ht.ports.clone()).unwrap_or_default(),
        };
    }
    fail!("power", Some(result), vec![], None)
}

/// Moves the machines within [radius] tiles of each cluster of [conflicts] one tile away from the cluster's centre (two
/// tiles, or along the other axis, when that is blocked), outermost first so the inner ones find room. Returns how many
/// moved.
pub fn spread_around(model: &mut PlaceModel, conflicts: &[Tile], radius: i32) -> usize {
    if conflicts.is_empty() {
        return 0;
    }
    let dist = |model: &PlaceModel, m: usize, t: Tile| -> i32 {
        let dx = 0.max(model.px[m] - t.x).max(t.x - (model.px[m] + model.mw[m] - 1));
        let dy = 0.max(model.py[m] - t.y).max(t.y - (model.py[m] + model.mh[m] - 1));
        dx + dy
    };
    let mut clusters: Vec<Vec<Tile>> = Vec::new();
    for &t in conflicts {
        match clusters.iter_mut().find(|cl| cl.iter().any(|c| c.manhattan(t) <= 2 * radius)) {
            Some(c) => c.push(t),
            None => clusters.push(vec![t]),
        }
    }
    let mut done: HashSet<usize> = HashSet::new();
    let dirs = crate::geom::Dir::ALL;
    for cl in &clusters {
        let cx = ksum(cl.iter().map(|t| t.x as f64)) / cl.len() as f64;
        let cy = ksum(cl.iter().map(|t| t.y as f64)) / cl.len() as f64;
        let mx = |model: &PlaceModel, m: usize| model.px[m] as f64 + model.mw[m] as f64 / 2.0;
        let my = |model: &PlaceModel, m: usize| model.py[m] as f64 + model.mh[m] as f64 / 2.0;
        let mut ms: Vec<usize> =
            (0..model.n_m).filter(|&m| !done.contains(&m) && cl.iter().any(|t| dist(model, m, *t) <= radius)).collect();
        // sortedByDescending: stable, larger first.
        let key: Vec<f64> = (0..model.n_m).map(|m| (mx(model, m) - cx).abs() + (my(model, m) - cy).abs()).collect();
        ms.sort_by(|a, b| key[*b].total_cmp(&key[*a]));
        for m in ms {
            let dx = mx(model, m) - cx;
            let dy = my(model, m) - cy;
            let horizontal = dx.abs() >= dy.abs();
            use crate::geom::Dir;
            let primary = if horizontal {
                if dx >= 0.0 { Dir::E } else { Dir::W }
            } else if dy >= 0.0 {
                Dir::S
            } else {
                Dir::N
            };
            let secondary = if horizontal {
                if dy >= 0.0 { Dir::S } else { Dir::N }
            } else if dx >= 0.0 {
                Dir::E
            } else {
                Dir::W
            };
            let _ = dirs;
            for (d, k) in [(primary, 1), (primary, 2), (secondary, 1)] {
                let nx = [model.px[m] + d.dx() * k];
                let ny = [model.py[m] + d.dy() * k];
                let nr = [model.rot[m]];
                if model.legal(&[m], &nx, &ny, &nr) {
                    model.move_to(&[m], &nx, &ny, &nr);
                    done.insert(m);
                    break;
                }
            }
        }
    }
    done.len()
}

/// Shifts one machine next to [conflicts] by one or two tiles (random machine, direction and distance among the legal
/// moves) and returns its id, or none if none can move.
pub fn nudge_near(an: &mut Annealer, conflicts: &[Tile]) -> Option<usize> {
    if conflicts.is_empty() {
        return None;
    }
    let model = &an.model;
    let dist = |m: usize, t: Tile| -> i32 {
        let dx = 0.max(model.px[m] - t.x).max(t.x - (model.px[m] + model.mw[m] - 1));
        let dy = 0.max(model.py[m] - t.y).max(t.y - (model.py[m] + model.mh[m] - 1));
        dx + dy
    };
    let mut near: Vec<usize> = (0..model.n_m).filter(|&m| conflicts.iter().any(|t| dist(m, *t) <= 3)).collect();
    while !near.is_empty() {
        let i = an.rnd.next_int_bound(near.len() as i32) as usize;
        let m = near.remove(i);
        let mut moves: Vec<(crate::geom::Dir, i32)> =
            crate::geom::Dir::ALL.iter().flat_map(|d| [1, 2].map(|k| (*d, k))).collect();
        an.rnd.shuffle(&mut moves);
        for (d, k) in moves {
            let model = &mut an.model;
            let nx = [model.px[m] + d.dx() * k];
            let ny = [model.py[m] + d.dy() * k];
            let nr = [model.rot[m]];
            if model.legal(&[m], &nx, &ny, &nr) {
                model.move_to(&[m], &nx, &ny, &nr);
                return Some(m);
            }
        }
    }
    None
}

/// Scales [p] into [model]'s box and pushes each machine to the nearest legal spot (spiral search), keeping the
/// relative arrangement.
pub fn legalize(p: &Placement, model: &mut PlaceModel) -> Placement {
    let sx = model.w as f64 / p.w as f64;
    let sy = model.h as f64 / p.h as f64;
    model.clear();
    let mut out: Vec<PlacedMachine> = Vec::new();
    let mut order: Vec<&PlacedMachine> = p.machines.iter().collect();
    order.sort_by_key(|m| m.y * 10000 + m.x);
    for pm in order {
        let m = pm.id as usize;
        let tx = ((pm.x as f64 * sx).round() as i32).clamp(0, 0.max(model.w - model.mw[m]));
        let ty = ((pm.y as f64 * sy).round() as i32).clamp(0, 0.max(model.h - model.mh[m]));
        let mut found: Option<PlacedMachine> = None;
        'search: for r in 0..=model.w.max(model.h) {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    let code0 = pm.rot.ordinal() as i32 + if pm.mirror { 4 } else { 0 };
                    let codes: Vec<i32> = if model.fluid[m] {
                        let mut c = vec![code0];
                        for k in 0..8 {
                            if k != code0 {
                                c.push(k);
                            }
                        }
                        c
                    } else {
                        vec![0]
                    };
                    for code in codes {
                        let (x, y) = (tx + dx, ty + dy);
                        if model.legal(&[m], &[x], &[y], &[code]) {
                            found = Some(PlacedMachine {
                                id: m as i32,
                                x,
                                y,
                                rot: crate::geom::Dir::from_ordinal((code % 4) as usize),
                                mirror: code >= 4,
                            });
                            break 'search;
                        }
                    }
                }
            }
        }
        let Some(f) = found else {
            model.clear();
            return Placement { w: model.w, h: model.h, machines: p.machines.clone() };
        };
        model.place_one(m, f.x, f.y, f.rot.ordinal() as i32 + if f.mirror { 4 } else { 0 });
        out.push(f);
    }
    model.clear();
    out.sort_by_key(|m| m.id);
    Placement { w: model.w, h: model.h, machines: out }
}

/// Ring tiles a heat port may take on [edge] ("any": every side) of a [w] x [h] box.
pub fn heat_port_tiles(edge: &str, w: i32, h: i32) -> Vec<Tile> {
    let sides: Vec<&str> = if edge == "any" { vec!["north", "east", "south", "west"] } else { vec![edge] };
    sides
        .into_iter()
        .flat_map(|side| -> Vec<Tile> {
            match side {
                "north" => (0..w).map(|x| Tile::new(x, -1)).collect(),
                "south" => (0..w).map(|x| Tile::new(x, h)).collect(),
                "west" => (0..h).map(|y| Tile::new(-1, y)).collect(),
                _ => (0..h).map(|y| Tile::new(w, y)).collect(),
            }
        })
        .collect()
}
