//! The game's prototypes as the model builder needs them, read from the game itself by tools/flow-sim/dump_protos.py
//! (resources/protos_<set>.json.gz): collision boxes, fluid boxes and their connections, inserter vectors and speeds,
//! belt speeds, chest sizes, wire reaches, burners, items' fuel, the force bonuses of inserter-capacity research.
//! What the optimizer's game data (fo-core RootData) has as well (recipes) comes from there.

use anyhow::{anyhow, Context, Result};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;

/// A Lua table as the game writes it: an array, or {} when empty (or an object keyed "1", "2", ...).
pub fn list(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => {
            let mut kv: Vec<(usize, &Value)> =
                o.iter().filter_map(|(k, x)| k.parse::<usize>().ok().map(|i| (i, x))).collect();
            kv.sort_by_key(|p| p.0);
            kv.into_iter().map(|p| p.1).collect()
        }
        _ => vec![],
    }
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}
fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string())
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}
fn pair(v: Option<&Value>) -> Option<(f64, f64)> {
    let l = list(v);
    Some((l.first()?.as_f64()?, l.get(1)?.as_f64()?))
}
fn names(v: Option<&Value>) -> BTreeSet<String> {
    list(v).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()
}

/// One pipe connection of a fluid box, for the entity facing north.
#[derive(Clone, Debug)]
pub struct PipeConnection {
    /// The direction it connects towards (0, 4, 8, 12), facing north.
    pub direction: u8,
    /// Its position relative to the entity, per entity direction (north, east, south, west).
    pub positions: [(f64, f64); 4],
    /// "input", "output" or "input-output".
    pub flow: String,
    /// "normal", "underground" or "linked".
    pub kind: String,
    pub max_underground: u32,
    pub categories: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub struct FluidBoxProto {
    pub index: usize,
    /// "input", "output", "input-output" or "none".
    pub production_type: String,
    pub volume: f64,
    pub filter: Option<String>,
    pub connections: Vec<PipeConnection>,
}

#[derive(Clone, Debug, Default)]
pub struct InserterProto {
    pub pickup: (f64, f64),
    pub drop: (f64, f64),
    pub rotation: f64,
    pub extension: f64,
    pub bulk: bool,
    pub filter_count: u32,
    pub stack_size_bonus: f64,
    pub uses_bonus: bool,
}

#[derive(Clone, Debug, Default)]
pub struct BurnerProto {
    pub effectivity: f64,
    pub categories: Vec<String>,
    pub fuel_slots: u32,
}

#[derive(Clone, Debug, Default)]
pub struct BeaconProto {
    pub effectivity: f64,
    pub profile: Vec<f64>,
}

#[derive(Clone, Debug)]
pub struct EntityProto {
    pub name: String,
    pub kind: String,
    pub hidden: bool,
    /// left, top, right, bottom, facing north.
    pub collision_box: [f64; 4],
    /// The box a player selects it by (left, top, right, bottom, facing north): a circuit wire's reach between two
    /// entities that are not both poles is measured between these.
    pub selection_box: [f64; 4],
    pub tile_width: u32,
    pub tile_height: u32,
    pub flags: BTreeSet<String>,
    pub collision_layers: BTreeSet<String>,
    pub crafting_speed: Option<f64>,
    pub categories: BTreeSet<String>,
    pub module_slots: u32,
    pub base_effect: BTreeMap<String, f64>,
    pub uses_module_effects: bool,
    pub uses_beacon_effects: bool,
    pub place_result: Option<(f64, f64)>,
    pub burner: Option<BurnerProto>,
    pub electric: bool,
    pub energy_usage: f64,
    pub fluidboxes: Vec<FluidBoxProto>,
    pub fluid_boxes_off: bool,
    /// Each box's capacity on a built entity with no recipe (index 1..), where it has boxes then.
    pub capacities: Vec<f64>,
    pub inserter: Option<InserterProto>,
    pub belt_speed: Option<f64>,
    pub max_underground_distance: u32,
    pub loader_container_distance: Option<f64>,
    pub loader_belt_length: Option<f64>,
    pub chest_slots: Option<u32>,
    pub valve: Option<(Option<f64>, Option<String>)>,
    pub wire_distance: f64,
    pub circuit_distance: f64,
    pub supply_area: f64,
    pub beacon: Option<BeaconProto>,
}

impl EntityProto {
    fn read(name: &str, v: &Value) -> EntityProto {
        let cb = list(v.get("collision_box"));
        let cbv: Vec<f64> = cb.iter().filter_map(|x| x.as_f64()).collect();
        let collision_box = if cbv.len() == 4 { [cbv[0], cbv[1], cbv[2], cbv[3]] } else { [0.0; 4] };
        let sbv: Vec<f64> = list(v.get("selection_box")).iter().filter_map(|x| x.as_f64()).collect();
        let selection_box = if sbv.len() == 4 { [sbv[0], sbv[1], sbv[2], sbv[3]] } else { collision_box };
        let er = v.get("effect_receiver");
        let mut base_effect = BTreeMap::new();
        if let Some(Value::Object(o)) = er.and_then(|e| e.get("base_effect")) {
            for (k, x) in o {
                if let Some(f) = x.as_f64() {
                    base_effect.insert(k.clone(), f);
                }
            }
        }
        let fluidboxes = list(v.get("fluidboxes"))
            .iter()
            .map(|b| FluidBoxProto {
                index: num(b, "index").unwrap_or(0.0) as usize,
                production_type: text(b, "production_type").unwrap_or_else(|| "none".into()),
                volume: num(b, "volume").unwrap_or(0.0),
                filter: text(b, "filter"),
                connections: list(b.get("connections"))
                    .iter()
                    .map(|c| {
                        let ps: Vec<(f64, f64)> =
                            list(c.get("positions")).iter().filter_map(|p| pair(Some(p))).collect();
                        let p0 = ps.first().copied().unwrap_or((0.0, 0.0));
                        PipeConnection {
                            direction: num(c, "direction").unwrap_or(0.0) as u8,
                            positions: [
                                p0,
                                ps.get(1).copied().unwrap_or(p0),
                                ps.get(2).copied().unwrap_or(p0),
                                ps.get(3).copied().unwrap_or(p0),
                            ],
                            flow: text(c, "flow_direction").unwrap_or_else(|| "input-output".into()),
                            kind: text(c, "connection_type").unwrap_or_else(|| "normal".into()),
                            max_underground: num(c, "max_underground_distance").unwrap_or(0.0) as u32,
                            categories: names(c.get("categories")),
                        }
                    })
                    .collect(),
            })
            .collect();
        let inserter = v.get("inserter").map(|i| InserterProto {
            pickup: pair(i.get("pickup")).unwrap_or((0.0, -1.0)),
            drop: pair(i.get("drop")).unwrap_or((0.0, 1.0)),
            rotation: num(i, "rotation").unwrap_or(0.0),
            extension: num(i, "extension").unwrap_or(0.0),
            bulk: flag(i, "bulk"),
            filter_count: num(i, "filter_count").unwrap_or(0.0) as u32,
            stack_size_bonus: num(i, "stack_size_bonus").unwrap_or(0.0),
            uses_bonus: i.get("uses_bonus").and_then(|x| x.as_bool()).unwrap_or(true),
        });
        let burner = v.get("burner").filter(|b| b.is_object()).map(|b| BurnerProto {
            effectivity: num(b, "effectivity").unwrap_or(1.0),
            categories: names(b.get("fuel_categories")).into_iter().collect(),
            fuel_slots: num(b, "fuel_slots").unwrap_or(0.0) as u32,
        });
        let beacon = v.get("beacon").map(|b| BeaconProto {
            effectivity: num(b, "effectivity").unwrap_or(1.0),
            profile: list(b.get("profile")).iter().filter_map(|x| x.as_f64()).collect(),
        });
        let loader = v.get("loader");
        EntityProto {
            name: name.to_string(),
            kind: text(v, "type").unwrap_or_default(),
            hidden: flag(v, "hidden"),
            collision_box,
            selection_box,
            tile_width: num(v, "tile_width").unwrap_or(1.0) as u32,
            tile_height: num(v, "tile_height").unwrap_or(1.0) as u32,
            flags: names(v.get("flags")),
            collision_layers: names(v.get("collision_layers")),
            crafting_speed: num(v, "crafting_speed"),
            categories: names(v.get("categories")),
            module_slots: num(v, "module_slots").unwrap_or(0.0) as u32,
            base_effect,
            uses_module_effects: er.map(|e| flag(e, "uses_module_effects")).unwrap_or(false),
            uses_beacon_effects: er.map(|e| flag(e, "uses_beacon_effects")).unwrap_or(false),
            place_result: pair(v.get("place_result")),
            burner,
            electric: flag(v, "electric"),
            energy_usage: num(v, "energy_usage").unwrap_or(0.0),
            fluidboxes,
            fluid_boxes_off: flag(v, "fluid_boxes_off"),
            capacities: list(v.get("capacities")).iter().filter_map(|x| x.as_f64()).collect(),
            inserter,
            belt_speed: num(v, "belt_speed"),
            max_underground_distance: num(v, "max_underground_distance").unwrap_or(0.0) as u32,
            loader_container_distance: loader.and_then(|l| num(l, "container_distance")),
            loader_belt_length: loader.and_then(|l| num(l, "belt_length")),
            chest_slots: num(v, "chest_slots").map(|x| x as u32),
            valve: v.get("valve").map(|x| (num(x, "threshold"), text(x, "mode"))),
            wire_distance: num(v, "wire_distance").unwrap_or(0.0),
            circuit_distance: num(v, "circuit_distance").unwrap_or(0.0),
            supply_area: num(v, "supply_area").unwrap_or(0.0),
            beacon,
        }
    }

