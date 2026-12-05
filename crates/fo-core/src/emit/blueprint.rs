//! Port of src/main/kotlin/emit/Blueprint.kt: Factorio 2.0 blueprints, from and to layouts.
//!
//! Written: nulls left out, every other field present (as the Kotlin version wrote them). Read: unknown keys ignored
//! (blueprints the game exports have many this tool does not use).

use super::encode::{compress_and_encode, decode_to_json};
use crate::config::RunConfiguration;
use crate::data::game_constants::{self as gc, GameTables};
use crate::data::{game, game_name, temperature_of};
use crate::geom::{CircuitCondition, Dir, GroundTile, Kind, Layout, PlacedEntity};
use crate::util::json;
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlueprintRoot {
    pub blueprint: Blueprint,
}

fn blueprint_item() -> String {
    "blueprint".into()
}
fn blueprint_version() -> i64 {
    gc::BLUEPRINT_VERSION
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blueprint {
    #[serde(default = "blueprint_item")]
    pub item: String,
    pub label: String,
    #[serde(default)]
    pub icons: Vec<BpIcon>,
    #[serde(default)]
    pub entities: Vec<BpEntity>,
    /// [entity_a, connector_a, entity_b, connector_b]; 5 is a pole's copper connector. Top level in 2.0.
    #[serde(default)]
    pub wires: Vec<Vec<i32>>,
    /// Floor tiles; left out when there are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Vec<BpTile>>,
    #[serde(default = "blueprint_version")]
    pub version: i64,
}

/// A floor tile; its position is the tile's top-left corner (entity positions are centres).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpTile {
    pub name: String,
    pub position: BpTilePosition,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpTilePosition {
    pub x: i32,
    pub y: i32,
}

/// 2.0 signals have no "type" for items.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpSignal {
    pub name: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpIcon {
    pub signal: BpSignal,
    pub index: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpPosition {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpItemFilter {
    pub index: i32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparator: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BpEntity {
    pub entity_number: i32,
    pub name: String,
    pub position: BpPosition,
    /// 16-way; left out when north.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<i32>,
    /// "input" or "output" for underground belts and loaders.
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_quality: Option<String>,
    /// The entity's own quality (left out when normal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub infinity_settings: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_filters: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<BpItemFilter>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_mode: Option<String>,
    /// A requester chest's requests: {sections: [{index, filters: [{index, name, quality, comparator, count}]}]}.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_filters: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bar: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mirror: Option<bool>,
    /// Circuit settings; for a crafting machine its enable condition.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_behavior: Option<Map<String, Value>>,
    /// Item requests: modules into slots, [{id: {name}, items: {in_inventory: [{inventory, stack}]}}], stacks 0-based;
    /// inventory 1 for a beacon, 4 for a crafting machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Value>>,
    /// Script data the game keeps with the entity: a furnace-type machine's planned recipe (the game takes none
    /// there).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Map<String, Value>>,
}

impl BpEntity {
    fn new(entity_number: i32, name: String, position: BpPosition) -> Self {
        BpEntity {
            entity_number,
            name,
            position,
            direction: None,
            type_: None,
            recipe: None,
            recipe_quality: None,
            quality: None,
            infinity_settings: None,
            use_filters: None,
            filters: None,
            filter_mode: None,
            request_filters: None,
            bar: None,
            mirror: None,
            control_behavior: None,
            items: None,
            tags: None,
        }
    }
}

/// Quality of what a blueprint places: crafting machines, beacons, and the modules in either. Everything else is
/// normal.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildQuality {
    pub machines: String,
    pub beacons: String,
    pub modules: String,
    /// The pipe entities built for the layout's pipes (fluids.pipe, fluids.pipe_to_ground).
    pub pipe: String,
    pub pipe_to_ground: String,
}

impl Default for BuildQuality {
    fn default() -> Self {
        BuildQuality {
            machines: "normal".into(),
            beacons: "normal".into(),
            modules: "normal".into(),
            pipe: gc::PIPE.into(),
            pipe_to_ground: gc::PIPE_TO_GROUND.into(),
        }
    }
}

impl RunConfiguration {
    /// Quality of the machines, beacons and modules a blueprint of this job places ([quality] is the machines').
    pub fn build_quality(&self) -> BuildQuality {
        BuildQuality {
            machines: self.quality.clone(),
            beacons: self.beacons.as_ref().map(|b| b.quality.clone()).unwrap_or_else(|| "normal".into()),
            modules: self.module_quality().to_string(),
            pipe: self.fluids.pipe.clone(),
            pipe_to_ground: self.fluids.pipe_to_ground.clone(),
        }
    }
}

/// An item or recipe of a quality: "name@quality" (quality production), else normal. The game's name and the
/// quality, none for normal.
pub fn split_quality(name: &str) -> (String, Option<String>) {
    match name.find('@') {
        None => (game_name(name).to_string(), None),
        Some(i) => (game_name(&name[..i]).to_string(), Some(name[i + 1..].to_string())),
    }
}

/// [name] at [quality] (normal: the plain name).
pub fn with_quality(name: &str, quality: Option<&str>) -> String {
    match quality {
        None | Some("normal") => name.to_string(),
        Some(q) => format!("{}@{}", name, q),
    }
}

fn has_direction(k: Kind) -> bool {
    !matches!(
        k,
        Kind::Chest
            | Kind::Pole
            | Kind::Beacon
            | Kind::InfinityChest
            | Kind::InfinityPipe
            | Kind::Pipe
            | Kind::Roboport
    )
}

/// A filter by the game's name ("stone#byproduct" is stone).
fn filter(i: i32, item: &str) -> BpItemFilter {
    let (n, ql) = split_quality(item);
    let comparator = ql.as_ref().map(|_| "=".to_string());
    BpItemFilter { index: i, name: game_name(&n).to_string(), quality: ql, comparator }
}

fn obj(v: Value) -> Map<String, Value> {
    match v {
        Value::Object(m) => m,
        _ => unreachable!("an object"),
    }
}

/// Layout -> 2.0 blueprint. Entity numbers are layout index + 1.
pub fn to_blueprint(layout: &Layout, q: &BuildQuality) -> Blueprint {
    let g = game();
    to_blueprint_in(&g, layout, q)
}

pub fn to_blueprint_in(g: &GameTables, layout: &Layout, q: &BuildQuality) -> Blueprint {
    let entities = layout.entities.iter().enumerate().map(|(i, e)| entity(g, i, e, q)).collect();
    let icon = layout
        .entities
        .iter()
        .find(|e| e.kind == Kind::Machine)
        .and_then(|e| e.recipe.clone())
        .or_else(|| layout.entities.first().map(|e| e.name.clone()));
    let mut wires: Vec<Vec<i32>> = layout
        .wires
        .iter()
        .map(|&(a, b)| vec![a.min(b) as i32 + 1, gc::WIRE_POLE_COPPER, a.max(b) as i32 + 1, gc::WIRE_POLE_COPPER])
        .collect();
    wires.extend(layout.circuit_wires.iter().map(|&(a, b, c)| vec![a.min(b) as i32 + 1, c, a.max(b) as i32 + 1, c]));
    Blueprint {
        item: blueprint_item(),
        label: layout.label.clone(),
        icons: icon.map(|n| vec![BpIcon { signal: BpSignal { name: n, type_: None }, index: 1 }]).unwrap_or_default(),
        entities,
        wires,
        tiles: if layout.tiles.is_empty() {
            None
        } else {
            Some(
                layout
                    .tiles
                    .iter()
                    .map(|t| BpTile { name: t.name.clone(), position: BpTilePosition { x: t.x, y: t.y } })
                    .collect(),
            )
        },
        version: gc::BLUEPRINT_VERSION,
    }
}

fn entity(g: &GameTables, i: usize, e: &PlacedEntity, q: &BuildQuality) -> BpEntity {
    let name = match e.kind {
        Kind::Pipe => q.pipe.clone(),
        Kind::PipeUg => q.pipe_to_ground.clone(),
        _ => e.name.clone(),
    };
    let pos = BpPosition { x: e.x as f64 + e.w as f64 / 2.0, y: e.y as f64 + e.h as f64 / 2.0 };
    let mut b = BpEntity::new(i as i32 + 1, name, pos);
    // A storage tank has two orientations: north (as south) and east (as west).
    b.direction = if e.kind == Kind::Tank {
        if e.dir.axis() == 0 {
            Some(Dir::E.value16())
        } else {
            None
        }
    } else {
        Some(e.dir.value16()).filter(|&v| v != 0 && has_direction(e.kind))
    };
    b.type_ = match e.kind {
        Kind::UgIn | Kind::LoaderIn => Some("input".into()),
        Kind::UgOut | Kind::LoaderOut => Some("output".into()),
        _ => None,
    };
    let takes = g.takes_recipe(&e.name);
    if let Some(r) = &e.recipe {
        if takes {
            let (n, ql) = split_quality(r);
            b.recipe = Some(n);
            // The quality of what the recipe makes (and takes): normal unless it is a quality variant.
            b.recipe_quality = Some(ql.unwrap_or_else(|| "normal".into()));
        } else if e.kind == Kind::Machine {
            // A furnace-type machine picks its recipe from what it is given: the plan's goes along as a tag, for
            // scripts (the in-game check knows from it what an empty one is waiting for).
            b.tags = Some(obj(json!({ "recipe": game_name(&split_quality(r).0) })));
        }
    }
    b.quality = match e.kind {
        Kind::Machine => Some(&q.machines),
        Kind::Beacon => Some(&q.beacons),
        _ => None,
    }
    .filter(|s| s.as_str() != "normal")
    .cloned();
    b.mirror = if e.mirror { Some(true) } else { None };
    b.infinity_settings = match e.kind {
        // Without an item the chest deletes whatever it is given (test-mode output void).
        Kind::InfinityChest => Some(match &e.item {
            None => obj(json!({ "remove_unfiltered_items": true })),
            Some(item) => {
                let (n, ql) = split_quality(item);
                let mut f = Map::new();
                f.insert("index".into(), json!(1));
                f.insert("name".into(), json!(n));
                if let Some(ql) = ql {
                    f.insert("quality".into(), json!(ql));
                }
                f.insert("count".into(), json!(50));
                f.insert("mode".into(), json!("exactly"));
                obj(json!({ "remove_unfiltered_items": true, "filters": [Value::Object(f)] }))
            }
        }),
        Kind::InfinityPipe => e.fluid.as_ref().map(|fluid| {
            let mut m = Map::new();
            m.insert("name".into(), json!(game_name(fluid)));
            // Its own temperature, or the one temperature the fluid is ever made at (see made_temperatures).
            if let Some(t) = temperature_of(fluid).or_else(|| g.made_temperatures.get(fluid.as_str()).copied()) {
                m.insert("temperature".into(), json!(t));
            }
            if let Some(k) = e.keep_at_most {
                m.insert("percentage".into(), json!(k));
                m.insert("mode".into(), json!("at-most"));
            } else if e.drain {
                m.insert("percentage".into(), json!(0.0));
                m.insert("mode".into(), json!("exactly"));
            } else {
                m.insert("percentage".into(), json!(1.0));
                m.insert("mode".into(), json!("at-least"));
            }
            m
        }),
        _ => None,
    };
    // Filters leave out the quality, so they match an item of any quality.
    let ins = e.kind == Kind::Inserter;
    if ins && (e.item.is_some() || e.blacklist.is_some() || e.whitelist.is_some()) {
        b.use_filters = Some(true);
    }
    b.filters = match (&e.item, &e.blacklist, &e.whitelist) {
        (Some(item), _, _) if (e.kind == Kind::Chest && e.request.is_none()) || ins => Some(vec![filter(1, item)]),
        (_, Some(bl), _) if ins => Some(bl.iter().enumerate().map(|(i, it)| filter(i as i32 + 1, it)).collect()),
        (_, _, Some(wl)) if ins => Some(wl.iter().enumerate().map(|(i, it)| filter(i as i32 + 1, it)).collect()),
        _ => None,
    };
    b.bar = if e.kind == Kind::Chest { e.bar } else { None };
    if let (Kind::Chest, Some(count), Some(item)) = (e.kind, e.request, &e.item) {
        let (n, ql) = split_quality(item);
        b.request_filters = Some(obj(json!({ "sections": [{ "index": 1, "filters": [{
            "index": 1, "name": n, "quality": ql.unwrap_or_else(|| "normal".into()), "comparator": "=", "count": count
        }] }] })));
    }
    // A blacklist filter: takes everything but the listed items.
    if ins && e.item.is_none() && e.blacklist.is_some() {
        b.filter_mode = Some("blacklist".into());
    }
    let modules = e.modules.as_deref().unwrap_or_default();
    let seeds = e.seeds.as_deref().unwrap_or_default();
    if !modules.is_empty() || !seeds.is_empty() {
        let inv = if e.kind == Kind::Beacon { gc::BEACON_MODULE_INVENTORY } else { gc::MACHINE_MODULE_INVENTORY };
        let mut items = Vec::new();
        // Seeds into the machine's input slots, for construction bots to bring once (plan loop seeds).
        for (item, stack, count) in seeds {
            items.push(json!({ "id": { "name": item }, "items": { "in_inventory": [
                { "inventory": gc::MACHINE_INPUT_INVENTORY, "stack": stack, "count": count }
            ] } }));
        }
        let mut by_module: indexmap::IndexMap<&str, Vec<usize>> = indexmap::IndexMap::new();
        for (slot, m) in modules.iter().enumerate() {
            by_module.entry(m.as_str()).or_default().push(slot);
        }
        for (module, stacks) in by_module {
            let mut id = Map::new();
            id.insert("name".into(), json!(module));
            if q.modules != "normal" {
                id.insert("quality".into(), json!(q.modules));
            }
            let inv_list: Vec<Value> = stacks.iter().map(|st| json!({ "inventory": inv, "stack": st })).collect();
            items.push(json!({ "id": Value::Object(id), "items": { "in_inventory": inv_list } }));
        }
        b.items = Some(items);
    }
    if e.circuit.is_some() || e.read_belt || e.read_contents || e.logistic.is_some() {
        let mut cb = Map::new();
        if let Some(c) = &e.logistic {
            cb.insert("connect_to_logistic_network".into(), json!(true));
            cb.insert(
                "logistic_condition".into(),
                json!({
                    "first_signal": { "type": if c.fluid { "fluid" } else { "item" }, "name": game_name(&c.signal) },
                    "constant": c.constant,
                    "comparator": c.comparator,
                }),
            );
        }
        if let Some(c) = &e.circuit {
            // 2.0's key (checked in game: a machine built from "circuit_enable_disable" ignores its condition).
            cb.insert("circuit_enabled".into(), json!(true));
            let mut sig = Map::new();
            if c.fluid {
                sig.insert("type".into(), json!("fluid"));
            }
            sig.insert("name".into(), json!(game_name(&c.signal)));
            cb.insert(
                "circuit_condition".into(),
                json!({ "first_signal": Value::Object(sig), "constant": c.constant, "comparator": c.comparator }),
            );
        }
        // Read contents, mode 2: what the whole belt holds (0 pulse, 1 this belt only).
        if e.read_belt {
            cb.insert("circuit_read_hand_contents".into(), json!(true));
            cb.insert("circuit_contents_read_mode".into(), json!(2));
        }
        // A machine's contents without the craft in hand (checked in game 2.1: the default counts it in).
        if e.read_contents {
            cb.insert("read_contents".into(), json!(true));
            cb.insert("include_in_crafting".into(), json!(false));
        }
        b.control_behavior = Some(cb);
    }
    b
}

/// A JSON primitive's text as kotlinx gives it (`jsonPrimitive.content`): a string's value, a number's or a
/// boolean's literal, "null" for null; none for an object or array.
fn content(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        Value::Null => Some("null".into()),
        _ => None,
    }
}

/// Kotlin's `content.toIntOrNull()`: an integer literal (or a string holding one) in Int's range.
fn content_int(v: Option<&Value>) -> Option<i32> {
    match v? {
        Value::Number(n) => n.as_i64().and_then(|x| i32::try_from(x).ok()),
        Value::String(s) => s.parse().ok(),
        _ => None,
    }
}

fn content_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn get<'a>(m: &'a Map<String, Value>, k: &str) -> Option<&'a Value> {
    m.get(k)
}

