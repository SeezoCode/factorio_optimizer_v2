//! Port of src/main/kotlin/config/Tuning.kt: experiment knobs. Defaults come from tuning.json (the measured values);
//! a job may override any of them in its own `tuning` section.

use crate::data::loader::read_resource_or_file;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct Tuning {
    pub planner: PlannerTuning,
    pub net: NetTuning,
    pub place: PlaceTuning,
    pub route: RouteTuning,
    pub search: SearchTuning,
}

/// [a] with [b] merged over it: objects key by key (recursively), anything else replaced.
pub fn merge_json(a: &Value, b: &Value) -> Value {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            let mut m: Map<String, Value> = x.clone();
            for (k, v) in y {
                let nv = match x.get(k) {
                    Some(old) => merge_json(old, v),
                    None => v.clone(),
                };
                m.insert(k.clone(), nv);
            }
            Value::Object(m)
        }
        _ => b.clone(),
    }
}

impl Tuning {
    /// This tuning with [overrides] (same layout as tuning.json, any subset of keys) merged over it.
    pub fn with_overrides(&self, overrides: Option<&Map<String, Value>>) -> Result<Tuning> {
        let Some(o) = overrides.filter(|o| !o.is_empty()) else {
            return Ok(self.clone());
        };
        let merged = merge_json(&serde_json::to_value(self)?, &Value::Object(o.clone()));
        crate::util::json::read_value(merged)
            .map_err(|e| anyhow!("Bad tuning override (keys and layout as in tuning.json): {}", e))
    }

    /// Pretty JSON (four-space indent, as the Kotlin version wrote it).
    pub fn to_json(&self) -> String {
        crate::util::json::pretty(self)
    }

    pub fn parse(text: &str) -> Result<Tuning> {
        crate::util::json::read(text)
    }

    pub fn load(name: &str) -> Result<Tuning> {
        Tuning::parse(&read_resource_or_file(name)?)
    }

    /// tuning.json built in (the measured defaults), else the built-in ones.
    pub fn defaults() -> Tuning {
        Tuning::load("tuning.json").unwrap_or_default()
    }
}

