//! What the validator expects of a layout ([ValidationSpec]) and what it reports ([ValidationError]); port of the
//! top of src/main/kotlin/validate/Validator.kt.

use crate::data::game_constants as gc;
use crate::data::RootData;
use crate::geom::Tile;
use crate::plan::BeaconSpec;
use indexmap::{IndexMap, IndexSet};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ErrorType {
    Overlap,
    OutOfBounds,
    UnknownRecipe,
    Contamination,
    ShapeChanged,
    Unsupported,
    Circuit,
    UgUnpaired,
    Unreachable,
    Starved,
    MissingInput,
    MissingSink,
    InserterBadPickup,
    InserterBadDrop,
    InserterWrongItem,
    InserterRate,
    BeltOverCapacity,
    LaneBlocked,
    Unpowered,
    PolesDisconnected,
    WireTooLong,
    FluidMissing,
    FluidBlocked,
    FluidMix,
    FluidStuck,
    FluidLeak,
    OutputMissing,
    BeaconShort,
    Cold,
    HeatDisconnected,
    SpoilageStuck,
    SpoilageClogs,
    SplitOutput,
    /// Machines that give back what they take, wired so that their returns can get stuck for good (see the deadlock
    /// check).
    Deadlock,
}

impl ErrorType {
    pub const ALL: [ErrorType; 34] = [
        ErrorType::Overlap,
        ErrorType::OutOfBounds,
        ErrorType::UnknownRecipe,
        ErrorType::Contamination,
        ErrorType::ShapeChanged,
        ErrorType::Unsupported,
        ErrorType::Circuit,
        ErrorType::UgUnpaired,
        ErrorType::Unreachable,
        ErrorType::Starved,
        ErrorType::MissingInput,
        ErrorType::MissingSink,
        ErrorType::InserterBadPickup,
        ErrorType::InserterBadDrop,
        ErrorType::InserterWrongItem,
        ErrorType::InserterRate,
        ErrorType::BeltOverCapacity,
        ErrorType::LaneBlocked,
        ErrorType::Unpowered,
        ErrorType::PolesDisconnected,
        ErrorType::WireTooLong,
        ErrorType::FluidMissing,
        ErrorType::FluidBlocked,
        ErrorType::FluidMix,
        ErrorType::FluidStuck,
        ErrorType::FluidLeak,
        ErrorType::OutputMissing,
        ErrorType::BeaconShort,
        ErrorType::Cold,
        ErrorType::HeatDisconnected,
        ErrorType::SpoilageStuck,
        ErrorType::SpoilageClogs,
        ErrorType::SplitOutput,
        ErrorType::Deadlock,
    ];

    /// The Kotlin version's name (OVERLAP, OUT_OF_BOUNDS, ...).
    pub fn name(self) -> &'static str {
        match self {
            ErrorType::Overlap => "OVERLAP",
            ErrorType::OutOfBounds => "OUT_OF_BOUNDS",
            ErrorType::UnknownRecipe => "UNKNOWN_RECIPE",
            ErrorType::Contamination => "CONTAMINATION",
            ErrorType::ShapeChanged => "SHAPE_CHANGED",
            ErrorType::Unsupported => "UNSUPPORTED",
            ErrorType::Circuit => "CIRCUIT",
            ErrorType::UgUnpaired => "UG_UNPAIRED",
            ErrorType::Unreachable => "UNREACHABLE",
            ErrorType::Starved => "STARVED",
            ErrorType::MissingInput => "MISSING_INPUT",
            ErrorType::MissingSink => "MISSING_SINK",
            ErrorType::InserterBadPickup => "INSERTER_BAD_PICKUP",
            ErrorType::InserterBadDrop => "INSERTER_BAD_DROP",
            ErrorType::InserterWrongItem => "INSERTER_WRONG_ITEM",
            ErrorType::InserterRate => "INSERTER_RATE",
            ErrorType::BeltOverCapacity => "BELT_OVER_CAPACITY",
            ErrorType::LaneBlocked => "LANE_BLOCKED",
            ErrorType::Unpowered => "UNPOWERED",
            ErrorType::PolesDisconnected => "POLES_DISCONNECTED",
            ErrorType::WireTooLong => "WIRE_TOO_LONG",
            ErrorType::FluidMissing => "FLUID_MISSING",
            ErrorType::FluidBlocked => "FLUID_BLOCKED",
            ErrorType::FluidMix => "FLUID_MIX",
            ErrorType::FluidStuck => "FLUID_STUCK",
            ErrorType::FluidLeak => "FLUID_LEAK",
            ErrorType::OutputMissing => "OUTPUT_MISSING",
            ErrorType::BeaconShort => "BEACON_SHORT",
            ErrorType::Cold => "COLD",
            ErrorType::HeatDisconnected => "HEAT_DISCONNECTED",
            ErrorType::SpoilageStuck => "SPOILAGE_STUCK",
            ErrorType::SpoilageClogs => "SPOILAGE_CLOGS",
            ErrorType::SplitOutput => "SPLIT_OUTPUT",
            ErrorType::Deadlock => "DEADLOCK",
        }
    }

    pub fn from_name(s: &str) -> Option<ErrorType> {
        ErrorType::ALL.iter().copied().find(|t| t.name() == s)
    }
}

