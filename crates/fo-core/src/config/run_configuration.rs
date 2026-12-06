//! Port of src/main/kotlin/config/RunConfiguration.kt: the job file. Read strictly (an unknown key is an error, so a
//! typo is caught); every field has the Kotlin version's default, and `validate` the same checks and messages.

use crate::config::tuning::Tuning;
use crate::data::{self, game, BeltTier, GameTables};
use crate::geom::Rect;
use crate::util::kotlin_list;
use anyhow::{bail, ensure, Result};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const DEFAULT_CATEGORIES: [&str; 6] = [
    "crafting",
    "advanced-crafting",
    "electronics",
    "crafting-with-fluid",
    "electronics-with-fluid",
    // transport-belt and a few other plates-only items are "pressing" in 2.0 data (2.1 lists such recipes under
    // several categories instead, "crafting" among them; a recipe is allowed when any of its categories is).
    "pressing",
];

/// Tricks from the plan's v2/v3 catalog that this version does not implement yet.
pub const UNIMPLEMENTED_TRICKS: [&str; 10] = ["I10", "I11", "I12", "I13", "B7", "B8", "B10", "B11", "B12", "B13"];

/// v1 tricks are on by default; later ones are off until implemented. B14: dead-end splitter pickups (an inserter
/// takes items off a splitter half that leads nowhere).
pub const DEFAULT_TRICKS: [(&str, bool); 32] = [
    ("I1", true),
    ("I2", true),
    ("I3", true),
    ("I4", true),
    ("I5", true),
    ("I6", true),
    ("I7", true),
    ("I8", true),
    ("I9", true),
    ("I10", false),
    ("I11", false),
    ("I12", false),
    ("I13", false),
    ("B1", true),
    ("B2", true),
    ("B3", true),
    ("B4", true),
    ("B5", true),
    ("B6", true),
    ("B7", false),
    ("B8", false),
    ("B10", false),
    ("B11", false),
    ("B12", false),
    ("B13", false),
    ("B9", true),
    ("F1", true),
    ("F2", true),
    ("P1", true),
    ("P2", true),
    ("H1", true),
    ("B14", true),
];

/// The default of trick [id], or none for an unknown trick.
pub fn default_trick(id: &str) -> Option<bool> {
    DEFAULT_TRICKS.iter().find(|(k, _)| *k == id).map(|(_, v)| *v)
}

/// Every trick id, in the Kotlin version's order.
pub fn trick_ids() -> impl Iterator<Item = &'static str> {
    DEFAULT_TRICKS.iter().map(|(k, _)| *k)
}

/// In [RunConfiguration::machines]: the game data's best machine for every recipe category not covered.
pub const AUTO_MACHINES: &str = "auto";

pub const RESERVED_CORNERS: [&str; 4] = ["south-east", "south-west", "north-east", "north-west"];