    /// Its collision box turned to [dir] (0, 4, 8, 12), relative to its position.
    pub fn box_at(&self, dir: u8) -> [f64; 4] {
        rotate_box(self.collision_box, dir)
    }
}

/// A box (left, top, right, bottom) turned clockwise by [dir] (0, 4, 8, 12).
pub fn rotate_box(b: [f64; 4], dir: u8) -> [f64; 4] {
    let [l, t, r, bo] = b;
    match dir / 4 % 4 {
        1 => [-bo, l, -t, r],
        2 => [-r, -bo, -l, -t],
        3 => [t, -r, bo, -l],
        _ => [l, t, r, bo],
    }
}

/// A vector turned clockwise by [dir] (0, 4, 8, 12).
pub fn rotate(v: (f64, f64), dir: u8) -> (f64, f64) {
    let (x, y) = v;
    match dir / 4 % 4 {
        1 => (-y, x),
        2 => (-x, -y),
        3 => (y, -x),
        _ => (x, y),
    }
}

#[derive(Clone, Debug, Default)]
pub struct ItemProto {
    pub kind: String,
    pub stack: u32,
    pub fuel: f64,
    pub burnt: Option<String>,
    pub fuel_categories: Vec<String>,
    pub hidden: bool,
    pub place_result: Option<String>,
    pub module: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, Default)]