impl fmt::Display for ErrorType {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ValidationError {
    pub type_: ErrorType,
    pub tile: Tile,
    pub message: String,
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} at {}: {}", self.type_, self.tile, self.message)
    }
}

/// Rates at or below this (items or fluid units per second) are slivers: rounding left by rebalancing, or a machine
/// planned to craft about once a day. The split, router and planner leave them unconnected, so they are not checked.
pub const TINY_RATE: f64 = 1e-5;

/// How far over a belt lane's capacity its planned flow may be before validation calls it over capacity.
pub const LANE_SLACK: f64 = 1.03;

/// How far below plan a split producer may leave a belt chain (what its consumers and output ports take) before it is
/// an error. Splits leave small gaps the model cannot place exactly (which of two such producers on one belt fills
/// first, which lane the consumers take from); single-block cable jobs leave belts about 6% short in the model. The
/// divisions that starved the 2/s six-science factory in game left its gear and pipe belts 11% to 37% short in the
/// model (11% to 23% measured in game).
pub const SPLIT_TOLERANCE: f64 = 0.08;

/// What a machine is supposed to do, for item and rate checks. Rates are items/s.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MachineSpec {
    pub product: String,
    pub ingredients: IndexSet<String>,
    pub output_rate: f64,
    pub sink_rate: f64,
    pub demand: IndexMap<String, f64>,
    pub needs_fluid: Option<String>,
    /// Fluid -> 1-based input / output connection the recipe uses.
    pub fluid_in: IndexMap<String, i32>,
    pub fluid_out: IndexMap<String, i32>,
    /// Item products and their rates when there are several (asteroid crushing, uranium processing).
    pub products: IndexMap<String, f64>,
    /// Of [MachineSpec::products], what goes into sink chests.
    pub sinks: IndexMap<String, f64>,
    /// Beacons that must reach this machine for its planned rate (0: none).
    pub beacon_need: i32,
    /// Item products at full speed (items/s), when the machine may run faster than planned (machine counts are
    /// rounded up): a machine runs as fast as its output is taken, so the machines making one item share its work.
    /// Empty: no faster than planned.
    pub full_rates: IndexMap<String, f64>,
    /// Fluid ingredients per second (none: unknown, every fluid input is checked).
    pub fluid_demand: Option<IndexMap<String, f64>>,
    /// A filter's item -> the product it stands for here: a product leaving on a mixed belt counts as the belt (one
    /// product, its name), and an inserter filtered to it (by its own or the game's name) takes the belt's share.
    pub filter_aliases: IndexMap<String, String>,
    /// The real items this machine puts on the sushi belt and takes off it (ProductionPlan::sushi): everywhere else the
    /// belt's name stands for them all, so the order check (Validator::check_sushi) is made with these.
    pub sushi_makes: IndexSet<String>,
    pub sushi_takes: IndexSet<String>,
}

impl MachineSpec {
    /// Item products leaving the machine, with their rates.
    pub fn outputs(&self) -> Cow<'_, IndexMap<String, f64>> {
        if !self.products.is_empty() {
            Cow::Borrowed(&self.products)
        } else if self.output_rate > 0.0 {
            Cow::Owned(IndexMap::from([(self.product.clone(), self.output_rate)]))
        } else {
            Cow::Owned(IndexMap::new())
        }
    }

    pub fn sink_of(&self, item: &str) -> f64 {
        if self.products.is_empty() {
            if item == self.product {
                self.sink_rate
            } else {
                0.0
            }
        } else {
            self.sinks.get(item).copied().unwrap_or(0.0)
        }
    }

    /// Whether an inserter taking from this machine needs a filter (it would take every product).
    pub fn multi_product(&self) -> bool {
        self.products.len() > 1
    }
}

/// Items entering the layout on a belt tile (or a fluid on a pipe tile) from outside it (ports).
#[derive(Clone, Debug, PartialEq)]
pub struct SourceSpec {
    pub tile: Tile,
    pub item: String,
    pub rate: f64,
    pub fluid: bool,
    /// Lane the item arrives on (0 left, 1 right of the first belt's heading), or -1 for both.
    pub lane: i32,
    /// Plan port it belongs to (-1: unknown).
    pub port: i32,
    /// Fed from a requester chest beside it (a robot link): no feed from outside.
    pub requester: bool,
}

impl SourceSpec {
    pub fn new(tile: Tile, item: impl Into<String>, rate: f64) -> SourceSpec {
        SourceSpec { tile, item: item.into(), rate, fluid: false, lane: -1, port: -1, requester: false }
    }
}

