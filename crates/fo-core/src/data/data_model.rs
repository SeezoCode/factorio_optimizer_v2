//! Port of src/main/kotlin/data/DataModel.kt: the game data (recipes.json, or a file the exporter mod wrote).
//!
//! Read like the Kotlin version read it with Gson: field names in snake_case, unknown keys ignored, `{}` read as an
//! empty list (see [crate::util::de]). One difference: Gson filled a missing field with the JVM default (0, false,
//! null) whatever the Kotlin default was; here a missing field takes its declared default (an empty string or list,
//! 0, false). The data files in use have every field the code reads, so this changes nothing for them.

use crate::data::temperatures::game_name;
use crate::util::de::{lenient_opt_vec, lenient_vec};
use indexmap::IndexMap;
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;

pub type Map<V> = IndexMap<String, V>;

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RootData {
    pub game_version: String,
    pub groups: Map<Group>,
    pub quality: Map<Quality>,
    #[serde(deserialize_with = "lenient_vec")]
    pub quality_names: Vec<String>,
    pub recipes: Map<Recipe>,
    pub items: Map<Item>,
    pub fluids: Map<Fluid>,
    pub entities: Map<Entity>,
    /// Belts, inserters, poles and pipes of the game (exporter mod data; the built-in recipes.json may lack it).
    pub logistics: Option<LogisticsData>,
    /// What can be mined or pumped, with what mining gives (exporter data; none in older files).
    pub resources: Option<Map<ResourceData>>,
    /// 2.0 mod-data prototypes as the mods wrote them (e.g. Pyanodon's farm buildings), by name.
    pub mod_data: Option<Map<ModData>>,
    /// Where the game puts a recipe's fluids in a machine, when that is not the n-th fluid in the n-th box of its kind
    /// (or its fluidbox_index): recipe -> machine -> "in:fluid" / "out:fluid" -> box number among its kind (exporter
    /// probes it in game; see [RootData::fluid_boxes]).
    pub fluid_box_assignment: Option<Map<Map<Map<i32>>>>,
}

impl RootData {
    /// Which input and output box (1-based among boxes of its kind) each fluid of [recipe] uses in [machine]: the
    /// recipe's fluidbox_index, else the game's own choice as the exporter measured it, else the n-th fluid in the
    /// n-th box.
    pub fn fluid_boxes(
        &self,
        recipe: &Recipe,
        machine: Option<&str>,
    ) -> (IndexMap<String, i32>, IndexMap<String, i32>) {
        let game = machine.and_then(|m| {
            self.fluid_box_assignment
                .as_ref()
                .and_then(|a| a.get(game_name(&recipe.name)))
                .and_then(|r| r.get(m))
        });
        // A fluid the recipe has twice (Py's gas separators give uf6 at two enrichments, uf6#20 and uf6#10 here): the
        // exporter calls the second "out:uf6/2". Before, both went to the first one's box and the other box had no pipe.
        let mut times: HashMap<String, i32> = HashMap::new();
        let mut key = |kind: &str, name: &str| -> String {
            let base = format!("{}:{}", kind, game_name(name));
            let n = times
                .entry(base.clone())
                .and_modify(|c| *c += 1)
                .or_insert(1);
            if *n > 1 {
                format!("{}/{}", base, n)
            } else {
                base
            }
        };
        let mut ins = IndexMap::new();
        for (i, ing) in recipe
            .ingredients
            .iter()
            .filter(|i| i.is_fluid())
            .enumerate()
        {
            let k = key("in", &ing.name);
            let v = ing
                .fluidbox_index
                .or_else(|| game.and_then(|g| g.get(&k).copied()))
                .unwrap_or(i as i32 + 1);
            ins.insert(ing.name.clone(), v);
        }
        let mut outs = IndexMap::new();
        for (i, p) in recipe
            .products
            .iter()
            .filter(|p| p.type_ == "fluid")
            .enumerate()
        {
            let k = key("out", &p.name);
            let v = p
                .fluidbox_index
                .or_else(|| game.and_then(|g| g.get(&k).copied()))
                .unwrap_or(i as i32 + 1);
            outs.insert(p.name.clone(), v);
        }
        (ins, outs)
    }