/// Linear-program weights. Machines cost their area in assembler units (3 x 3 = 1) per machine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlannerTuning {
    /// Per item/s supplied through a port.
    pub supply_cost_item: f64,
    /// Per fluid unit/s supplied.
    pub supply_cost_fluid: f64,
    /// Per item/s of a by-product leaving the block unused (cracking and recycling are usually cheaper).
    pub surplus_cost_item: f64,
    pub surplus_cost_fluid: f64,
    /// Branch-and-bound nodes each search of the planner's integer program (recipes at whole machines) may take: a
    /// work limit, so the same job plans the same however busy the machine is. With [fixed_charge_rounds] the knob for
    /// how long planning may take. SCIP on Py science 1's first search (1331 recipes, an Apple M5): 5000 nodes 39 s
    /// for 302.0, 20 000 (the Kotlin version's) 107 s for 295.3. The whole plan at 5000 nodes in the cloud container
    /// (4 shared cores): 573 s, 29 machines.
    pub fixed_charge_nodes: i64,
    /// Rounds of that program at most. Each after the first starts from the best so far, whose cost bounds every
    /// recipe's machine count far more tightly (the program's big-M), and adds the recipes that could stand in for
    /// some of its chain: a reformulation the solver cannot make on its own. The rounds stop early once one finds
    /// nothing cheaper. 1: one round.
    pub fixed_charge_rounds: usize,
    /// Searches of each round: this many, each with its own random seed, the best kept (seed 0 is the one search
    /// there was before). Each is bounded by [fixed_charge_nodes] alone, so the plan is the same however many run at
    /// once: the plan phase runs its threads' worth side by side (fo diag and the other tools: one per core).
    pub fixed_charge_searches: usize,
    /// Share of the tiles around a machine its belt inserters may take. A recipe whose machines would need more gets
    /// more machines, each with a smaller share (fast machines with productivity need this most).
    pub access_share: f64,
    /// A machine planned with beacons in the lattice stands with one side against its beacon row, so only the other
    /// three count for [access_share].
    pub beacon_side: bool,
    /// Direct-insertion clusters: an item made and used only inside the block gets at least one producer per this
    /// many consumer machines, so each producer can sit next to its consumers and feed them by direct insertion
    /// instead of a belt (players trade a spare assembler for a belt). A producer that cannot feed two consumers gets
    /// one per consumer, so none shares its output between direct insertion and a belt. 0 keeps the fewest machines.
    pub di_consumers_per_producer: i32,
    /// Rates with a margin (0: off). The chosen recipes are solved once more so that every item the block makes and
    /// uses is still in surplus when every maker runs slow and every user fast by this share (0.01: 1%), no recipe
    /// below the rate the exact balance gave it. The surplus leaves as a by-product. A plan balanced to the last unit
    /// holds only while every machine runs at exactly its rate (docs/WHY_NO_SCIENCE.md, docs/GO_NO_GO.md): with a
    /// margin a meter a little off, or a late delivery, takes from surplus and not from a neighbour. Carriers that
    /// only go round (barrels, cages, heat bricks) cannot be in surplus: they stay balanced exactly (plan.json
    /// "rings"). The cost compounds round production loops: about a quarter more raw input at 0.01 for Py's
    /// production science, 60% at 0.02.
    pub margin: f64,
    /// The most of its full speed a machine is planned to run (machine counts round up past it; block rebalancing
    /// stops there). A chain of machines planned at exactly full speed loses for good whatever one inserter swing or
    /// belt gap costs: in game the 2/s six-science factory's rail and iron-stick machines, planned at 100%, left
    /// production science 10% short; green science 1/s from plates made 0.92/s at 1 and 1/s at 0.97. 1: no headroom.
    pub max_utilization: f64,
    /// Further utilization factor per level up the production chain (a recipe's level: its longest way down to a
    /// target), so suppliers flat out more than cover their consumers flat out: with equal headroom everywhere, a
    /// consumer whose own output is short runs flat out and takes more than its share of a shared input, and in a
    /// factory of blocks the spare capacity of another block cannot help. 1: the same headroom everywhere.
    pub upstream_utilization: f64,
    /// The validator lets a machine making an intermediate run at most [max_utilization] of its full speed to fill a
    /// belt, so a belt only producers flat out can fill is rejected (a gear belt fed by two assemblers flat out left
    /// automation science 7% short in game). Off by default: where a block sends one item out on several belts, the
    /// whole machines it has may not split between them at that speed (19 advanced-circuit assemblers for 8.79/s and
    /// 4.76/s need 20), and such a block never gets a layout.
    pub headroom_check: bool,
}