fn first_obj(v: Option<&Value>) -> Option<&Map<String, Value>> {
    v?.as_array()?.first()?.as_object()
}

/// A requester chest's first request: item (with quality) and count.
fn request_of(b: &BpEntity) -> Option<(String, i32)> {
    let sections = b.request_filters.as_ref()?.get("sections");
    let f = first_obj(first_obj(sections)?.get("filters"))?;
    let name = content(f.get("name"))?;
    Some((with_quality(&name, content(f.get("quality")).as_deref()), content_int(f.get("count")).unwrap_or(0)))
}

fn condition(cb: Option<&Map<String, Value>>, key: &str) -> Option<CircuitCondition> {
    let c = cb?.get(key)?.as_object()?;
    let sig = c.get("first_signal")?.as_object()?;
    Some(CircuitCondition::new(
        content(sig.get("name"))?,
        content(c.get("comparator")).unwrap_or_else(|| "<".into()),
        content_int(c.get("constant")).unwrap_or(0),
        content(sig.get("type")).as_deref() == Some("fluid"),
    ))
}

fn filter_names(b: &BpEntity) -> Option<Vec<String>> {
    b.filters.as_ref().map(|fs| fs.iter().map(|f| with_quality(&f.name, f.quality.as_deref())).collect())
}

/// 2.0 blueprint -> layout. Inverse of [to_blueprint] for the entity types this tool emits.
pub fn to_layout(bp: &Blueprint, w: i32, h: i32) -> Result<Layout> {
    let g = game();
    to_layout_in(&g, bp, w, h)
}

