//! Port of the data part of src/main/kotlin/plan/Plan.kt: machines, ports, terminals, nets and the plan, in plan.json's
//! format (camelCase keys, every field written, unknown keys refused when read back).

use crate::config::{ConfigSource, RunConfiguration};
use crate::data::{game, GameTables};
use crate::plan::modules::beacon_need;
use anyhow::Result;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub type Rates = IndexMap<String, f64>;

/// SINK: inserter into a chest; OUTPUT: leaves the block at a port on the edge (belt or pipe).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Role {
    Producer,
    Consumer,
    Sink,
    Source,
    Output,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, from = "MachineInstanceIn")]
pub struct MachineInstance {
    pub id: i32,
    pub recipe: String,
    pub machine: String,
    pub w: i32,
    pub h: i32,
    /// Fluid ingredient this machine needs on its fluid input, or none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub needs_fluid: Option<String>,
    /// Items/s of the main product this instance makes.
    pub output_rate: f64,
    pub product: String,
    /// Items/s this instance consumes, per solid ingredient (fuel included).
    pub demand: Rates,
    /// Every product per second, items and fluids.
    pub products: Rates,
    /// Fluid ingredients per second.
    pub fluid_demand: Rates,
    /// Fluid -> 1-based input or output connection it uses (recipe fluidbox_index, else order).
    pub fluid_in: IndexMap<String, i32>,
    pub fluid_out: IndexMap<String, i32>,
    pub crafts: f64,
    /// Crafts/s this instance could run at: its crafting speed, and what its inserters (as many as [crafts] needs) can
    /// move. Machines of a recipe in different blocks of a factory may run at different rates up to this.
    pub max_crafts: f64,
    /// Beacons this machine was planned with (0 without beacons).
    pub beacons: i32,
    /// Crafts/s its crafting speed allows with 0, 1, ... [beacons] beacons in range (empty without beacons).
    pub beacon_crafts: Vec<f64>,
}

/// plan.json as read: [MachineInstance::products] defaults to the main product at its rate.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MachineInstanceIn {
    id: i32,
    recipe: String,
    machine: String,
    w: i32,
    h: i32,
    #[serde(default)]
    needs_fluid: Option<String>,
    output_rate: f64,
    product: String,
    demand: Rates,
    #[serde(default)]
    products: Option<Rates>,
    #[serde(default)]
    fluid_demand: Rates,
    #[serde(default)]
    fluid_in: IndexMap<String, i32>,
    #[serde(default)]
    fluid_out: IndexMap<String, i32>,
    #[serde(default)]
    crafts: f64,
    #[serde(default)]
    max_crafts: f64,
    #[serde(default)]
    beacons: i32,
    #[serde(default)]
    beacon_crafts: Vec<f64>,
}

impl From<MachineInstanceIn> for MachineInstance {
    fn from(m: MachineInstanceIn) -> Self {
        let products = m.products.unwrap_or_else(|| [(m.product.clone(), m.output_rate)].into_iter().collect());
        MachineInstance {
            id: m.id,
            recipe: m.recipe,
            machine: m.machine,
            w: m.w,
            h: m.h,
            needs_fluid: m.needs_fluid,
            output_rate: m.output_rate,
            product: m.product,
            demand: m.demand,
            products,
            fluid_demand: m.fluid_demand,
            fluid_in: m.fluid_in,
            fluid_out: m.fluid_out,
            crafts: m.crafts,
            max_crafts: m.max_crafts,
            beacons: m.beacons,
            beacon_crafts: m.beacon_crafts,
        }
    }
}

impl MachineInstance {
    pub fn label(&self) -> String {
        format!("{}#{}", self.recipe, self.id)
    }

    /// Items (not fluids) this machine makes.
    pub fn item_products(&self) -> Rates {
        self.products.iter().filter(|(k, _)| !self.fluid_out.contains_key(*k)).map(|(k, v)| (k.clone(), *v)).collect()
    }

    /// What it takes of [item] per second (items, else fluids), or none.
    pub fn takes(&self, item: &str) -> Option<f64> {
        self.demand.get(item).or_else(|| self.fluid_demand.get(item)).copied()
    }
}

fn edge() -> String {
    "edge".into()
}
fn minus_one() -> i32 {
    -1
}

/// The sushi loop's name: the item of its net and terminals (see [ProductionPlan::sushi]).
pub const SUSHI_BELT: &str = "sushi-1";