pub struct FluidProto {
    pub default: f64,
    pub max: f64,
    pub hidden: bool,
}

/// A recipe's fluids as the game sizes a crafting machine's boxes by them.
#[derive(Clone, Debug, Default)]
pub struct RecipeFluid {
    pub name: String,
    pub amount: f64,
    pub multiplier: Option<f64>,
    /// fluidbox_index: the n-th box of its kind it goes to (1-based).
    pub index: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct RecipeProto {
    pub hidden: bool,
    pub fluid_in: Vec<RecipeFluid>,
    pub fluid_out: Vec<RecipeFluid>,
}

/// The force's bonuses at one level of inserter-capacity research.
#[derive(Clone, Debug, Default)]
pub struct Bonus {
    pub inserter: f64,
    pub bulk: f64,
    pub belt: f64,
}

/// The prototypes of one game (one set of mods).
#[derive(Clone, Debug, Default)]
pub struct Protos {
    /// The mods it was read with.
    pub mods: BTreeMap<String, String>,
    pub entities: BTreeMap<String, EntityProto>,
    pub items: BTreeMap<String, ItemProto>,
    pub fluids: BTreeMap<String, FluidProto>,
    /// Virtual signals: (special, hidden).
    pub virtual_signals: BTreeMap<String, (bool, bool)>,
    pub recipes: BTreeMap<String, RecipeProto>,
    pub recipes_hidden: BTreeSet<String>,
    pub recipes_shown: BTreeSet<String>,
    /// By inserter-capacity level (index = level).
    pub bonuses: Vec<Bonus>,
}

fn fluid_list(v: Option<&Value>) -> Vec<RecipeFluid> {
    list(v)
        .iter()
        .map(|x| RecipeFluid {
            name: text(x, "name").unwrap_or_default(),
            amount: num(x, "amount").or_else(|| num(x, "amount_max")).unwrap_or(0.0),
            multiplier: num(x, "multiplier"),
            index: num(x, "index").map(|i| i as usize),
        })
        .collect()
}

impl Protos {
    /// Reads a probe file's JSON.
    pub fn from_value(v: &Value) -> Protos {
        let mut p = Protos::default();
        if let Some(Value::Object(o)) = v.get("game") {
            for (k, x) in o {
                p.mods.insert(k.clone(), x.as_str().unwrap_or("").to_string());
            }
        }
        if let Some(Value::Object(o)) = v.get("entities") {
            for (k, x) in o {
                p.entities.insert(k.clone(), EntityProto::read(k, x));
            }
        }
        if let Some(Value::Object(o)) = v.get("items") {
            for (k, x) in o {
                let mut module = BTreeMap::new();
                if let Some(Value::Object(m)) = x.get("module") {
                    for (e, f) in m {
                        if let Some(f) = f.as_f64() {
                            module.insert(e.clone(), f);
                        }
                    }
                }
                p.items.insert(
                    k.clone(),
                    ItemProto {
                        kind: text(x, "type").unwrap_or_default(),
                        stack: num(x, "stack").unwrap_or(50.0) as u32,
                        fuel: num(x, "fuel").unwrap_or(0.0),
                        burnt: text(x, "burnt"),
                        fuel_categories: names(x.get("fuel_categories")).into_iter().collect(),
                        hidden: flag(x, "hidden"),
                        place_result: text(x, "place_result"),
                        module,
                    },
                );
            }
        }
        if let Some(Value::Object(o)) = v.get("fluids") {
            for (k, x) in o {
                p.fluids.insert(
                    k.clone(),
                    FluidProto {
                        default: num(x, "default").unwrap_or(15.0),
                        max: num(x, "max").unwrap_or(100.0),
                        hidden: flag(x, "hidden"),
                    },
                );
            }
        }
        if let Some(Value::Object(o)) = v.get("virtual") {
            for (k, x) in o {
                p.virtual_signals.insert(k.clone(), (flag(x, "special"), flag(x, "hidden")));
            }
        }
        if let Some(Value::Object(o)) = v.get("recipes") {
            for (k, x) in o {
                p.recipes.insert(
                    k.clone(),
                    RecipeProto {
                        hidden: flag(x, "hidden"),
                        fluid_in: fluid_list(x.get("fluid_in")),
                        fluid_out: fluid_list(x.get("fluid_out")),
                    },
                );
            }
        }
        p.recipes_hidden = names(v.get("recipes_hidden"));
        p.recipes_shown = names(v.get("recipes_shown"));
        for b in list(v.get("bonuses")) {
            let level = num(b, "level").unwrap_or(0.0) as usize;
            if p.bonuses.len() <= level {
                p.bonuses.resize(level + 1, Bonus::default());
            }
            p.bonuses[level] = Bonus {
                inserter: num(b, "inserter").unwrap_or(0.0),
                bulk: num(b, "bulk").unwrap_or(0.0),
                belt: num(b, "belt").unwrap_or(0.0),
            };
        }
        p
    }

