//! Port of tools/blueprints/analyze.py Data, SIZES, BELT_TIERS, UG_REACH, POLES, PIPES, QUALITY_LEVEL: what the
//! analysis of a blueprint needs from the game data.
//!
//! The data is the optimizer's own (src/main/resources/recipes.json, built in) or a file the exporter wrote (--data,
//! a modded game). It is read as written, without the planner's split of fluids by temperature: a blueprint names
//! recipes and fluids as the game does, and steam at 500° runs in the same pipe as steam at 165°.
//!
//! Where analyze.py had tables of its own (belt tiers, underground reach, inserter reach by "long" in the name), the
//! data's logistics section is used when it lists the entity (so modded belts and inserters are measured right), and
//! the tables only for what it does not list.

use anyhow::{Context, Result};
use fo_core::data::{Item, ModuleEffects, Recipe, RootData};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

/// Footprints (w, h) facing north of entities the game data does not size (analyze.py SIZES).
const SIZES: [(&str, (i32, i32)); 40] = [
    ("splitter", (2, 1)),
    ("fast-splitter", (2, 1)),
    ("express-splitter", (2, 1)),
    ("turbo-splitter", (2, 1)),
    ("loader", (1, 2)),
    ("fast-loader", (1, 2)),
    ("express-loader", (1, 2)),
    ("turbo-loader", (1, 2)),
    ("medium-electric-pole", (1, 1)),
    ("small-electric-pole", (1, 1)),
    ("big-electric-pole", (2, 2)),
    ("substation", (2, 2)),
    ("storage-tank", (3, 3)),
    ("pump", (1, 2)),
    ("offshore-pump", (1, 2)),
    ("steam-engine", (3, 5)),
    ("steam-turbine", (3, 5)),
    ("lab", (3, 3)),
    ("biolab", (5, 5)),
    ("roboport", (4, 4)),
    ("radar", (3, 3)),
    ("rocket-silo", (9, 9)),
    ("electric-mining-drill", (3, 3)),
    ("big-mining-drill", (5, 5)),
    ("pumpjack", (3, 3)),
    ("accumulator", (2, 2)),
    ("solar-panel", (3, 3)),
    ("nuclear-reactor", (5, 5)),
    ("heat-exchanger", (3, 2)),
    ("agricultural-tower", (3, 3)),
    ("lightning-rod", (1, 1)),
    ("lightning-collector", (2, 2)),
    ("decider-combinator", (1, 2)),
    ("arithmetic-combinator", (1, 2)),
    ("selector-combinator", (1, 2)),
    ("display-panel", (1, 1)),
    ("infinity-chest", (1, 1)),
    ("linked-belt", (1, 1)),
    ("lane-splitter", (1, 1)),
    ("cargo-bay", (4, 4)),
];

/// Belts by name when the data has no logistics section (analyze.py BELT_TIERS).
const BELTS: [&str; 4] = ["transport-belt", "fast-transport-belt", "express-transport-belt", "turbo-transport-belt"];
/// Underground reach by name when the data has none (analyze.py UG_REACH).
const UG_REACH: [(&str, i32); 4] = [
    ("underground-belt", 5),
    ("fast-underground-belt", 7),
    ("express-underground-belt", 9),
    ("turbo-underground-belt", 11),
];
const POLES: [&str; 4] = ["small-electric-pole", "medium-electric-pole", "big-electric-pole", "substation"];

/// What an entity is, as far as the analysis cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Assembler,
    Furnace,
    RocketSilo,
    Beacon,
    /// A boiler or heat exchanger (the data's type "boiler").
    Boiler,
    Belt,
    Underground,
    Splitter,
    Loader,
    LinkedBelt,
    LaneSplitter,
    Inserter,
    Pole,
    Pipe,
    PipeToGround,
    Chest,
    Other,
}

impl Kind {
    /// A crafting machine (analyze.py MACHINE_TYPES).
    pub fn is_machine(self) -> bool {
        matches!(self, Kind::Assembler | Kind::Furnace | Kind::RocketSilo)
    }

    /// Part of a belt line: belts, undergrounds, splitters, loaders, linked belts, lane splitters.
    pub fn is_belt(self) -> bool {
        matches!(
            self,
            Kind::Belt | Kind::Underground | Kind::Splitter | Kind::Loader | Kind::LinkedBelt | Kind::LaneSplitter
        )
    }