pub fn to_layout_in(g: &GameTables, bp: &Blueprint, w: i32, h: i32) -> Result<Layout> {
    let mut sorted: Vec<&BpEntity> = bp.entities.iter().collect();
    sorted.sort_by_key(|b| b.entity_number);
    let mut list = Vec::with_capacity(sorted.len());
    for b in &sorted {
        let kind = PlacedEntity::try_kind_of(&b.name, b.type_.as_deref())
            .ok_or_else(|| anyhow!("Unknown entity '{}'", b.name))?;
        let d16 = b.direction.unwrap_or(0);
        let dir = Dir::try_from16(d16).ok_or_else(|| anyhow!("Direction {} is not cardinal", d16))?;
        let (ew, eh) = PlacedEntity::default_size_in(g, &b.name, kind, dir);
        let name = if gc::PIPE_ALIASES.contains(&b.name.as_str()) {
            gc::PIPE.to_string()
        } else if gc::PIPE_TO_GROUND_ALIASES.contains(&b.name.as_str()) {
            gc::PIPE_TO_GROUND.to_string()
        } else {
            b.name.clone()
        };
        let x = (b.position.x - ew as f64 / 2.0 + 1e-6).floor() as i32;
        let y = (b.position.y - eh as f64 / 2.0 + 1e-6).floor() as i32;
        let mut e = PlacedEntity::new(name, kind, x, y, dir);
        e.recipe = b.recipe.as_ref().map(|r| with_quality(r, b.recipe_quality.as_deref()));
        let inf = b.infinity_settings.as_ref();
        let use_filters = b.use_filters == Some(true);
        let blacklist_mode = b.filter_mode.as_deref() == Some("blacklist");
        let n_filters = b.filters.as_ref().map_or(0, |f| f.len());
        e.item = match kind {
            Kind::InfinityChest => inf.and_then(|s| first_obj(s.get("filters"))).and_then(|f| content(f.get("name"))),
            Kind::Chest => b
                .filters
                .as_ref()
                .and_then(|f| f.first())
                .map(|f| with_quality(&f.name, f.quality.as_deref()))
                .or_else(|| request_of(b).map(|r| r.0)),
            Kind::Inserter if use_filters && !blacklist_mode && n_filters <= 1 => {
                b.filters.as_ref().and_then(|f| f.first()).map(|f| with_quality(&f.name, f.quality.as_deref()))
            }
            _ => None,
        };
        if kind == Kind::InfinityPipe {
            e.fluid = inf.and_then(|s| content(get(s, "name")));
            e.drain = inf.is_some_and(|s| {
                content(get(s, "mode")).as_deref() == Some("exactly") && content_f64(get(s, "percentage")) == Some(0.0)
            });
        }
        if kind == Kind::Inserter && use_filters {
            if blacklist_mode {
                e.blacklist = filter_names(b);
            } else if n_filters > 1 {
                e.whitelist = filter_names(b);
            }
        }
        e.mirror = b.mirror == Some(true);
        e.w = ew;
        e.h = eh;
        let cb = b.control_behavior.as_ref();
        e.circuit = condition(cb, "circuit_condition");
        e.read_belt = kind.belt_family()
            && content(cb.and_then(|c| c.get("circuit_read_hand_contents"))).as_deref() == Some("true");
        e.read_contents =
            kind == Kind::Machine && content(cb.and_then(|c| c.get("read_contents"))).as_deref() == Some("true");
        e.logistic = condition(cb, "logistic_condition");
        if kind == Kind::Chest {
            e.request = request_of(b).map(|r| r.1);
            e.bar = b.bar;
        }
        // Requested stacks: a crafting machine's input slots hold seeds (item, stack, count), any other inventory its
        // or a beacon's modules. (The Kotlin version read seeds as modules too.)
        let mut slots: BTreeMap<i32, String> = BTreeMap::new();
        let mut seeds: Vec<(String, i32, i32)> = Vec::new();
        for r in b.items.iter().flatten() {
            let Some(o) = r.as_object() else { continue };
            let Some(name) = content(o.get("id").and_then(|i| i.as_object()).and_then(|i| i.get("name"))) else {
                continue;
            };
            let stacks = o.get("items").and_then(|i| i.as_object()).and_then(|i| i.get("in_inventory"));
            for st in stacks.and_then(|s| s.as_array()).into_iter().flatten() {
                let st = st.as_object();
                let Some(k) = content_int(st.and_then(|s| s.get("stack"))) else { continue };
                let inv = content_int(st.and_then(|s| s.get("inventory")));
                if kind == Kind::Machine && inv == Some(gc::MACHINE_INPUT_INVENTORY) {
                    let count = content_int(st.and_then(|s| s.get("count"))).unwrap_or(1);
                    seeds.push((name.clone(), k, count));
                } else {
                    slots.insert(k, name.clone());
                }
            }
        }
        e.modules = if slots.is_empty() { None } else { Some(slots.into_values().collect()) };
        e.seeds = if seeds.is_empty() { None } else { Some(seeds) };
        list.push(e);
    }
    let number_to_index: HashMap<i32, usize> = sorted.iter().enumerate().map(|(i, b)| (b.entity_number, i)).collect();
    let index = |n: i32| {
        number_to_index.get(&n).copied().ok_or_else(|| anyhow!("A wire to entity {}, which is not in the blueprint", n))
    };
    let mut wires = Vec::new();
    let mut circuit = Vec::new();
    for wr in bp.wires.iter().filter(|w| w.len() == 4) {
        if wr[1] == gc::WIRE_POLE_COPPER && wr[3] == gc::WIRE_POLE_COPPER {
            wires.push((index(wr[0])?, index(wr[2])?));
        }
    }
    for wr in bp.wires.iter().filter(|w| w.len() == 4) {
        if wr[1] == wr[3] && (wr[1] == gc::WIRE_RED || wr[1] == gc::WIRE_GREEN) {
            circuit.push((index(wr[0])?, index(wr[2])?, wr[1]));
        }
    }
    Ok(Layout {
        w,
        h,
        entities: list,
        wires,
        label: bp.label.clone(),
        tiles: bp
            .tiles
            .as_ref()
            .map(|ts| {
                ts.iter().map(|t| GroundTile { name: t.name.clone(), x: t.position.x, y: t.position.y }).collect()
            })
            .unwrap_or_default(),
        circuit_wires: circuit,
    })
}

impl Blueprint {
    /// The blueprint's JSON as the game reads it ({"blueprint": {...}}, one line).
    pub fn to_json(&self) -> String {
        json::compact(&BlueprintRoot { blueprint: self.clone() })
    }

    /// Reads blueprint JSON ({"blueprint": {...}}); unknown keys are ignored.
    pub fn from_json(text: &str) -> Result<Blueprint> {
        Ok(json::read::<BlueprintRoot>(text)?.blueprint)
    }
}

pub fn encode_blueprint(bp: &Blueprint) -> String {
    compress_and_encode(&bp.to_json())
}

pub fn decode_blueprint(s: &str) -> Result<Blueprint> {
    Blueprint::from_json(&decode_to_json(s)?)
}

impl Layout {
    pub fn to_blueprint(&self, q: &BuildQuality) -> Blueprint {
        to_blueprint(self, q)
    }

    pub fn to_blueprint_string(&self, q: &BuildQuality) -> String {
        encode_blueprint(&self.to_blueprint(q))
    }
}