/// Where an input enters (or an output leaves): the union of the configured fixed tiles and edge segments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Port {
    pub id: i32,
    pub item: String,
    pub specs: Vec<ConfigSource>,
    #[serde(default)]
    pub fluid: bool,
    /// Items leave the block here instead of entering.
    #[serde(default)]
    pub output: bool,
    /// Exactly one belt (a link between blocks of a split factory, so its two ends pair up).
    #[serde(default)]
    pub single: bool,
    /// Another input port whose item should arrive on the same belt, one item per lane (-1: none).
    #[serde(default = "minus_one")]
    pub pair_with: i32,
    /// An input of 0/s for a catalyst (a machine that takes and gives back the same item or fluid): the loop between
    /// its output and input runs by itself once filled, but starts empty in a new build, so this is where to put some
    /// in once.
    #[serde(default)]
    pub priming: bool,
    /// What a block port ends in (docs/STITCH_REWRITE.md): "edge" (a belt or pipe on to the corridors or the
    /// factory's edge), "chest" (a local sink), "provider" and "requester" (a robot link's two ends), "void" (a fluid
    /// by-product destroyed in place). All but "edge" are built just outside the block with it.
    #[serde(default = "edge")]
    pub end: String,
}

impl Port {
    pub fn new(id: i32, item: impl Into<String>, specs: Vec<ConfigSource>) -> Self {
        Port {
            id,
            item: item.into(),
            specs,
            fluid: false,
            output: false,
            single: false,
            pair_with: -1,
            priming: false,
            end: edge(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Terminal {
    pub id: i32,
    pub role: Role,
    pub item: String,
    /// Items/s through this terminal (fluids: units/s).
    pub rate: f64,
    /// Inserters this terminal needs (1 for ports and fluids).
    pub k: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<i32>,
    #[serde(default)]
    pub fluid: bool,
}

fn one() -> i32 {
    1
}

/// All producers and consumers of one item (or fluid) in the block. Routing decides how many belts carry it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Net {
    pub id: i32,
    pub item: String,
    pub flow: f64,
    pub terminals: Vec<i32>,
    /// Belts this item needs at the configured tier.
    #[serde(default = "one")]
    pub belt_count: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane_pair: Option<i32>,
    #[serde(default)]
    pub fluid: bool,
}

fn one_f() -> f64 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProductionPlan {
    pub machines: Vec<MachineInstance>,
    pub ports: Vec<Port>,
    pub terminals: Vec<Terminal>,
    pub nets: Vec<Net>,
    /// Supplied through ports per second (items and fluids).
    pub raw_rates: Rates,
    /// The fluid part of [raw_rates].
    pub fluid_rates: Rates,
    pub recipe_rates: Rates,
    pub belt_tier: String,
    pub warnings: Vec<String>,
    /// Leaving the block per second: targets plus surplus by-products.
    #[serde(default)]
    pub outputs: Rates,
    /// Belt stack size (Space Age belt stacking; 1 without).
    #[serde(default = "one")]
    pub belt_stack: i32,
    /// Items that leave on a mixed belt (sushi), each to the name of its belt ("mixed-1"...): that name is the item of
    /// the belt's port, net and terminals; machines making them put them all on it with one inserter.
    #[serde(default)]
    pub mixed: IndexMap<String, String>,
    /// Items on the sushi loop (config SushiConfig), each to the belt's name ("sushi-1"): that name is the item of the
    /// loop's net and terminals. A machine making one puts it on with one inserter (gated on how many the loop holds,
    /// route::sushi_gates), machines using some take theirs with one; the belt runs back into its start.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub sushi: IndexMap<String, String>,
    /// The items the planner picked for the sushi loop (config SushiConfig), sorted. The planner gives them nets like
    /// any item; plan::sushi folds those a box (or a block) makes and uses all of into the loop and lists them in
    /// [sushi].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sushi_items: Vec<String>,
    /// The most of its full speed each recipe's machines are planned to run (planner.max_utilization, lower up the
    /// chain).
    #[serde(default)]
    pub utilization: Rates,
    /// The most of its full speed a machine making an intermediate may run to fill a belt, as the validator sees it
    /// (planner.max_utilization with planner.headroom_check, else 1).
    #[serde(default = "one_f")]
    pub headroom: f64,
    /// Items launched in rocket silos per second (rocket parts; a rocket is rocket_parts_required of them).
    #[serde(default)]
    pub launched: Rates,
    /// Items (and fluids) to put in by hand once so that the plan's production loops can start (see loop_seeds).
    #[serde(default)]
    pub seeds: Vec<String>,
    /// Of [seeds], those their loop only passes round one for one (heat bricks, barrels, cages): put in once, never
    /// more. The others are used up, and a loop is fed them until it runs.
    #[serde(default)]
    pub seed_carriers: Vec<String>,
    /// planner.margin the rates were solved with (0: balanced exactly). The machines' rates are then meter settings.
    #[serde(default)]
    pub margin: f64,
    /// With a margin: carriers that only go round, balanced exactly; they must never overflow.
    #[serde(default)]
    pub rings: Vec<String>,
}

impl ProductionPlan {
    /// Nets carried on belts (fluid nets are piped).
    pub fn belt_nets(&self) -> impl Iterator<Item = &Net> {
        self.nets.iter().filter(|n| !n.fluid)
    }
    pub fn terminal(&self, id: i32) -> &Terminal {
        &self.terminals[id as usize]
    }
    pub fn net_terminals<'a>(&'a self, net: &'a Net) -> impl Iterator<Item = &'a Terminal> + 'a {
        net.terminals.iter().map(move |&t| &self.terminals[t as usize])
    }
    pub fn machine_terminals(&self, machine: i32) -> impl Iterator<Item = &Terminal> {
        self.terminals.iter().filter(move |t| t.machine == Some(machine))
    }
    /// Machine footprints, plus a share of the beacons their rates need (each beacon serving about four machines).
    pub fn total_machine_area(&self) -> i32 {
        self.machines.iter().map(|m| m.w * m.h + beacon_need(m.crafts, &m.beacon_crafts) * 2).sum()
    }
    pub fn to_json(&self) -> String {
        crate::util::json::pretty(self)
    }
    pub fn parse(text: &str) -> Result<ProductionPlan> {
        crate::util::json::read(text)
    }
    pub fn write(&self, path: &std::path::Path) -> Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, self.to_json())?;
        Ok(())
    }
}