    /// Reads a probe file (gzipped JSON).
    pub fn read(bytes: &[u8]) -> Result<Protos> {
        let mut text = String::new();
        flate2::read::GzDecoder::new(bytes).read_to_string(&mut text).context("gunzip the prototype table")?;
        let v: Value = serde_json::from_str(&text).context("parse the prototype table")?;
        Ok(Protos::from_value(&v))
    }

    /// The built-in table for game data with these mods: Pyanodon's when any mod's name starts "py", else the base
    /// game's (with Space Age, as the check runs it).
    pub fn built_in(mods: &[String]) -> Result<Protos> {
        let py = mods.iter().any(|m| m.starts_with("py"));
        let bytes: &[u8] = if py {
            include_bytes!("../../resources/protos_py.json.gz")
        } else {
            include_bytes!("../../resources/protos_vanilla.json.gz")
        };
        Protos::read(bytes)
    }

    pub fn entity(&self, name: &str) -> Result<&EntityProto> {
        self.entities.get(name).ok_or_else(|| anyhow!("no prototype for entity {}", name))
    }

    /// The force bonuses at inserter-capacity research [level].
    pub fn bonus(&self, level: usize) -> Bonus {
        self.bonuses.get(level).or_else(|| self.bonuses.last()).cloned().unwrap_or_default()
    }
}