    /// The name inserter links are counted under ("machine->belt"): analyze.py kind_of.
    pub fn link_name(self) -> &'static str {
        match self {
            k if k.is_machine() => "machine",
            k if k.is_belt() => "belt",
            Kind::Chest => "chest",
            Kind::Beacon => "beacon",
            Kind::Boiler => "boiler",
            Kind::Inserter => "inserter",
            Kind::Pole => "electric-pole",
            Kind::Pipe => "pipe",
            Kind::PipeToGround => "pipe-to-ground",
            _ => "other",
        }
    }
}

/// The parts of the exporter's logistics section that fo-core's data model leaves out.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Extra {
    logistics: ExtraLogistics,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ExtraLogistics {
    pipes: serde_json::Value,
}

/// An inserter's (pickup, drop) offsets in tiles.
type Reach = ((i32, i32), (i32, i32));

/// Game data for blueprints: fo-core's data model and the lookups the analysis makes.
pub struct BpData {
    pub root: RootData,
    belts: HashSet<String>,
    undergrounds: HashMap<String, i32>,
    splitters: HashMap<String, (i32, i32)>,
    /// Inserter -> (pickup, drop) offsets in tiles, facing north (pickup north of it, drop south).
    inserters: HashMap<String, Reach>,
    poles: HashMap<String, (i32, i32)>,
    pipes: HashSet<String>,
    pipes_to_ground: HashSet<String>,
}

impl BpData {
    /// The optimizer's built-in data (src/main/resources/recipes.json: the base game and Space Age).
    pub fn built_in() -> Result<BpData> {
        let text = fo_core::data::loader::built_in("recipes.json").expect("the built-in recipes.json");
        BpData::parse(text).context("the built-in recipes.json")
    }