/// Share of a belt's throughput a bulk inserter's hand fills at when it picks from the belt. Measured in game: one
/// bulk inserter at hand size 12 took 13.5 iron/s from a full express belt into a beaconed gear assembler that wanted
/// more (19.4/s with the plain belt derate): 12 / (1 / 2.31 + 12 / (0.58 x 45)).
pub const BULK_PICKUP_SHARE: f64 = 0.58;

/// Share of a belt's throughput a bulk inserter lays its hand onto the belt at. Measured in game (2.1, hand size 12,
/// from an infinity chest): 13.75 items/s onto an express belt and 11.0 onto a fast one, either 12 / (1 / 2.31 + 12 /
/// (0.607 x belt)); two of them on one lane 20.65, on both lanes 27.5. A fast inserter (hand 3) kept its full 6.9.
pub const BULK_DROP_SHARE: f64 = 0.607;

/// Effective items/s of one inserter of [name], given hand size research, whether it picks from a belt and whether
/// it drops onto one. A bulk inserter picking from a belt also waits for its hand to fill from the items passing: one
/// swing plus [hand] items at [BULK_PICKUP_SHARE] of the belt's throughput per cycle. One dropping onto a belt lays
/// its hand down an item at a time, at [BULK_DROP_SHARE] of the belt's throughput (the Space Age stack inserter drops
/// stacks instead).
pub fn inserter_rate(g: &GameTables, name: &str, config: &RunConfiguration, from_belt: bool, to_belt: bool) -> f64 {
    let spec = g.inserter(name);
    let (normal, bulk) = crate::data::game_constants::hand_sizes(config.research.inserter_capacity);
    let hand = if spec.bulk { bulk } else { normal } as f64;
    let f = config.inserters.speed_factor;
    let mut rate = spec.base_rate * hand * if from_belt { config.inserters.belt_pickup_derate } else { 1.0 };
    if !spec.bulk || hand <= 1.0 {
        return rate * f;
    }
    let Some(belt) = g
        .try_belt_tier(&config.belt_tier)
        .map(|_| g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size).throughput)
    else {
        return rate * f;
    };
    if from_belt {
        rate = rate.min(hand / (1.0 / spec.base_rate + hand / (BULK_PICKUP_SHARE * belt)));
    }
    if to_belt && name != crate::data::game_constants::STACK_INSERTER {
        rate = rate.min(hand / (1.0 / spec.base_rate + hand / (BULK_DROP_SHARE * belt)));
    }
    rate * f
}

/// Best rate among the allowed inserters that sit at d = 1 (long-handed only serves trick options).
pub fn best_inserter_rate(g: &GameTables, config: &RunConfiguration, from_belt: bool, to_belt: bool) -> f64 {
    config
        .inserters
        .allowed
        .iter()
        .map(|i| inserter_rate(g, i, config, from_belt, to_belt))
        .fold(f64::NEG_INFINITY, f64::max)
}

/// Best rate of an inserter dropping onto a belt: it drops onto one lane, which holds half the belt (a bulk inserter
/// at hand size 12 moves more than a fast belt's lane). The router's lane check keeps the same margin.
pub fn belt_drop_rate(g: &GameTables, config: &RunConfiguration) -> f64 {
    best_inserter_rate(g, config, false, true)
        .min(g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size).throughput / 2.0 * 0.98)
}

/// Inserters [rate] needs at [per_inserter] each (at least one).
pub fn inserter_count(rate: f64, per_inserter: f64) -> i32 {
    1.max((rate / per_inserter - 1e-9).ceil() as i32)
}

/// [inserter_rate] with the loaded game's tables.
pub fn inserter_rate_now(name: &str, config: &RunConfiguration, from_belt: bool, to_belt: bool) -> f64 {
    inserter_rate(&game(), name, config, from_belt, to_belt)
}