    /// Crafting speed of a machine at a quality, from the data.
    pub fn crafting_speed(&self, machine: &str, quality: &str) -> f64 {
        let entity = self
            .entities
            .get(machine)
            .unwrap_or_else(|| panic!("Unknown machine '{}'", machine));
        let speeds = entity
            .crafting_speed()
            .unwrap_or_else(|| panic!("'{}' is not a crafting machine", machine));
        *speeds.get(quality).unwrap_or_else(|| {
            panic!(
                "Machine '{}' has no crafting speed for quality '{}'",
                machine, quality
            )
        })
    }

    /// Crafting categories of a machine (empty for anything that is not one).
    pub fn crafting_categories(&self, machine: &str) -> &[String] {
        self.entities
            .get(machine)
            .and_then(|e| e.crafting_categories())
            .unwrap_or(&[])
    }
}

/// A resource on the map: what mining it gives, and the fluid mining it needs (Py's borax takes syngas).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ResourceData {
    pub name: String,
    pub category: Option<String>,
    pub infinite: Option<bool>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub products: Option<Vec<Product>>,
    pub required_fluid: Option<String>,
    pub fluid_amount: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ModData {
    pub data_type: Option<String>,
    pub data: Option<serde_json::Value>,
}

/// A fluid box of a crafting machine as the exporter writes it (machine facing north).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FluidBoxData {
    pub index: i32,
    pub production_type: String,
    pub filter: Option<String>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub connections: Option<Vec<PipeConnectionData>>,
}