impl Default for PlannerTuning {
    fn default() -> Self {
        PlannerTuning {
            supply_cost_item: 0.001,
            supply_cost_fluid: 0.0001,
            surplus_cost_item: 10.0,
            surplus_cost_fluid: 0.1,
            fixed_charge_nodes: 5_000,
            fixed_charge_rounds: 3,
            fixed_charge_searches: 4,
            access_share: 0.75,
            beacon_side: true,
            di_consumers_per_producer: 0,
            margin: 0.0,
            max_utilization: 0.97,
            upstream_utilization: 1.0,
            headroom_check: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NetTuning {
    /// Target belt utilisation when splitting an item over several belts.
    pub belt_utilisation: f64,
}

impl Default for NetTuning {
    fn default() -> Self {
        NetTuning { belt_utilisation: 0.9 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PlaceTuning {
    pub alpha: f64,
    /// RUDY overflow weight. The plan started at 0.5; 20 measured best on T3/T4 (see TUNING.md).
    pub beta: f64,
    /// Weight of the router's congestion map in the placer's cost after a failed route (1 measured best, NIGHT_LOG).
    pub beta2: f64,
    /// Pin-access weight (plan start 4; 12 measured best).
    pub gamma: f64,
    /// Direct-insertion bonus per belt inserter a fitting pair saves, in units of one belt tile.
    pub delta: f64,
    /// Weight of the belts direct insertion removes: a net inside the block (no port) whose every consumer has a
    /// fitting direct-insertion pair needs no belt at all, so its whole wirelength term and [net_removal_bonus] are
    /// credited back; a net partly covered gets the square of the covered share of half that, so the annealer feels
    /// the way to the whole cluster. 0 turns it off.
    pub net_removal: f64,
    /// Belt tiles a removed net saves beyond its wirelength estimate: its belt inserters, ends and crossings.
    pub net_removal_bonus: f64,
    /// Share of annealing moves that put one machine of a direct-insertion pair that does not fit yet right beside
    /// the other (a 1-tile gap, or 3 for long-handed inserters, on a random side), so clusters form in one step.
    /// 0: off.
    pub di_snap_share: f64,
    /// Direct-insertion clusters (place/clusters.rs): consumers placed around the producers of the items they need at
    /// fixed offsets, each cluster moved and turned whole, so the belts between them are never built. Starts are
    /// random (no column or warm starts). Best with planner.di_consumers_per_producer 2.
    pub clusters: bool,
    /// With [clusters]: also cells (a row of machines between two clusters). Off keeps sandwiches, stacks and duos.
    pub cells: bool,
    /// Duos only (without [clusters]): a consumer that needs more than one producer's output, and at most two, gets
    /// two producers of its own and sits between them (cable, circuit, cable). Electronic circuits 30/s: 47 x 46
    /// against 53 x 52, 517 belt tiles against 919, 2 inserters per machine against 3.9. Nothing changes where no
    /// consumer needs that (science). Off with beacons and with heat (the cluster ignores beacon rows and heat pipe
    /// lattices).
    pub duos: bool,
    /// Weight of the squared beacon shortfall per machine (beacons in lattice mode, see BeaconConfig).
    pub beacon_weight: f64,
    pub rudy_bin: i32,
    /// Belt-access demand around machines, added to the RUDY bins: per belt terminal, its inserters plus
    /// access_belt_tiles belt tiles, spread over a band access_range tiles wide around the machine and scaled by
    /// access_demand (0 turns it off). Many-input machines then keep room for the belts that pass them.
    pub access_demand: f64,
    pub access_belt_tiles: f64,
    pub access_range: i32,
    /// VPR crossing-count correction q(k): (terminal count, factor) points, interpolated linearly.
    pub q_table: Vec<Vec<f64>>,
    pub shift_share: f64,
    pub swap_share: f64,
    pub t0_factor: f64,
    pub moves_per_temp_factor: f64,
    pub stop_factor: f64,
    pub target_acceptance: f64,
    pub max_moves: i64,
    /// Anneal budget per machine (the budget is the smaller of this times the machine count and max_moves).
    pub moves_per_machine: i64,
    pub feedback_rounds: i32,
    /// A trial whose best routing round ended within this many conflicts goes back to that round's placement and
    /// retries up to near_miss_attempts times: each retry shifts one machine next to a remaining conflict by a tile
    /// or two and routes again with a larger endgame (different shuffles each time).
    pub near_miss_max: i32,
    pub near_miss_attempts: i32,
    /// Endgame budget multiplier (rounds and time) for near-miss retries.
    pub near_miss_endgame_factor: f64,
    /// A trial whose best round ended with more conflicts than a near miss but at most spread_max moves the machines
    /// within spread_radius tiles of each conflict cluster one tile outward and routes again, up to spread_attempts
    /// times (each building on the last if it got closer). Off by default (0): it did not raise success rates and
    /// costs time (NIGHT_LOG sweep 4).
    pub spread_max: i32,
    pub spread_attempts: i32,
    pub spread_radius: i32,
    pub feedback_t0_divisor: f64,
    /// How a net's belt length is estimated: "hpwl" (bounding box of its machines times q(k)) or "path" (the bounding
    /// box plus path_weight times the gaps a greedy path leaves between the machines' inserter rings, so machines
    /// along one corridor cost no more than its length and scattered ones pay for every detour).
    pub belt_cost: String,
    pub path_weight: f64,
    /// Starting placement: "random", "columns" (machines of a recipe stacked flush in columns, column_gap tiles of
    /// corridor between columns, refined at a low temperature so the structure stays), or "mixed" (columns on even
    /// seeds, random on odd ones).
    pub initial: String,
    pub column_gap: i32,
    /// Free tiles between machines within a column (0: flush; 1 leaves a lane for belts crossing the column).
    pub column_spacing: i32,
    /// Share of annealing moves that shift or swap a whole column of machines (random starts).
    pub column_share: f64,
    /// From a column start, only moves that keep columns: shift or swap whole columns, swap two machines, slide a
    /// machine up or down its column, rotate a fluid machine in place. False (measured better on chemical science,
    /// equal on job 9) lets single machines leave their column once annealing starts.
    pub column_moves_only: bool,
    /// With column moves only: whether two machines of different columns may swap (mixing the columns' recipes).
    pub column_swap_across: bool,
    /// Starting temperature when refining a column start, as a share of the sampled one.
    pub column_t0_scale: f64,
    /// Largest shift of the first refinement moves from a column start, in tiles.
    pub column_start_range: i32,
}

impl Default for PlaceTuning {
    fn default() -> Self {
        PlaceTuning {
            alpha: 1.0,
            beta: 20.0,
            beta2: 1.0,
            gamma: 12.0,
            delta: 6.0,
            net_removal: 0.0,
            net_removal_bonus: 12.0,
            di_snap_share: 0.0,
            clusters: false,
            cells: true,
            duos: true,
            beacon_weight: 15.0,
            rudy_bin: 4,
            access_demand: 1.0,
            access_belt_tiles: 3.0,
            access_range: 2,
            q_table: [
                (1.0, 1.0),
                (3.0, 1.0),
                (4.0, 1.0828),
                (5.0, 1.1536),
                (6.0, 1.2206),
                (7.0, 1.2823),
                (8.0, 1.3385),
                (9.0, 1.3991),
                (10.0, 1.4493),
                (15.0, 1.6899),
                (20.0, 1.8924),
                (25.0, 2.0743),
                (30.0, 2.2334),
                (35.0, 2.3895),
                (40.0, 2.5356),
                (45.0, 2.6625),
                (50.0, 2.7933),
            ]
            .iter()
            .map(|&(k, q)| vec![k, q])
            .collect(),
            shift_share: 0.6,
            swap_share: 0.3,
            t0_factor: 20.0,
            moves_per_temp_factor: 10.0,
            stop_factor: 0.005,
            target_acceptance: 0.44,
            max_moves: 2_000_000,
            moves_per_machine: 20_000,
            feedback_rounds: 3,
            near_miss_max: 4,
            near_miss_attempts: 4,
            near_miss_endgame_factor: 3.0,
            spread_max: 0,
            spread_attempts: 3,
            spread_radius: 3,
            feedback_t0_divisor: 20.0,
            belt_cost: "hpwl".into(),
            path_weight: 1.0,
            initial: "random".into(),
            column_gap: 3,
            column_spacing: 1,
            column_share: 0.1,
            column_moves_only: false,
            column_swap_across: true,
            column_t0_scale: 0.05,
            column_start_range: 3,
        }
    }
}

impl PlaceTuning {
    /// Crossing-count correction q(k), interpolated linearly in the table, extended linearly past its end.
    pub fn q(&self, k: i32) -> f64 {
        let t = &self.q_table;
        let k = k as f64;
        if k <= t[0][0] {
            return t[0][1];
        }
        for i in 1..t.len() {
            if k <= t[i][0] {
                let (k0, q0) = (t[i - 1][0], t[i - 1][1]);
                let (k1, q1) = (t[i][0], t[i][1]);
                return q0 + (q1 - q0) * (k - k0) / (k1 - k0);
            }
        }
        let l = t.last().expect("q table");
        l[1] + (k - l[0]) * 0.02616
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RouteTuning {
    pub belt_base: f64,
    pub turn_penalty: f64,
    pub ug_penalty: f64,
    pub ug_penalty_per_tile: f64,
    pub inserter_base: f64,
    pub long_inserter_base: f64,
    pub chest_base: f64,
    pub pin_reservation: f64,
    /// Two chains share a belt only if their consumer machines overlap at least this much (shared / all).
    pub lane_share_overlap: f64,
    /// Extra cost of an underground pair of the weaving tier over one of the main tier (B5).
    pub weave_penalty: f64,
    /// Extra cost of a splitter that starts a belt branch (B9).
    pub splitter_cost: f64,
    /// Extra cost of a dead-end splitter pickup (B14) on top of [splitter_cost]: a splitter on the chain whose second
    /// half, beside it, leads nowhere, so an inserter can pick from that half.
    pub stub_cost: f64,
    /// Aquilo (heat on): extra cost of a belt whose two side tiles are both taken (no heat pipe could touch it but at
    /// its ends), and half of it for a belt that takes the last free side tile of a belt beside it.
    pub heat_wall_cost: f64,
    /// While visiting producers, extra cost on the access tiles of the same net's consumers.
    pub own_consumer_reservation: f64,
    /// Start producers tried per net and iteration before the net counts as unrouted.
    pub start_attempts: i32,
    /// Leg undo-and-retry steps per net attempt when the chain gets trapped.
    pub max_backtracks: i32,
    /// Nets needing more inserter visits than this are split into several belt chains.
    pub max_chain_visits: i32,
    /// A* reruns per leg after forbidding a state whose path crossed itself.
    pub repair_restarts: i32,
    pub dead_end_conflict: f64,
    pub p_fac_first: f64,
    pub p_mult: f64,
    /// Cap on the present-congestion factor (VPR's max_pres_fac).
    pub p_fac_max: f64,
    pub h_fac: f64,
    pub max_iterations: i32,
    pub stagnation_stop: i32,
    pub full_reroute_iterations: i32,
    /// Weighted A* factor; 1.0 keeps the heuristic admissible.
    pub heuristic_weight: f64,
    /// Reroutes first try the chain's previous terminal order.
    pub keep_chain_order: bool,
    /// Log a per-iteration overuse breakdown.
    pub trace_detail: bool,
    /// Allow a belt directly after an underground exit to turn. VERIFY in game.
    pub turn_after_ug_exit: bool,
    /// Endgame (LNS) after negotiation stalls: rounds of ripping up and rerouting everything near the conflicts.
    pub endgame_rounds: i32,
    /// Half-width of the square ripped up around each conflict; grows by 2 every 4 rounds.
    pub endgame_radius: i32,
    /// Negotiation iterations among the rerouted nets per endgame round.
    pub endgame_iterations: i32,
    /// The endgame runs only when negotiation ends this close to a solution.
    pub endgame_max_overuse: i32,
    /// ... or within this many conflicts per belt chain, whichever is larger (big blocks have more).
    pub endgame_overuse_per_chain: f64,
    pub endgame_max_unrouted: i32,
    /// Weight of each conflict left at the end in the congestion map handed back to the placer.
    pub feedback_overuse_weight: f64,
    /// The endgame stops starting rounds after this multiple of the negotiation's own time.
    pub endgame_time_factor: f64,
    /// A net's flow above this share of a belt is split over several belt chains.
    pub chain_belt_share: f64,
    /// An input port short of the next consumer it serves by at most this share of that consumer's need takes it
    /// whole (its chain runs that much short) rather than leave the rest to a chain from the block's producers: in
    /// the game a consumer on two belts takes from each as fast as its inserters go, not by the planned split (Py
    /// chemical science's block 14: lime took 1.32 of its 1.36 coke/s from the port's belt and its other 0.04 from
    /// coal-phenol's belt, which then fed lime as much as the three graphite makers it was planned for; the model
    /// found graphite starved). 0 (the default): split as before (the 1e-6/s crumb only); port_one_chain covers the
    /// case.
    pub port_whole_share: f64,
    /// An item a block gets through one input port and also makes, all of it fitting one belt and no output port but
    /// an overflow: one chain from the port past every consumer with the makers dropping onto it, not a chain from
    /// the port and another from the makers (a consumer on both drained the makers' belt, see the path finder's
    /// general chains 0b).
    pub port_one_chain: bool,
    /// A chain carrying less than this (items/s, all its producers and its port together) past two or more
    /// consumers visits its biggest consumer last: what the others leave rolls to the belt's end and queues there,
    /// so the end is where the most is needed. Py science 3's gas bladders (0.06/s) passed the hot-air maker
    /// (0.046/s) at hop 18 of 26 on their way to the acetylene maker (0.007/s) at the end: 292 queued there while the
    /// hot-air maker stood short, the queue two hours of the plan's bladders from reaching back to it (the flow
    /// model, 2026-11-30). A chain that does not route so routes once more without it. 0 (the default): off.
    pub last_user_below: f64,
    /// With [last_user_below]: the user visited last is the biggest of the loop's own users when the chain has any (a
    /// consumer making an item the chain's makers take: a barrel filler on the empty barrels' chain, the fish-egg
    /// breeder on the fish chain), else the biggest. Chemical science's empty barrels queued 125 deep before a
    /// wax-barrel filler planned at 0.0001 crafts/s at their belt's end while the busy fillers before it stood short,
    /// and py science 2's fish 308 deep past the fish-egg breeder at the zipir-egg makers; once the warm-up's
    /// carriers and loop starters stopped, both loops died with their stock out of reach (the flow model,
    /// 2026-12-04). Off by default.
    pub last_user_loop: bool,
    /// A chain may weave through the second underground tier while its flow (on a lane pair, each item's) fits this
    /// share of one of that tier's lanes.
    pub weave_belt_share: f64,
    /// How many tile conflicts one unrouted chain counts as when comparing routing iterations and rounds.
    pub unrouted_penalty: i32,
    /// Search states one path search (belt or pipe) may expand before it gives up.
    pub max_expansions: i32,
}

impl Default for RouteTuning {
    fn default() -> Self {
        RouteTuning {
            belt_base: 1.0,
            turn_penalty: 0.2,
            ug_penalty: 2.0,
            ug_penalty_per_tile: 0.1,
            inserter_base: 0.5,
            long_inserter_base: 0.6,
            chest_base: 0.5,
            pin_reservation: 1.5,
            lane_share_overlap: 0.5,
            weave_penalty: 1.0,
            splitter_cost: 2.0,
            stub_cost: 0.0,
            heat_wall_cost: 3.0,
            own_consumer_reservation: 3.0,
            start_attempts: 3,
            max_backtracks: 12,
            max_chain_visits: 12,
            repair_restarts: 40,
            dead_end_conflict: 1.0,
            p_fac_first: 0.5,
            p_mult: 1.1,
            p_fac_max: 1000.0,
            h_fac: 0.5,
            max_iterations: 120,
            stagnation_stop: 40,
            full_reroute_iterations: 5,
            heuristic_weight: 1.2,
            keep_chain_order: false,
            trace_detail: false,
            turn_after_ug_exit: true,
            endgame_rounds: 30,
            endgame_radius: 3,
            endgame_iterations: 4,
            endgame_max_overuse: 150,
            endgame_overuse_per_chain: 2.0,
            endgame_max_unrouted: 4,
            feedback_overuse_weight: 2.0,
            endgame_time_factor: 2.0,
            chain_belt_share: 0.9,
            port_whole_share: 0.0,
            port_one_chain: true,
            last_user_below: 0.0,
            last_user_loop: false,
            weave_belt_share: 0.98,
            unrouted_penalty: 10,
            max_expansions: 3_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchTuning {
    /// s_lo = sqrt(machine area * factor).
    pub area_factor: f64,
    pub warm_t0_divisor: f64,
    /// Extra seed rounds at the smallest feasible size (and the one below) once the interval closes.
    pub extra_rounds: i32,
    /// Until a first success the box grows by this factor (a failure is usually a routing dead end, not a lack of
    /// room).
    pub grow_factor: f64,
    /// Seed rounds at each size before growing the box.
    pub grow_rounds: i32,
}

impl Default for SearchTuning {
    fn default() -> Self {
        SearchTuning { area_factor: 1.8, warm_t0_divisor: 10.0, extra_rounds: 1000, grow_factor: 1.25, grow_rounds: 2 }
    }
}