/// Items (or a fluid) leaving the layout from a belt (pipe) on this tile at this rate (output ports). [local]: it ends
/// beside the factory's block: an item in a chest an inserter fills from [tile]; a fluid in a building destroying it
/// (Py's sinkhole), through [sink], the tile beside the port's pipe.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputSpec {
    pub tile: Tile,
    pub item: String,
    pub rate: f64,
    pub fluid: bool,
    pub port: i32,
    pub local: bool,
    pub sink: Option<Tile>,
    /// A local one whose chest is a provider chest robots empty: no factory output.
    pub bot: bool,
}

impl OutputSpec {
    pub fn new(tile: Tile, item: impl Into<String>, rate: f64) -> OutputSpec {
        OutputSpec { tile, item: item.into(), rate, fluid: false, port: -1, local: false, sink: None, bot: false }
    }
}

/// Heat ports (heat pipe tiles where heat comes in) and whether poles freeze too.
#[derive(Clone, Debug, PartialEq)]
pub struct HeatSpec {
    pub ports: IndexSet<Tile>,
    pub poles: bool,
}

/// Items/s of an inserter: its name, whether it picks from a belt, whether it drops onto one.
pub type InserterRateFn<'a> = Box<dyn Fn(&str, bool, bool) -> f64 + 'a>;
/// Recipe facts by recipe and machine name, for machines without a [MachineSpec].
pub type RecipeInfoFn<'a> = Box<dyn Fn(&str, Option<&str>) -> Option<MachineSpec> + 'a>;

pub struct ValidationSpec<'a> {
    /// Machine top-left tile -> what it should do. Machines missing here get item checks from their recipe only.
    pub machines: HashMap<Tile, MachineSpec>,
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
    /// Ring around the box where poles may stand.
    pub pole_ring: i32,
    /// Tiles outside the box that may hold anything (ports, test harness).
    pub outside_allowed: HashSet<Tile>,
    pub require_power: bool,
    /// "infinity-pipe" or "manual" (anything else: pipes).
    pub fluid_mode: String,
    pub check_rates: bool,
    /// See [crate::config::RunConfiguration::split_output_tolerance].
    pub split_tolerance: f64,
    pub inserter_rate: InserterRateFn<'a>,
    pub recipe_info: RecipeInfoFn<'a>,
    /// The job's beacon when machines need some ([MachineSpec::beacon_need]).
    pub beacon: Option<BeaconSpec>,
    /// Aquilo heating: everything that freezes must touch a heat pipe joined to a heat port; none: no heating.
    pub heat: Option<HeatSpec>,
    /// Belt stacking (Space Age): items from sources and stack inserters arrive in stacks this high and a stack takes
    /// one slot of a lane; anything another inserter drops takes a slot per item.
    pub belt_stack: i32,
    /// Gleba spoilage: every belt end where spoilage could collect has a drain (a filter inserter into a chest), and a
    /// machine holding something that spoils has an inserter able to take the spoilage out.
    pub spoilage: bool,
}

/// The inserter rate a spec has by default: the inserter's base rate, 70% of it picking from a belt.
pub fn default_inserter_rate(name: &str, from_belt: bool, _to_belt: bool) -> f64 {
    gc::game().inserter(name).base_rate * if from_belt { 0.7 } else { 1.0 }
}

impl<'a> Default for ValidationSpec<'a> {
    fn default() -> Self {
        ValidationSpec {
            machines: HashMap::new(),
            sources: vec![],
            outputs: vec![],
            pole_ring: 0,
            outside_allowed: HashSet::new(),
            require_power: true,
            fluid_mode: "infinity-pipe".into(),
            check_rates: true,
            split_tolerance: SPLIT_TOLERANCE,
            inserter_rate: Box::new(default_inserter_rate),
            recipe_info: Box::new(|_, _| None),
            beacon: None,
            heat: None,
            belt_stack: 1,
            spoilage: false,
        }
    }
}

/// Recipe facts for machines that have no [MachineSpec] (item checks only, no rates).
pub fn recipe_info_from(data: &RootData) -> impl Fn(&str, Option<&str>) -> Option<MachineSpec> + '_ {
    move |name, machine| {
        let r = data.recipes.get(name)?;
        let (fin, fout) = data.fluid_boxes(r, machine);
        Some(MachineSpec {
            product: r
                .products
                .iter()
                .find(|p| p.type_ != "fluid")
                .map(|p| p.name.clone())
                .or_else(|| r.main_product.as_ref().map(|m| m.name.clone()))
                .unwrap_or_else(|| r.name.clone()),
            ingredients: r.ingredients.iter().filter(|i| !i.is_fluid()).map(|i| i.name.clone()).collect(),
            needs_fluid: r.ingredients.iter().find(|i| i.is_fluid()).map(|i| i.name.clone()),
            fluid_in: fin,
            fluid_out: fout,
            ..Default::default()
        })
    }
}

/// A belt end where spoilage would collect: the belt's entity index, the spoil results left there, the items on it.
#[derive(Clone, Debug, PartialEq)]
pub struct StuckEnd {
    pub belt: usize,
    pub results: Vec<String>,
    pub items: IndexSet<String>,
}