/// One pipe connection of a fluid box: [positions] (north, east, south, west orientation) of the tile inside the
/// machine, from the machine's centre; the pipe goes on the tile next to it in [direction] (for north).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PipeConnectionData {
    pub flow_direction: String,
    pub connection_type: String,
    pub direction: Option<String>,
    #[serde(deserialize_with = "lenient_vec")]
    pub positions: Vec<Vec2>,
    pub max_underground_distance: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct LogisticsData {
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub belts: Option<Vec<BeltData>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub undergrounds: Option<Vec<UndergroundData>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub splitters: Option<Vec<SplitterData>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub inserters: Option<Vec<InserterData>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub poles: Option<Vec<PoleData>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub pipes_to_ground: Option<Vec<PipeToGroundData>>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct BeltData {
    pub name: String,
    pub speed: f64,
    pub items_per_second: f64,
    pub underground: Option<String>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct UndergroundData {
    pub name: String,
    pub speed: f64,
    pub max_distance: i32,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct SplitterData {
    pub name: String,
    pub speed: f64,
    pub width: i32,
    pub height: i32,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct InserterData {
    pub name: String,
    pub rotation_speed: f64,
    pub extension_speed: f64,
    pub pickup: Vec2,
    pub drop: Vec2,
    pub bulk: Option<bool>,
    pub filter_count: Option<i32>,
    pub stack_size_bonus: Option<i32>,
    pub energy_source: Option<String>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PoleData {
    pub name: String,
    pub width: i32,
    pub height: i32,
    pub supply_area_distance: f64,
    pub max_wire_distance: f64,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct PipeToGroundData {
    pub name: String,
    pub max_distance: Option<i32>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Group {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub order: String,
    pub order_in_recipe: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Quality {
    pub name: String,
    pub level: i32,
    pub next_probability: f64,
    pub beacon_power_usage_multiplier: f64,
    pub mining_drill_resource_drain_multiplier: f64,
    pub group: String,
    pub subgroup: String,
    pub next: Option<String>,
    pub translated_name: String,
    /// Factorio 2.1: the chance to go on to the tier after the next once a craft got one tier better
    /// ([next_probability] is then only the first step's factor, 1). 2.0 data has none: [next_probability] is both.
    pub chain_probability: Option<f64>,
}

impl Quality {
    /// Chance a craft that reached this tier goes one further.
    pub fn chain(&self) -> f64 {
        self.chain_probability.unwrap_or(self.next_probability)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Recipe {
    pub name: String,
    pub category: String,
    #[serde(deserialize_with = "lenient_vec")]
    pub ingredients: Vec<Ingredient>,
    #[serde(deserialize_with = "lenient_vec")]
    pub products: Vec<Product>,
    pub main_product: Option<Product>,
    pub allowed_effects: AllowedEffects,
    pub maximum_productivity: i32,
    pub energy: f64,
    pub order: String,
    pub group: String,
    pub subgroup: String,
    pub enabled: bool,
    pub productivity_bonus: i32,
    pub translated_name: String,
    /// Factorio 2.1: every category the recipe is in (a machine of any of them makes it); 2.0 data has [category] only.
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub categories: Option<Vec<String>>,
    /// Hidden from the player (exporter data): placeholders, recycling, mod internals.
    pub hidden: Option<bool>,
    /// Module categories the recipe takes (exporter data; none: any the machine takes). Pyanodon's breeding recipes
    /// in the reproductive complex take their own animal only.
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub allowed_module_categories: Option<Vec<String>>,
}

impl Recipe {
    /// Every category of the recipe: [categories], or the single [category] of 2.0 data.
    pub fn all_categories(&self) -> Vec<&str> {
        match &self.categories {
            Some(c) => c.iter().map(|s| s.as_str()).collect(),
            None => vec![self.category.as_str()],
        }
    }

    /// The recipe is in at least one of [cats].
    pub fn in_any<S: AsRef<str>>(&self, cats: &[S]) -> bool {
        self.all_categories()
            .iter()
            .any(|c| cats.iter().any(|x| x.as_ref() == *c))
    }
}

/// The part of a product's shared random roll that yields it (Factorio 2.1).
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct ProbabilityRange {
    pub min: f64,
    pub max: f64,
}

impl Default for ProbabilityRange {
    fn default() -> Self {
        ProbabilityRange { min: 0.0, max: 1.0 }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ingredient {
    #[serde(rename = "type")]
    pub type_: String,
    pub name: String,
    pub amount: f64,
    pub fluidbox_multiplier: Option<i32>,
    pub ignored_by_stats: Option<f64>,
    pub fluidbox_index: Option<i32>,
    /// A fluid ingredient's accepted temperatures: exactly [temperature], or [minimum_temperature]..[maximum_temperature].
    pub temperature: Option<f64>,
    pub minimum_temperature: Option<f64>,
    pub maximum_temperature: Option<f64>,
}

impl Ingredient {
    pub fn is_fluid(&self) -> bool {
        self.type_ == "fluid"
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Product {
    #[serde(rename = "type")]
    pub type_: String,
    pub name: String,
    pub amount: f64,
    pub probability: Option<f64>,
    pub temperature: Option<f64>,
    pub extra_count_fraction: Option<f64>,
    pub fluidbox_index: Option<i32>,
    pub fluidbox_multiplier: Option<i32>,
    pub percent_spoiled: Option<f64>,
    pub ignored_by_stats: Option<f64>,
    pub ignored_by_productivity: Option<f64>,
    /// Factorio 2.1: [probability] became an independent chance and a share of a roll common to the recipe's products.
    pub independent_probability: Option<f64>,
    pub shared_probability: Option<ProbabilityRange>,
    /// A random amount between these instead of [amount] (mods: Krastorio's sand from crushing).
    pub amount_min: Option<f64>,
    pub amount_max: Option<f64>,
}

impl Product {
    /// Items per successful craft: [amount], or the middle of [amount_min]..[amount_max].
    pub fn mean_amount(&self) -> f64 {
        match (self.amount_min, self.amount_max) {
            (Some(lo), Some(hi)) if self.amount == 0.0 => (lo + hi) / 2.0,
            _ => self.amount,
        }
    }

    /// The chance a craft yields this product.
    pub fn chance(&self) -> f64 {
        self.independent_probability
            .or(self.probability)
            .unwrap_or(1.0)
            * self
                .shared_probability
                .map(|r| r.max - r.min)
                .unwrap_or(1.0)
    }

    /// Expected items per craft, counting probability and extra fraction.
    pub fn expected_amount(&self) -> f64 {
        self.mean_amount() * self.chance() + self.extra_count_fraction.unwrap_or(0.0)
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct AllowedEffects {
    pub consumption: bool,
    pub speed: bool,
    pub productivity: bool,
    pub pollution: bool,
    pub quality: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Item {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub order: String,
    pub group: String,
    pub subgroup: String,
    pub stack_size: i32,
    pub weight: f64,
    pub fuel_value: i64,
    pub rocket_launch_products: Option<serde_json::Value>,
    pub translated_name: String,
    pub fuel_category: Option<String>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub flags: Option<Vec<String>>,
    pub module_effects: Option<ModuleEffects>,
    /// Factorio 2.1: an item may be fuel of several categories; 2.0 data has [fuel_category] only.
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub fuel_categories: Option<Vec<String>>,
    /// What is left after burning it (Py: ash from chemical fuels).
    pub burnt_result: Option<String>,
    /// A module item's category: which machines take it ([MachineEntity::allowed_module_categories]).
    pub category: Option<String>,
}

impl Item {
    /// Every fuel category of the item (empty if it is no fuel).
    pub fn all_fuel_categories(&self) -> Vec<String> {
        match &self.fuel_categories {
            Some(c) => c.clone(),
            None => self.fuel_category.iter().cloned().collect(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ModuleEffects {
    pub consumption: Option<f64>,
    pub speed: Option<f64>,
    pub productivity: Option<f64>,
    pub pollution: Option<f64>,
    pub quality: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Fluid {
    pub name: String,
    pub order: String,
    pub group: String,
    pub subgroup: String,
    pub fuel_value: i64,
    pub translated_name: String,
    /// Temperature it has when nothing gives it another (exporter data).
    pub default_temperature: Option<f64>,
    pub max_temperature: Option<f64>,
}

/// Fields every entity has.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EntityBase {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: String,
    pub order: String,
    pub group: String,
    pub subgroup: String,
    pub module_inventory_size: i32,
    pub width: i32,
    pub height: i32,
    #[serde(deserialize_with = "lenient_vec")]
    pub flags: Vec<String>,
    pub translated_name: String,
}

/// A machine powered by burning a fuel fluid (energy_source "fluid"): its own fluid box for the fuel.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct FluidEnergyData {
    pub fluid_box: FluidBoxData,
    pub burns_fluid: Option<bool>,
    pub effectivity: Option<f64>,
    pub fluid_usage_per_tick: Option<f64>,
    pub scale_fluid_usage: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct EffectReceiver {
    pub base_effect: Map<f64>,
    pub uses_module_effects: bool,
    pub uses_beacon_effects: bool,
    pub uses_surface_effects: bool,
}

/// A furnace or an assembling machine (Kotlin `FurnaceEntity`, `AssemblingMachineEntity`: the same fields, but a
/// furnace has no fixed recipe).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct MachineEntity {
    #[serde(flatten)]
    pub base: EntityBase,
    pub crafting_speed: Map<f64>,
    #[serde(deserialize_with = "lenient_vec")]
    pub crafting_categories: Vec<String>,
    #[serde(deserialize_with = "lenient_vec")]
    pub allowed_effects: Vec<String>,
    pub effect_receiver: EffectReceiver,
    pub energy_consumption: f64,
    pub drain: f64,
    pub energy_source: String,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub fuel_categories: Option<Vec<String>>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub allowed_module_categories: Option<Vec<String>>,
    pub fluid_energy: Option<FluidEnergyData>,
    /// Assembling machines only (a furnace picks its recipe from its input).
    pub fixed_recipe: Option<String>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub fluid_boxes: Option<Vec<FluidBoxData>>,
    pub fluid_boxes_off_when_no_fluid_recipe: Option<bool>,
    pub hidden: Option<bool>,
    pub vector_to_place_result: Option<Vec2>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct RocketSiloEntity {
    #[serde(flatten)]
    pub base: EntityBase,
    pub crafting_speed: Map<f64>,
    #[serde(deserialize_with = "lenient_vec")]
    pub crafting_categories: Vec<String>,
    #[serde(deserialize_with = "lenient_vec")]
    pub allowed_effects: Vec<String>,
    pub effect_receiver: EffectReceiver,
    pub rocket_parts_required: i32,
    pub energy_consumption: f64,
    pub drain: f64,
    pub energy_source: String,
    pub fixed_recipe: Option<String>,
    #[serde(deserialize_with = "lenient_opt_vec")]
    pub fluid_boxes: Option<Vec<FluidBoxData>>,
    pub fluid_boxes_off_when_no_fluid_recipe: Option<bool>,
    pub hidden: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct BeaconEntity {
    #[serde(flatten)]
    pub base: EntityBase,
    #[serde(deserialize_with = "lenient_vec")]
    pub allowed_effects: Vec<String>,
    pub distribution_effectivity: f64,
    pub distribution_effectivity_bonus_per_quality_level: f64,
    pub supply_area_distance: Map<i32>,
    pub energy_consumption: f64,
    pub drain: f64,
    pub energy_source: String,
}

/// An entity of the game data, by its prototype type (the Kotlin `Entity` subclasses).
#[derive(Clone, Debug)]
pub enum Entity {
    Boiler(EntityBase),
    Furnace(MachineEntity),
    AssemblingMachine(MachineEntity),
    Beacon(BeaconEntity),
    RocketSilo(RocketSiloEntity),
}

impl<'de> Deserialize<'de> for Entity {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let v = serde_json::Value::deserialize(d)?;
        let t = v
            .get("type")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        let e = match t.as_str() {
            "boiler" => Entity::Boiler(serde_json::from_value(v).map_err(D::Error::custom)?),
            "furnace" => {
                let mut m: MachineEntity = serde_json::from_value(v).map_err(D::Error::custom)?;
                m.fixed_recipe = None;
                Entity::Furnace(m)
            }
            "assembling-machine" => {
                Entity::AssemblingMachine(serde_json::from_value(v).map_err(D::Error::custom)?)
            }
            "beacon" => Entity::Beacon(serde_json::from_value(v).map_err(D::Error::custom)?),
            "rocket-silo" => {
                Entity::RocketSilo(serde_json::from_value(v).map_err(D::Error::custom)?)
            }
            _ => return Err(D::Error::custom(format!("Unknown entity type: {}", t))),
        };
        Ok(e)
    }
}

impl Entity {
    pub fn base(&self) -> &EntityBase {
        match self {
            Entity::Boiler(b) => b,
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => &m.base,
            Entity::Beacon(b) => &b.base,
            Entity::RocketSilo(r) => &r.base,
        }
    }
    pub fn name(&self) -> &str {
        &self.base().name
    }
    pub fn type_(&self) -> &str {
        &self.base().type_
    }
    pub fn width(&self) -> i32 {
        self.base().width
    }
    pub fn height(&self) -> i32 {
        self.base().height
    }
    pub fn module_inventory_size(&self) -> i32 {
        self.base().module_inventory_size
    }

    /// A furnace (Kotlin `is FurnaceEntity`).
    pub fn as_furnace(&self) -> Option<&MachineEntity> {
        match self {
            Entity::Furnace(m) => Some(m),
            _ => None,
        }
    }
    /// An assembling machine (Kotlin `is AssemblingMachineEntity`).
    pub fn as_assembler(&self) -> Option<&MachineEntity> {
        match self {
            Entity::AssemblingMachine(m) => Some(m),
            _ => None,
        }
    }
    /// A furnace or an assembling machine.
    pub fn as_machine(&self) -> Option<&MachineEntity> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => Some(m),
            _ => None,
        }
    }
    pub fn as_rocket_silo(&self) -> Option<&RocketSiloEntity> {
        match self {
            Entity::RocketSilo(r) => Some(r),
            _ => None,
        }
    }
    pub fn as_beacon(&self) -> Option<&BeaconEntity> {
        match self {
            Entity::Beacon(b) => Some(b),
            _ => None,
        }
    }

    /// A machine that crafts recipes (Kotlin `CraftingEntity`: furnaces, assembling machines, rocket silos).
    pub fn is_crafting(&self) -> bool {
        matches!(
            self,
            Entity::Furnace(_) | Entity::AssemblingMachine(_) | Entity::RocketSilo(_)
        )
    }

    /// A crafting machine's fluid boxes (exporter data).
    pub fn fluid_boxes(&self) -> Option<&Vec<FluidBoxData>> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => m.fluid_boxes.as_ref(),
            Entity::RocketSilo(r) => r.fluid_boxes.as_ref(),
            _ => None,
        }
    }
    /// A crafting machine's fluid connections exist only while it is set to a recipe with fluids.
    pub fn fluid_boxes_off_when_no_fluid_recipe(&self) -> Option<bool> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => {
                m.fluid_boxes_off_when_no_fluid_recipe
            }
            Entity::RocketSilo(r) => r.fluid_boxes_off_when_no_fluid_recipe,
            _ => None,
        }
    }
    /// A crafting machine hidden from the player.
    pub fn hidden(&self) -> Option<bool> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => m.hidden,
            Entity::RocketSilo(r) => r.hidden,
            _ => None,
        }
    }
    /// Crafting speed by quality (crafting machines only).
    pub fn crafting_speed(&self) -> Option<&Map<f64>> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => Some(&m.crafting_speed),
            Entity::RocketSilo(r) => Some(&r.crafting_speed),
            _ => None,
        }
    }
    /// Crafting categories (crafting machines only).
    pub fn crafting_categories(&self) -> Option<&[String]> {
        match self {
            Entity::Furnace(m) | Entity::AssemblingMachine(m) => Some(&m.crafting_categories),
            Entity::RocketSilo(r) => Some(&r.crafting_categories),
            _ => None,
        }
    }
}