    /// Game data from a file (recipes.json or an exporter file).
    pub fn from_file(path: &std::path::Path) -> Result<BpData> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        BpData::parse(&text).with_context(|| format!("game data {}", path.display()))
    }

    /// [from_file] for a path given, else [built_in].
    pub fn load(path: Option<&std::path::Path>) -> Result<BpData> {
        match path {
            Some(p) => BpData::from_file(p),
            None => BpData::built_in(),
        }
    }

    pub fn parse(text: &str) -> Result<BpData> {
        let root: RootData = serde_json::from_str(text).context("reading game data")?;
        let extra: Extra = serde_json::from_str(text).unwrap_or_default();
        let lg = root.logistics.clone().unwrap_or_default();
        let round = |v: f64| v.round() as i32;
        let mut d = BpData {
            belts: lg.belts.iter().flatten().map(|b| b.name.clone()).collect(),
            undergrounds: lg.undergrounds.iter().flatten().map(|u| (u.name.clone(), u.max_distance)).collect(),
            splitters: lg.splitters.iter().flatten().map(|s| (s.name.clone(), (s.width, s.height))).collect(),
            inserters: lg
                .inserters
                .iter()
                .flatten()
                .map(|i| (i.name.clone(), ((round(i.pickup.x), round(i.pickup.y)), (round(i.drop.x), round(i.drop.y)))))
                .collect(),
            poles: lg.poles.iter().flatten().map(|p| (p.name.clone(), (p.width, p.height))).collect(),
            pipes: HashSet::new(),
            pipes_to_ground: lg.pipes_to_ground.iter().flatten().map(|p| p.name.clone()).collect(),
            root,
        };
        let pipes = match &extra.logistics.pipes {
            serde_json::Value::Array(a) => {
                a.iter().filter_map(|p| p.get("name")?.as_str().map(str::to_string)).collect()
            }
            _ => HashSet::new(),
        };
        d.pipes = pipes;
        Ok(d)
    }

    /// An entity's footprint (w, h) facing north: the data's size, else analyze.py's table, else 1 x 1.
    pub fn size(&self, name: &str) -> (i32, i32) {
        if let Some(e) = self.root.entities.get(name).filter(|e| e.width() > 0 && e.height() > 0) {
            return (e.width(), e.height());
        }
        if let Some(&s) = self.splitters.get(name).or_else(|| self.poles.get(name)).filter(|s| s.0 > 0 && s.1 > 0) {
            return s;
        }
        SIZES.iter().find(|(n, _)| *n == name).map_or((1, 1), |(_, s)| *s)
    }

    /// What [name] is: the data's entity type or logistics section, else guessed from the name as analyze.py did.
    pub fn kind(&self, name: &str) -> Kind {
        if let Some(e) = self.root.entities.get(name) {
            return match e.type_() {
                "assembling-machine" => Kind::Assembler,
                "furnace" => Kind::Furnace,
                "rocket-silo" => Kind::RocketSilo,
                "beacon" => Kind::Beacon,
                "boiler" => Kind::Boiler,
                _ => Kind::Other,
            };
        }
        if self.belts.contains(name) || BELTS.contains(&name) {
            return Kind::Belt;
        }
        if self.undergrounds.contains_key(name) || UG_REACH.iter().any(|(n, _)| *n == name) {
            return Kind::Underground;
        }
        if self.splitters.contains_key(name) {
            return Kind::Splitter;
        }
        if self.inserters.contains_key(name) {
            return Kind::Inserter;
        }
        if self.poles.contains_key(name) || POLES.contains(&name) {
            return Kind::Pole;
        }
        if self.pipes_to_ground.contains(name) || name == "pipe-to-ground" {
            return Kind::PipeToGround;
        }
        if self.pipes.contains(name) || name == "pipe" {
            return Kind::Pipe;
        }
        match name {
            "lane-splitter" => Kind::LaneSplitter,
            "linked-belt" => Kind::LinkedBelt,
            n if n.ends_with("splitter") => Kind::Splitter,
            n if n.ends_with("loader") => Kind::Loader,
            n if n.ends_with("inserter") => Kind::Inserter,
            n if n.ends_with("chest") => Kind::Chest,
            _ => Kind::Other,
        }
    }

    /// How far an underground belt reaches (tiles from entrance to exit at most).
    pub fn underground_reach(&self, name: &str) -> i32 {
        self.undergrounds
            .get(name)
            .copied()
            .or_else(|| UG_REACH.iter().find(|(n, _)| *n == name).map(|(_, r)| *r))
            .unwrap_or(5)
    }

    /// An inserter's pickup and drop tiles from its own, facing north: the data's vectors rounded to tiles, else (0,
    /// -2)/(0, 2) for a long-handed one and (0, -1)/(0, 1) for the rest (analyze.py: "long" in the name).
    pub fn inserter_reach(&self, name: &str) -> ((i32, i32), (i32, i32)) {
        if let Some(&r) = self.inserters.get(name).filter(|(p, d)| *p != (0, 0) && *d != (0, 0)) {
            return r;
        }
        if name.contains("long") {
            ((0, -2), (0, 2))
        } else {
            ((0, -1), (0, 1))
        }
    }

    pub fn recipe(&self, name: &str) -> Option<&Recipe> {
        self.root.recipes.get(name)
    }

    pub fn item(&self, name: &str) -> Option<&Item> {
        self.root.items.get(name)
    }

    pub fn is_fluid(&self, name: &str) -> bool {
        self.root.fluids.contains_key(name)
    }

    /// A module, by the data's item type (analyze.py: "module" in the name, for items the data does not have).
    pub fn is_module(&self, name: &str) -> bool {
        match self.item(name) {
            Some(i) => i.type_ == "module" || i.module_effects.is_some(),
            None => name.contains("module"),
        }
    }

    /// A quality's level (normal 0, legendary 5); 0 for one the data does not know.
    pub fn quality_level(&self, quality: &str) -> i32 {
        self.root.quality.get(quality).map_or_else(
            || match quality {
                "uncommon" => 1,
                "rare" => 2,
                "epic" => 3,
                "legendary" => 5,
                _ => 0,
            },
            |q| q.level,
        )
    }

    /// A module's effects at a quality: bonuses (positive values) times 1 + 0.3 x its level, penalties as they are.
    /// (A bonus to consumption is a penalty: it does not matter for the rates measured here.)
    pub fn module_effects(&self, name: &str, quality: &str) -> Effects {
        let fx = self.item(name).and_then(|i| i.module_effects).unwrap_or_default();
        let mult = fo_core::data::game_constants::module_bonus_multiplier(self.quality_level(quality));
        Effects::of(&fx).scaled_bonuses(mult)
    }
}

/// Speed and productivity effects (what the rates depend on).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Effects {
    pub speed: f64,
    pub productivity: f64,
}

impl Effects {
    pub fn of(fx: &ModuleEffects) -> Effects {
        Effects { speed: fx.speed.unwrap_or(0.0), productivity: fx.productivity.unwrap_or(0.0) }
    }

    fn scaled_bonuses(self, mult: f64) -> Effects {
        let s = |v: f64| if v > 0.0 { v * mult } else { v };
        Effects { speed: s(self.speed), productivity: s(self.productivity) }
    }

    pub fn add(&mut self, o: Effects, factor: f64) {
        self.speed += o.speed * factor;
        self.productivity += o.productivity * factor;
    }
}