/// Default values of fields that are not the type's own default (serde's `default = "..."` takes a function).
mod dv {
    use indexmap::IndexMap;
    macro_rules! dflt { ($($name:ident: $t:ty = $v:expr;)*) => { $(pub fn $name() -> $t { $v })* } }
    dflt! {
        engine: String = "sa".into();
        normal: String = "normal".into();
        machine: String = "assembling-machine-3".into();
        fastest: String = "fastest".into();
        skip_recipes: Vec<String> = vec!["-turd".into(), "pyvoid".into()];
        leave: String = "leave".into();
        fluids: String = "fluids".into();
        split_output_tolerance: f64 = 0.08;
        coal: String = "coal".into();
        fast: String = "fast".into();
        one_i: i32 = 1;
        one: f64 = 1.0;
        auto: String = "auto".into();
        yes: bool = true;
        marker_tile: String = "hazard-concrete-left".into();
        weight: String = "weight".into();
        park_after: i32 = 4;
        restitch_share: f64 = 0.03;
        hard_max: f64 = 1.5;
        corridor: i32 = 4;
        link_belt_share: f64 = 0.9;
        fluid_weight: f64 = 0.75;
        steel_chest: String = "steel-chest".into();
        router: String = "router".into();
        passive_provider: String = "passive-provider-chest".into();
        two_opt: Option<i32> = Some(2);
        requester: String = "requester-chest".into();
        split_at_weight: f64 = 0.1;
        fluid_link_cost: f64 = 3.0;
        block_cost: f64 = 4.0;
        aspect_weight: f64 = 0.5;
        wire_weight: f64 = 2.0;
        block_time_share: f64 = 0.9;
        four: i32 = 4;
        quarter: f64 = 0.25;
        three: i32 = 3;
        merge_share: f64 = 0.3;
        any: String = "any".into();
        off: String = "off".into();
        quality_modules: Vec<String> = vec!["quality-module-3".into(); 4];
        east: String = "east".into();
        port: String = "port".into();
        pipes: String = "pipes".into();
        surplus_only: IndexMap<String, String> = [("heavy-oil-cracking", "heavy-oil"), ("light-oil-cracking", "light-oil")]
            .iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        half: f64 = 0.5;
        pipe: String = "pipe".into();
        pipe_to_ground: String = "pipe-to-ground".into();
        set_cover: String = "set-cover".into();
        medium_pole: String = "medium-electric-pole".into();
        lattice: String = "lattice".into();
        beacon: String = "beacon".into();
        speed_modules: Vec<String> = vec!["speed-module-3".into(); 2];
        inserters: Vec<String> = vec!["inserter".into(), "long-handed-inserter".into(), "fast-inserter".into()];
        belt_pickup_derate: f64 = 0.7;
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConfiguration {
    #[serde(default = "dv::engine")]
    pub engine: String,
    /// The game data this job uses: a file written by the exporter mod (`fo export-data`), e.g. with mods
    /// loaded. Default: the built-in recipes.json. Its machines, belts, inserters and poles become known as the job is
    /// read (see data::register).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    #[serde(default = "dv::normal")]
    pub quality: String,
    pub targets: Vec<ConfigTarget>,
    #[serde(default)]
    pub forbidden_recipes: Vec<String>,
    /// Only recipes in these categories (default: whatever the machines can craft).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_categories: Option<Vec<String>>,
    #[serde(default)]
    pub recipe_overrides: IndexMap<String, String>,
    /// Items and fluids that may enter the block without a listed source. Default: the base game's mined and pumped
    /// resources (ores, stone, coal, wood, crude oil, water, fish). An empty list means only [sources] enter, as on a
    /// space platform fed by asteroid collectors.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_resources: Option<Vec<String>>,

    #[serde(default = "dv::machine")]
    pub machine: String,
    /// Machines in preference order; the first that can craft a recipe's category makes it. Default: [machine],
    /// electric-furnace, chemical-plant, oil-refinery, centrifuge. "auto" (anywhere in the list) adds, for every
    /// recipe category no listed machine crafts, the game data's best machine for it (see [machine_tier]): electric
    /// machines and farms before burners; none with a fixed recipe or matching [skip_recipes]. For modded games.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machines: Option<Vec<String>>,
    /// Which machine "auto" picks per category: "fastest" (default) or "slowest" (the first tier of each building).
    #[serde(default = "dv::fastest")]
    pub machine_tier: String,
    /// Recipes (and, for "auto", machines) whose name contains one of these are not used unless a recipe_override
    /// names them: Pyanodon's upgrade variants ("-turd", unlocked only by its tech upgrade choices) and voiding
    /// recipes ("pyvoid"). Hidden recipes (but recycling) are never used.
    #[serde(default = "dv::skip_recipes")]
    pub skip_recipes: Vec<String>,
    /// A raw resource a recipe makes besides other products (Py's copper screening gives stone): "leave" (default)
    /// sends it out of the block as surplus and feeds what needs the resource raw, since a by-product that shares its
    /// consumers with raw supply backs up and stops the machine making it; "use" lets the planner use it.
    #[serde(default = "dv::leave")]
    pub raw_byproducts: String,
    /// By-products going into or coming out of production loops (Py's farms) also get a 0/s output that takes what
    /// their users leave (fluids through an overflow valve, when the data has one: Py's py-overflow-valve), so their
    /// machine does not stop while a loop is not running yet. Only plans with loops; items only in port mode.
    /// "fluids" (default: a valve on the pipe), "all" (items too: a belt past their users to a port of their own,
    /// which in a packed block of a factory often cannot be routed), "off".
    #[serde(default = "dv::fluids")]
    pub byproduct_overflow: String,
    /// How short a belt chain may come up, as a share of what its consumers take, when a machine puts one item onto
    /// separate belts (the game divides it by inserter speed, not as planned) before the layout is rejected
    /// (SPLIT_OUTPUT).
    #[serde(default = "dv::split_output_tolerance")]
    pub split_output_tolerance: f64,
    /// Fuel for burner machines (stone and steel furnaces).
    #[serde(default = "dv::coal")]
    pub fuel: String,
    /// Fuel fluid for machines that burn one (Py's glassworks); default: the raw fluid that holds the most energy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluid_fuel: Option<String>,
    #[serde(default = "dv::fast")]
    pub belt_tier: String,
    /// Space Age belt stacking: items stack this high on belts (1: off; up to 4 with the belt capacity research).
    /// Every inserter dropping onto a belt is then a stack inserter and the items coming in are taken as stacked, so a
    /// lane carries this many times its items; items dropped by any other inserter take a whole slot each.
    #[serde(default = "dv::one_i")]
    pub belt_stack_size: i32,
    /// Making items of a better quality (see [QualityProductionConfig]); none: everything normal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality_production: Option<QualityProductionConfig>,
    /// Gleba spoilage: where items that spoil leave what they spoil into (see [SpoilageConfig]).
    #[serde(default)]
    pub spoilage: SpoilageConfig,
    /// Second underground tier for weaving (B5): undergrounds of different tiers do not pair, so one can pass under a
    /// line the other already uses. "auto" (the next tier up, or fast under express), "none", or a tier.
    #[serde(default = "dv::auto")]
    pub weave_tier: String,
    /// Two items may share a belt, one per lane, when mostly the same machines consume both. Off by default until the
    /// inserter drop-lane facts it relies on are checked in game (verify kit v2, v13).
    #[serde(default)]
    pub lane_sharing: bool,
    #[serde(default)]
    pub inserters: InserterConfig,
    #[serde(default)]
    pub research: ResearchConfig,
    /// Recycling recipes (recyclers): off by default; see [RecyclingConfig].
    #[serde(default)]
    pub recycling: RecyclingConfig,
    /// Aquilo heating with heat pipes: off by default; see [HeatConfig].
    #[serde(default)]
    pub heat: HeatConfig,
    /// Surplus items that leave together on one belt (a sushi belt), see [MixedOutput].
    #[serde(default)]
    pub mixed_outputs: Vec<MixedOutput>,
    /// Every item that only leaves (not a target, not used inside: Py's dozens of by-products at a few hundredths per
    /// second) goes out on one mixed belt, after the [mixed_outputs] groups, instead of a port and belt each.
    #[serde(default)]
    pub byproducts_mixed: bool,
    /// Items made and used inside at low rates share one belt (a sushi belt) instead of a belt each, see
    /// [SushiConfig]. None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sushi: Option<SushiConfig>,
    /// What runs after every emit: the flow model and the game check, see [ChecksConfig]. None: neither (they run
    /// when started).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<ChecksConfig>,
    #[serde(default)]
    pub tricks: IndexMap<String, bool>,

    #[serde(rename = "box", default)]
    pub box_: BoxConfig,
    #[serde(default)]
    pub forbidden_tiles: Vec<TileRect>,
    /// Legacy CP-SAT only: forbidden macro-grid cells.
    #[serde(default)]
    pub forbidden_places: Vec<ConfigCords>,
    #[serde(default)]
    pub sources: Vec<ConfigSource>,
    /// Where products and surplus by-products leave the block (sinks.mode = port); whole edge when omitted.
    #[serde(default)]
    pub outputs: Vec<ConfigSource>,
    #[serde(default)]
    pub sinks: SinkConfig,
    #[serde(default)]
    pub fluids: FluidConfig,
    #[serde(default)]
    pub power: PowerConfig,
    /// Modules in the machines and beacons around them (see [BeaconConfig]); none for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beacons: Option<BeaconConfig>,

    #[serde(default)]
    pub search: SearchConfig,
    #[serde(default)]
    pub score: ScoreConfig,
    #[serde(default)]
    pub test_mode: bool,
    /// A job in one block whose machines a ready-made column holds (one recipe, see blocks/templates) starts with
    /// that column as its best layout; the search then looks for smaller ones only. Factories of blocks:
    /// [BlocksConfig::templates].
    #[serde(default = "dv::yes")]
    pub templates: bool,
    /// Split a big job into blocks connected by belts (see [BlocksConfig]); none keeps one block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<BlocksConfig>,
    /// Empty areas kept free of everything (to build in by hand later): a size and either a fixed top-left corner
    /// (x, y) or a box corner ("north-west", "north-east", "south-west", "south-east"; default south-east,
    /// south-west, north-east, north-west in turn). In a factory of blocks they sit east of the blocks.
    #[serde(default)]
    pub reserved: Vec<ReservedArea>,
    /// Move input and output ports one tile out, onto the ring around the box, so they are easy to spot.
    #[serde(default = "dv::yes")]
    pub ports_on_ring: bool,
    /// Floor tile marking block borders and reserved areas in the blueprint, or "none".
    #[serde(default = "dv::marker_tile")]
    pub marker_tile: String,
    /// Overrides for the tuning knobs (router, placer, search…), same layout as tuning.json, any subset, e.g.
    /// `{"route": {"p_mult": 1.1}}`. `--print-tuning` lists every knob with its value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tuning: Option<Map<String, Value>>,
    #[serde(default)]
    pub debug_renders: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigTarget {
    pub name: String,
    pub amount: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigCords {
    pub x: i64,
    pub y: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileRect {
    pub x: i32,
    pub y: i32,
    #[serde(default = "dv::one_i")]
    pub w: i32,
    #[serde(default = "dv::one_i")]
    pub h: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReservedArea {
    pub w: i32,
    pub h: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corner: Option<String>,
}

/// A raw input. Either a fixed tile ([x], [y], may lie one tile outside the box) or a segment of a box edge ([edge]
/// in north/east/south/west, tiles [from]..[to] along it; whole edge when omitted).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigSource {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    /// With x and y: the direction that points out of the port (N, E, S, W). An input's first belt may not head that
    /// way; an output's last belt must.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Legacy CP-SAT only: distance weight.
    #[serde(default = "dv::one")]
    pub force: f64,
}

impl ConfigSource {
    pub fn new(name: impl Into<String>) -> Self {
        ConfigSource { name: name.into(), edge: None, from: None, to: None, x: None, y: None, dir: None, force: 1.0 }
    }

    pub fn validate(&self) -> Result<()> {
        let name = &self.name;
        ensure!(
            self.edge.is_some() != (self.x.is_some() && self.y.is_some()),
            "Source '{}' needs either edge or x and y",
            name
        );
        if let Some(e) = &self.edge {
            ensure!(
                ["north", "east", "south", "west", "any"].contains(&e.as_str()),
                "Source '{}': unknown edge '{}'",
                name,
                e
            );
        }
        if let Some(d) = &self.dir {
            ensure!(
                self.edge.is_none() && ["N", "E", "S", "W"].contains(&d.as_str()),
                "Source '{}': dir needs x and y and one of N, E, S, W",
                name
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct InserterConfig {
    pub allowed: Vec<String>,
    pub belt_pickup_derate: f64,
    /// The speed the planner and router count every inserter at, as a share of its real one (below 1: more
    /// inserters, or faster ones, than the plan's rates need; the game runs them at full speed).
    pub speed_factor: f64,
}

impl Default for InserterConfig {
    fn default() -> Self {
        InserterConfig { allowed: dv::inserters(), belt_pickup_derate: dv::belt_pickup_derate(), speed_factor: 1.0 }
    }
}

/// Items that leave the block together on one belt (a sushi belt), each lane carrying any of them, instead of a belt
/// each: Fulgora's recyclers make a dozen products, and what the block does not use leaves this way. Only surplus
/// items no machine of the block uses go on it; each machine making some of them puts all of those on the belt with
/// one inserter (filtered to leave out its other products), and the belt ends at an output port on [edge]. Whatever
/// takes the belt must take all of it, or the machines feeding it stop.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MixedOutput {
    pub items: Vec<String>,
    #[serde(default = "dv::any")]
    pub edge: String,
}

/// A sushi belt: the items a block both makes and uses, each made at fewer than [max_rate] per second in all, share one
/// belt loop instead of a belt each (Py's logistic science: 58 of its 121 item belts carry under 0.01/s, 0.25/s
/// together). The loop passes every machine that makes some (each puts its item on it with one inserter), then every
/// machine that uses some (each takes its own with one inserter, filtered to them), and runs back into its own start:
/// what no machine took goes round again, so nothing is lost and nothing piles up at an end. Each maker's inserter
/// onto it works only while the whole loop holds fewer than a few of its item (a belt of the loop reads all of it,
/// wired to them; enough for a lap of its users at twice their rate): no item can fill the loop and shut the others
/// out, and a maker stops while its item goes round unused. Not on it: targets, fluids, what comes in from outside or
/// leaves (a by-product's surplus too), mixed outputs, the carriers of rings (barrels that go round), catalysts, what
/// spoils or is recycled, and a second such item of one machine (its inserter has one gate).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SushiConfig {
    /// Items/s: an item goes on the sushi belt when its machines make fewer than this many in all.
    pub max_rate: f64,
}

/// The help levels a check runs at, from the most help to none (fo_check::Level).
pub const HELP_LEVELS: [&str; 10] = ["L5", "L4", "L3s", "L2s", "L3", "L2", "L1", "L1c", "L1s", "L0"];

/// The checks after every emit (the job queue and `fo run` add their phases): the flow model (phase sim, minutes) and
/// the game check (phase check, hours; only where the game is installed: FACTORIO, FACTORIO_USER_DIR), both at one help
/// level. With [history_s] each records, every that many game seconds, the crafts so far by recipe and what each output
/// took so far (<phase>/history.json, drawn by the browser UI).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ChecksConfig {
    /// The flow model after emit.
    pub sim: bool,
    /// The game check after emit (said and left out where no game is found).
    pub game: bool,
    /// Their help level (L5 to L0, see fo_check::Level); also the level of either started without one.
    pub level: String,
    /// Game seconds between history samples; 0: no history.
    pub history_s: f64,
}

impl Default for ChecksConfig {
    fn default() -> Self {
        ChecksConfig { sim: true, game: false, level: "L0".into(), history_s: 0.0 }
    }
}

/// Aquilo heating. With mode "pipes" every entity that freezes (everything but chests and, unless [poles], electric
/// poles) must share an edge with a heat pipe, and every heat pipe must join the heat port on [edge] (one tile
/// outside the box, like an item port) through other heat pipes. Heat pipes are laid after routing on free tiles;
/// where belts wall an area off, the layout is routed again with room kept around what stayed cold. Heat comes in
/// through the ports (at most [ports], listed in the run's notes).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct HeatConfig {
    pub mode: String,
    pub edge: String,
    pub poles: bool,
    /// Most heat ports (each a heat pipe on the ring where you bring heat in): more reach areas belts wall off.
    pub ports: i32,
    /// Rows of heat pipe across the box every this many rows (none: none), laid before placement as on Aquilo:
    /// machines stay off them, belts pass under them, and everything else branches off them, so belts wall off less.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lattice: Option<i32>,
}

impl Default for HeatConfig {
    fn default() -> Self {
        HeatConfig { mode: dv::off(), edge: dv::any(), poles: false, ports: 4, lattice: None }
    }
}

/// Recyclers. "off" (default): the planner never recycles. "void": only items in [void_items] are recycled, into a
/// quarter of themselves (a recycler fed its own output destroys the item), and they may not leave the block: what
/// is left over of them is destroyed instead. "full": every recycling recipe (scrap on Fulgora, taking items back
/// apart into a quarter of their ingredients) plus the voiding of [void_items]. Nothing else is ever destroyed, so a
/// surplus not listed still leaves through an output port. The recycler joins the job's machines when needed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RecyclingConfig {
    pub mode: String,
    pub void_items: Vec<String>,
}

impl Default for RecyclingConfig {
    fn default() -> Self {
        RecyclingConfig { mode: dv::off(), void_items: vec![] }
    }
}

/// Research that changes rates. Inserter capacity 0..7 sets hand sizes (normal 1-3, bulk 2-12).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields, default)]
pub struct ResearchConfig {
    pub inserter_capacity: i32,
    /// Extra productivity per recipe from research (e.g. {"steel-plate": 0.2}), on top of the machine's own.
    pub productivity: IndexMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BoxConfig {
    pub aspect: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed_width: Option<i32>,
    /// A fixed box height; the search then looks for the narrowest width (blocks fitted to a factory row).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed_height: Option<i32>,
    /// Box size the search tries first, as the side of a square of the box's area (the side itself for square
    /// boxes). Default: max_size when set, else twice the estimate from machine area.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_size: Option<i32>,
    /// Largest box size the search tries; it keeps trying new seeds there instead of growing past it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_size: Option<i32>,
}

impl Default for BoxConfig {
    fn default() -> Self {
        BoxConfig { aspect: 1.0, fixed_width: None, fixed_height: None, start_size: None, max_size: None }
    }
}

/// A factory made of several blocks: the plan is split into blocks of at most [max_machines] machines (by a cost on
/// the ports and belts between them), the blocks are floorplanned in any arrangement, each is generated on its own
/// with its ports facing what it trades with, and the belts and pipes between them are routed through corridors.
/// Jobs with fewer machines stay one block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlocksConfig {
    /// Target block size. With [size_by] "weight" (default) a target, not a cap: machines count by how hard they are
    /// to connect (inserters and pipe connections; a furnace with one in and one out counts least), a block aims at
    /// max_machines average machines of the plan, may grow past that at a price ([overflow_cost]) and never past
    /// [hard_max] times it. With "machines", at most max_machines machines, whatever they are.
    pub max_machines: i32,
    #[serde(default = "dv::weight")]
    pub size_by: String,
    /// Blocks searched side by side, each on its share of search.threads (default half the threads, at least 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<i32>,
    /// A block is parked after this many turns without a smaller or better layout (it keeps a fifth of its share).
    #[serde(default = "dv::park_after")]
    pub park_after: i32,
    /// Stitch a new preview once the blocks' total area has dropped by this share since the last one. The Rust
    /// version never stitches by itself (the stitch runs on command), so this only marks the preview as stale.
    #[serde(default = "dv::restitch_share")]
    pub restitch_share: f64,
    /// Price of a block over its target: this many ports for 20 % over, growing with the square.
    #[serde(default = "dv::one")]
    pub overflow_cost: f64,
    /// No block weighs more than this times the target (size_by weight).
    #[serde(default = "dv::hard_max")]
    pub hard_max: f64,
    /// Items to prefer cutting at (e.g. plates), on top of the split that minimises traffic between blocks.
    #[serde(default)]
    pub split_at: Vec<String>,
    /// Corridor width between blocks in tiles (it widens by itself if the belts between blocks do not fit).
    #[serde(default = "dv::corridor")]
    pub corridor: i32,
    /// Ignored: blocks are floorplanned in any arrangement now (kept so old job files load).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<i32>,
    /// A link between two blocks above this share of a belt is split over several belts.
    #[serde(default = "dv::link_belt_share")]
    pub link_belt_share: f64,
    /// With [size_by] "weight": a machine also weighs this much per belt's worth of items it takes or makes, so
    /// blocks of machines that fill belts (foundries, beaconed assemblers) come out smaller.
    #[serde(default)]
    pub belt_weight: f64,
    /// With [size_by] "weight": what each fluid a machine takes or makes weighs (an item weighs half an inserter's
    /// worth). Pipes take more room than belts, so a higher value makes blocks of many fluid machines smaller.
    #[serde(default = "dv::fluid_weight")]
    pub fluid_weight: f64,
    /// Small by-products end in a chest just outside their block instead of running to the factory's edge: every
    /// item (not a fluid, never a target) the whole factory makes less than this many of per second, its 0/s
    /// overflows among them, leaves its block's port into an inserter and a [local_sink_chest]. None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_sinks: Option<f64>,
    #[serde(default = "dv::steel_chest")]
    pub local_sink_chest: String,
    /// Small items between blocks go by logistic robots: every link of an item (not a fluid) between two blocks
    /// carrying less than this many per second ends at its sending block's port in an inserter and a
    /// [bot_provider_chest], and starts at its receiving block's port at a [bot_requester_chest] (asking for ten
    /// minutes' worth) and an inserter, with no belt through the corridors. None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_links: Option<f64>,
    /// How the stitch finds corridors wide enough (docs/STITCH_REWRITE.md): "router" routes every belt and pipe on
    /// the fine grid and widens where that fails; "global" first routes the links on a coarse grid of corridor
    /// capacities and widens where demand exceeds them, then routes finely once.
    #[serde(default = "dv::router")]
    pub stitch: String,
    #[serde(default = "dv::passive_provider")]
    pub bot_provider_chest: String,
    /// Slots a robot link's provider chest may fill (its inventory bar; none: all).
    #[serde(default = "dv::two_opt", skip_serializing_if = "Option::is_none")]
    pub bot_provider_slots: Option<i32>,
    /// With [bot_links] and [local_sinks]: a machine's inserter toward its block's overflow chest works only once the
    /// robot network holds more than this many stacks of the item. None: off.
    #[serde(default = "dv::two_opt", skip_serializing_if = "Option::is_none")]
    pub overflow_after_stacks: Option<i32>,
    /// With [bot_links]: a machine's inserter toward its provider chest works only while the robot network holds at
    /// most this many stacks of the item, where the machine also feeds a user itself. None: off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_until_stacks: Option<i32>,
    #[serde(default = "dv::requester")]
    pub bot_requester_chest: String,
    /// Weight of [split_at] items' links when deciding which machines share a block (1 = like any other item).
    #[serde(default = "dv::split_at_weight")]
    pub split_at_weight: f64,
    /// Price of a belt between blocks when splitting (a port on each block and a belt through the corridors).
    #[serde(default = "dv::one")]
    pub link_cost: f64,
    /// Price of a block's port on a fluid's pipe tree between blocks (pipes take more corridor than belts).
    #[serde(default = "dv::fluid_link_cost")]
    pub fluid_link_cost: f64,
    /// Price of one more block, in links: fewer, fuller blocks unless splitting saves more links than this.
    #[serde(default = "dv::block_cost")]
    pub block_cost: f64,
    /// Floorplan: how much a factory off the job's box aspect costs (area x weight x (ratio - 1)^2).
    #[serde(default = "dv::aspect_weight")]
    pub aspect_weight: f64,
    /// Floorplan: price of one tile of belt between blocks, in tiles of factory area.
    #[serde(default = "dv::wire_weight")]
    pub wire_weight: f64,
    /// Share of the time budget spent generating blocks; the rest is left for stitching them together.
    #[serde(default = "dv::block_time_share")]
    pub block_time_share: f64,
    /// What one block (or the factory edge) sends to several blocks may pass through them in a chain. Off by default.
    #[serde(default)]
    pub pass_through: bool,
    /// Two items going between the same two blocks, each fitting a lane, share one belt (one item per lane).
    #[serde(default = "dv::yes")]
    pub lane_pairs: bool,
    /// Whether the blocks' pole networks must be wired to each other.
    #[serde(default)]
    pub wire_blocks: bool,
    /// With search.stop_after: seconds blocks keep refining after each has a first layout, before the stitch (60).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refine_s: Option<f64>,
    /// Floorplan: blocks may be turned in quarter turns (their ports turn with them).
    #[serde(default = "dv::yes")]
    pub rotate: bool,
    /// Seconds spent compacting the stitched factory. Default: the time left for stitching by [block_time_share] and
    /// what the block search left unused of its share, at least half a minute (fo_run::phases::stitch::compact_time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_s: Option<f64>,
    /// Each block is also searched at its aspect times each of these (e.g. [0.6, 1.7]), and the floorplan picks
    /// among all its shapes (and their turns).
    #[serde(default)]
    pub shape_variants: Vec<f64>,
    /// Search time a shape variant gets at the same share as its block; then it is parked. None: no cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape_variant_s: Option<f64>,
    /// Ready-made layouts for simple blocks, offered to the floorplan next to the searched layouts.
    #[serde(default = "dv::yes")]
    pub templates: bool,
    /// Recipes with up to this many ingredients (1 to 4) that a machine column can hold are kept in blocks of their
    /// own, so that those blocks get a column.
    #[serde(default = "dv::four")]
    pub template_ingredients: i32,
    /// ...and with at least this many machines.
    #[serde(default = "dv::four")]
    pub template_min_machines: i32,
    /// Columns side by side the split sizes such a recipe's blocks for (1 or 2).
    #[serde(default = "dv::one_i")]
    pub template_columns: i32,
    /// Links of one item leaving a block on one side for other blocks share one output port.
    #[serde(default)]
    pub shared_outputs: bool,
    /// Search share of a block that has a template.
    #[serde(default = "dv::quarter")]
    pub template_share: f64,
    /// Floorplans tried when stitching (each from another seed); the smallest valid factory wins.
    #[serde(default = "dv::three")]
    pub floorplan_tries: i32,
    /// Remove rows and columns that only straight belts and pipes cross from the stitched factory.
    #[serde(default = "dv::yes")]
    pub compact: bool,
    /// After the first factory: search blocks again at the shapes a floorplan of their real areas asks for.
    #[serde(default)]
    pub repack: bool,
    #[serde(default = "dv::quarter")]
    pub repack_share: f64,
    /// Then: merge two neighbouring blocks into one and keep it if the factory gets smaller.
    #[serde(default)]
    pub merge: bool,
    #[serde(default = "dv::merge_share")]
    pub merge_share: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge_max_machines: Option<i32>,
}

impl BlocksConfig {
    /// Every default but [max_machines].
    pub fn new(max_machines: i32) -> Self {
        serde_json::from_value(serde_json::json!({ "max_machines": max_machines })).expect("blocks defaults")
    }
}

/// Gleba spoilage. "off" (default): spoilage is not modelled. "drain": what spoils on a belt rides to its end, where
/// a filter inserter takes it into a [chest].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SpoilageConfig {
    pub mode: String,
    pub chest: String,
}

impl Default for SpoilageConfig {
    fn default() -> Self {
        SpoilageConfig { mode: dv::off(), chest: dv::steel_chest() }
    }
}

/// Quality production: targets may name a quality ("iron-gear-wheel@legendary"). See plan/quality.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct QualityProductionConfig {
    pub modules: Vec<String>,
    pub recycle: bool,
    pub recycler_modules: Vec<String>,
    pub module_quality: String,
    pub leftovers: String,
}

impl Default for QualityProductionConfig {
    fn default() -> Self {
        QualityProductionConfig {
            modules: dv::quality_modules(),
            recycle: true,
            recycler_modules: dv::quality_modules(),
            module_quality: dv::normal(),
            leftovers: dv::east(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SinkConfig {
    /// "port": products leave on a belt (or pipe) at the box edge; "chest": an inserter into a chest per producer.
    pub mode: String,
    pub chest: String,
    /// Surplus items destroyed inside the factory instead of leaving it ("*": every item), in the game's own void
    /// building for items (Py's burner). Only data with such recipes.
    pub burn: Vec<String>,
}

impl Default for SinkConfig {
    fn default() -> Self {
        SinkConfig { mode: dv::port(), chest: dv::steel_chest(), burn: vec![] }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FluidConfig {
    /// "pipes": route pipes from fluid ports and producers; "infinity-pipe": an infinity pipe on every used
    /// connection (quick tests); "manual": leave the connection tiles free.
    pub mode: String,
    /// Recipes that should only use what is left over of a fluid (recipe -> fluid): a storage tank on that fluid's
    /// pipes and a red wire make them work only while the tank is more than [surplus_level] full. By default the two
    /// cracking recipes. `{}` turns it off.
    pub surplus_only: IndexMap<String, String>,
    pub surplus_level: f64,
    /// The pipe and pipe-to-ground the blueprint builds (routing plans with the base game's reach either way).
    pub pipe: String,
    pub pipe_to_ground: String,
}

impl Default for FluidConfig {
    fn default() -> Self {
        FluidConfig {
            mode: dv::pipes(),
            surplus_only: dv::surplus_only(),
            surplus_level: dv::half(),
            pipe: dv::pipe(),
            pipe_to_ground: dv::pipe_to_ground(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PowerConfig {
    pub mode: String,
    pub pole: String,
    pub allow_outside_ring: bool,
}

impl Default for PowerConfig {
    fn default() -> Self {
        PowerConfig { mode: dv::set_cover(), pole: dv::medium_pole(), allow_outside_ring: true }
    }
}

/// Modules and beacons, placed like electricity poles. Every machine that takes modules gets [machine_modules] in
/// its own slots, and machines of [recipes] (all that take beacon effects when none) are planned with [per_machine]
/// beacons of [modules] each. "lattice": rows of beacon spots kept free before placement, every [pitch] tiles;
/// "set-cover": placed after routing only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BeaconConfig {
    pub mode: String,
    pub beacon: String,
    pub modules: Vec<String>,
    pub per_machine: i32,
    /// Quality of the beacons: a better one passes on more (distribution effectivity +0.2 a level).
    pub quality: String,
    /// Quality of every module, in machines and beacons: a better one has larger bonuses, the same penalties.
    pub module_quality: String,
    pub machine_modules: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_module: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recipes: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pitch: Option<i32>,
}

impl Default for BeaconConfig {
    fn default() -> Self {
        BeaconConfig {
            mode: dv::lattice(),
            beacon: dv::beacon(),
            modules: dv::speed_modules(),
            per_machine: 2,
            quality: dv::normal(),
            module_quality: dv::normal(),
            machine_modules: vec![],
            fallback_module: None,
            recipes: None,
            pitch: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SearchConfig {
    pub time_budget_s: f64,
    pub seeds_per_size: i32,
    pub threads: i32,
    pub seed: i64,
    /// Print a line for every finished trial (how close it came and where), not just one per box size.
    pub verbose: bool,
    /// Stop after this many valid layouts (a block's improvements, or a factory's saves) instead of using the whole
    /// budget; 0: the budget.
    pub stop_after: i32,
}

impl Default for SearchConfig {
    fn default() -> Self {
        SearchConfig { time_budget_s: 300.0, seeds_per_size: 3, threads: 4, seed: 12345, verbose: true, stop_after: 0 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ScoreConfig {
    pub belt: f64,
    pub underground: f64,
    pub inserter: f64,
}

impl Default for ScoreConfig {
    fn default() -> Self {
        ScoreConfig { belt: 0.3, underground: 1.0, inserter: 0.2 }
    }
}

const QUALITY_LEFTOVERS: [&str; 5] = ["north", "east", "south", "west", "any"];

impl RunConfiguration {
    /// A job for [targets] with every default (tests and the UI's "new job").
    pub fn new(targets: Vec<ConfigTarget>) -> Self {
        serde_json::from_value(serde_json::json!({ "targets": targets })).expect("job defaults")
    }

    /// Whether trick [id] is on. Panics on an unknown trick id (a bug: ids come from code, and job files are
    /// checked by [validate]).
    pub fn trick(&self, id: &str) -> bool {
        self.tricks.get(id).copied().or_else(|| default_trick(id)).unwrap_or_else(|| panic!("Unknown trick '{}'", id))
    }

    /// Quality of every module the job places.
    pub fn module_quality(&self) -> &str {
        if let Some(q) = &self.quality_production {
            return &q.module_quality;
        }
        self.beacons.as_ref().map(|b| b.module_quality.as_str()).unwrap_or("normal")
    }

    /// The underground tier used for weaving, or none when weaving is off.
    pub fn weave(&self) -> Option<BeltTier> {
        self.weave_in(&game())
    }

    pub fn weave_in(&self, g: &GameTables) -> Option<BeltTier> {
        if !self.trick("B5") || self.weave_tier == "none" {
            return None;
        }
        let key = if self.weave_tier == "auto" {
            match self.belt_tier.as_str() {
                "basic" => "fast",
                "fast" => "express",
                "express" => "fast",
                _ => "express",
            }
        } else {
            self.weave_tier.as_str()
        };
        let t = g.belt_tier(key).key.clone();
        Some(g.belt_tier_stacked(&t, self.belt_stack_size))
    }

    /// Where the reserved areas lie in a [w] x [h] box.
    pub fn reserved_rects(&self, w: i32, h: i32) -> Vec<Rect> {
        self.reserved
            .iter()
            .enumerate()
            .map(|(i, r)| match (r.x, r.y) {
                (Some(x), Some(y)) => Rect::new(x, y, r.w, r.h),
                _ => match r.corner.as_deref().unwrap_or(RESERVED_CORNERS[i % 4]) {
                    "north-west" => Rect::new(0, 0, r.w, r.h),
                    "north-east" => Rect::new(w - r.w, 0, r.w, r.h),
                    "south-west" => Rect::new(0, h - r.h, r.w, r.h),
                    _ => Rect::new(w - r.w, h - r.h, r.w, r.h),
                },
            })
            .collect()
    }

    /// This job's tuning: [base] with the job's overrides merged over it.
    pub fn tuning_over(&self, base: &Tuning) -> Result<Tuning> {
        base.with_overrides(self.tuning.as_ref())
    }

    /// The checks the Kotlin version made when a job was read, in the same order and with the same messages.
    pub fn validate(&self) -> Result<()> {
        let g = game();
        // The CP-SAT engine was removed in v2; it lives on in github.com/SeezoCode/factorio_optimizer.
        ensure!(
            self.engine == "sa",
            "engine must be 'sa' (the CP-SAT engine is in github.com/SeezoCode/factorio_optimizer), got '{}'",
            self.engine
        );
        let unknown: Vec<&String> = self.tricks.keys().filter(|k| default_trick(k).is_none()).collect();
        ensure!(unknown.is_empty(), "Unknown tricks: {}", kotlin_list(unknown));
        let not_yet: Vec<&String> = self
            .tricks
            .iter()
            .filter(|(k, v)| **v && UNIMPLEMENTED_TRICKS.contains(&k.as_str()))
            .map(|(k, _)| k)
            .collect();
        ensure!(not_yet.is_empty(), "Tricks {} are planned for v2/v3 and not implemented yet", kotlin_list(not_yet));
        belt_tier_known(&g, &self.belt_tier)?;
        let machines = self.machines.clone().unwrap_or_else(|| vec![self.machine.clone()]);
        for m in machines.iter().filter(|m| m.as_str() != AUTO_MACHINES) {
            ensure!(
                g.supported_machines.contains(m),
                "Unknown or unsupported machine '{}' (supported: {})",
                m,
                kotlin_list(&g.supported_machines)
            );
        }
        if self.weave_tier != "auto" && self.weave_tier != "none" {
            ensure!(self.weave_tier != self.belt_tier, "weave_tier must differ from belt_tier");
            belt_tier_known(&g, &self.weave_tier)?;
        }
        for i in &self.inserters.allowed {
            ensure!(g.is_inserter(i), "Unknown inserter '{}' (known: {})", i, kotlin_list(g.inserters.keys()));
        }
        ensure!((0..=7).contains(&self.research.inserter_capacity), "research.inserter_capacity must be 0..7");
        ensure!(
            ["off", "void", "full"].contains(&self.recycling.mode.as_str()),
            "recycling.mode must be 'off', 'void' or 'full'"
        );
        ensure!(["off", "pipes"].contains(&self.heat.mode.as_str()), "heat.mode must be 'off' or 'pipes'");
        ensure!(
            ["any", "north", "east", "south", "west"].contains(&self.heat.edge.as_str()),
            "heat.edge must be north, east, south, west or any"
        );
        if let Some(l) = self.heat.lattice {
            ensure!(l >= 4, "heat.lattice must be at least 4");
        }
        let mut seen: IndexMap<&str, i32> = IndexMap::new();
        for it in self.mixed_outputs.iter().flat_map(|m| m.items.iter()) {
            *seen.entry(it.as_str()).or_insert(0) += 1;
        }
        let twice: Vec<&str> = seen.iter().filter(|(_, n)| **n > 1).map(|(k, _)| *k).collect();
        ensure!(twice.is_empty(), "items in more than one mixed output: {}", kotlin_list(twice));
        if let Some(s) = &self.sushi {
            ensure!(s.max_rate.is_finite() && s.max_rate > 0.0, "sushi.max_rate must be above 0");
        }
        if let Some(c) = &self.checks {
            ensure!(c.history_s.is_finite() && c.history_s >= 0.0, "checks.history_s must be 0 or more");
            ensure!(
                HELP_LEVELS.contains(&c.level.as_str()),
                "checks.level must be a help level ({}), not {}",
                HELP_LEVELS.join(", "),
                c.level
            );
        }
        ensure!(!self.inserters.allowed.is_empty(), "inserters.allowed is empty");
        ensure!(
            (1..=data::MAX_BELT_STACK).contains(&self.belt_stack_size),
            "belt_stack_size must be 1..{}",
            data::MAX_BELT_STACK
        );
        ensure!(["off", "drain"].contains(&self.spoilage.mode.as_str()), "spoilage.mode must be 'off' or 'drain'");
        if let Some(qp) = &self.quality_production {
            ensure!(QUALITY_LEFTOVERS.contains(&qp.leftovers.as_str()), "quality_production.leftovers must be an edge");
        }
        let mut qualities = vec![self.quality.as_str()];
        if let Some(b) = &self.beacons {
            qualities.push(&b.quality);
            qualities.push(&b.module_quality);
        }
        if let Some(qp) = &self.quality_production {
            qualities.push(&qp.module_quality);
        }
        for q in qualities {
            ensure!(data::QUALITIES.contains(&q), "Unknown quality '{}' (known: {})", q, kotlin_list(data::QUALITIES));
        }
        ensure!(data::is_chest(&self.spoilage.chest), "Unknown chest '{}'", self.spoilage.chest);
        ensure!(
            g.is_pole(&self.power.pole),
            "Unknown pole '{}' (known: {})",
            self.power.pole,
            kotlin_list(g.poles.keys())
        );
        if let Some(s) = self.box_.start_size {
            ensure!(s >= 3, "box.start_size must be at least 3");
        }
        if let Some(s) = self.box_.max_size {
            ensure!(s >= 3, "box.max_size must be at least 3");
        }
        if let (Some(a), Some(b)) = (self.box_.start_size, self.box_.max_size) {
            ensure!(a <= b, "box.start_size must not exceed box.max_size");
        }
        ensure!(["port", "chest"].contains(&self.sinks.mode.as_str()), "sinks.mode must be 'port' or 'chest'");
        ensure!(data::is_chest(&self.sinks.chest), "Unknown chest '{}'", self.sinks.chest);
        ensure!(
            ["pipes", "infinity-pipe", "manual"].contains(&self.fluids.mode.as_str()),
            "fluids.mode must be 'pipes', 'infinity-pipe' or 'manual'"
        );
        ensure!(
            ["set-cover", "lattice", "none"].contains(&self.power.mode.as_str()),
            "power.mode must be 'set-cover', 'lattice' or 'none'"
        );
        if let Some(b) = &self.beacons {
            ensure!(
                ["lattice", "set-cover"].contains(&b.mode.as_str()),
                "beacons.mode must be 'lattice' or 'set-cover'"
            );
            ensure!((0..=16).contains(&b.per_machine), "beacons.per_machine must be 0..16");
            ensure!(b.pitch.is_none_or(|p| p >= 6), "beacons.pitch must be at least 6");
        }
        for s in self.sources.iter().chain(self.outputs.iter()) {
            s.validate()?;
        }
        // Unknown or mistyped tuning keys fail here, not mid-run.
        Tuning::default().with_overrides(self.tuning.as_ref())?;
        for r in &self.reserved {
            ensure!(r.w >= 1 && r.h >= 1, "reserved areas need w and h of at least 1");
            ensure!(r.x.is_none() == r.y.is_none(), "a reserved area needs both x and y, or neither");
            if let Some(c) = &r.corner {
                ensure!(
                    RESERVED_CORNERS.contains(&c.as_str()) && r.x.is_none(),
                    "reserved corner must be one of {} (and no x, y)",
                    kotlin_list(RESERVED_CORNERS)
                );
            }
        }
        ensure!(
            self.marker_tile == "none" || data::MARKER_TILES.contains(&self.marker_tile.as_str()),
            "marker_tile must be \"none\" or one of {}",
            kotlin_list(data::MARKER_TILES)
        );
        if let Some(b) = &self.blocks {
            ensure!(b.max_machines >= 2, "blocks.max_machines must be at least 2");
            ensure!(
                ["weight", "machines"].contains(&b.size_by.as_str()),
                "blocks.size_by must be 'weight' or 'machines'"
            );
            ensure!(b.lanes.is_none_or(|l| l >= 1), "blocks.lanes must be at least 1");
            ensure!(
                b.park_after >= 1 && b.restitch_share >= 0.0,
                "blocks.park_after must be at least 1, restitch_share not negative"
            );
            ensure!(
                b.overflow_cost >= 0.0 && b.hard_max >= 1.0,
                "blocks.overflow_cost must not be negative, hard_max at least 1"
            );
            ensure!(b.corridor >= 2, "blocks.corridor must be at least 2");
            ensure!(
                b.link_cost > 0.0 && b.fluid_link_cost > 0.0 && b.block_cost >= 0.0,
                "blocks.link_cost and fluid_link_cost must be positive, block_cost not negative"
            );
            ensure!(
                b.aspect_weight >= 0.0 && b.wire_weight >= 0.0,
                "blocks.aspect_weight and wire_weight must not be negative"
            );
            ensure!(b.link_belt_share > 0.0 && b.link_belt_share <= 1.0, "blocks.link_belt_share must be in (0, 1]");
            ensure!(b.split_at_weight >= 0.0, "blocks.split_at_weight must not be negative");
            ensure!(b.block_time_share > 0.0 && b.block_time_share <= 1.0, "blocks.block_time_share must be in (0, 1]");
            ensure!(
                (0.0..=0.9).contains(&b.repack_share)
                    && (0.0..=0.9).contains(&b.merge_share)
                    && b.repack_share + b.merge_share < 0.95,
                "blocks.repack_share and merge_share must leave time for the blocks"
            );
        }
        Ok(())
    }

    /// Reads a job: strictly, then (a job on exported, modded data knows that data's machines before it is checked)
    /// loads its game data, then checks it.
    pub fn parse(text: &str) -> Result<RunConfiguration> {
        let c: RunConfiguration = crate::util::json::read(text)?;
        if let Some(d) = &c.data {
            data::load_root_data(d)?;
        }
        c.validate()?;
        Ok(c)
    }

    pub fn load(name: &str) -> Result<RunConfiguration> {
        RunConfiguration::parse(&data::read_resource_or_file(name)?)
    }

    pub fn to_json(&self) -> String {
        crate::util::json::pretty(self)
    }
}

fn belt_tier_known(g: &GameTables, key: &str) -> Result<()> {
    if g.try_belt_tier(key).is_none() {
        bail!("Unknown belt tier '{}' (known: {})", key, kotlin_list(g.belt_tiers.keys()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_and_defaults() {
        let c: RunConfiguration = serde_json::from_str(r#"{"targets": [{"name": "a", "amount": 1}]}"#).unwrap();
        assert_eq!(c.engine, "sa");
        assert_eq!(c.fluids.surplus_only.len(), 2);
        assert!(c.trick("B14"));
        assert!(!c.trick("B7"));
        assert!(serde_json::from_str::<RunConfiguration>(r#"{"targets": [], "tpyo": 1}"#).is_err());
        assert!(serde_json::from_str::<RunConfiguration>(r#"{}"#).is_err());
        assert!(serde_json::from_str::<RunConfiguration>(r#"{"targets": [], "box": {"aspct": 1}}"#).is_err());
        let b = BlocksConfig::new(12);
        assert_eq!(b.bot_provider_slots, Some(2));
        assert_eq!(b.stitch, "router");
        assert_eq!(trick_ids().count(), 32);
    }

    #[test]
    fn the_checks_section() {
        let c: RunConfiguration =
            serde_json::from_str(r#"{"targets": [{"name": "a", "amount": 1}], "checks": {"history_s": 60}}"#).unwrap();
        assert_eq!(c.checks, Some(ChecksConfig { sim: true, game: false, level: "L0".into(), history_s: 60.0 }));
        c.validate().unwrap();
        let bad = |j: &str| serde_json::from_str::<RunConfiguration>(j).map_or(true, |c| c.validate().is_err());
        assert!(bad(r#"{"targets": [{"name": "a", "amount": 1}], "checks": {"level": "L9"}}"#));
        assert!(bad(r#"{"targets": [{"name": "a", "amount": 1}], "checks": {"history_s": -1}}"#));
        assert!(bad(r#"{"targets": [{"name": "a", "amount": 1}], "checks": {"sims": true}}"#));
        // (Without the section none is written back.)
        let c: RunConfiguration = serde_json::from_str(r#"{"targets": [{"name": "a", "amount": 1}]}"#).unwrap();
        assert!(!serde_json::to_string(&c).unwrap().contains("checks"));
    }
}
