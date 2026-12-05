//! Parity with the Kotlin version: game data as read (recipes after the temperature split, items, fluids, entities)
//! and the game tables it sets, for the base game, Krastorio 2 and Pyanodon. The golden files come from
//! tests/golden/src/DataDump.java (tests/golden/make.sh); this builds the same JSON and compares.
//!
//! Game data loads set process-wide tables, so the three cases run one after another in one test.

use fo_core::data::{
    game, game_constants::Flow, loader::parse_root_data, read_resource_or_file, Entity, Ingredient,
    Product, RootData,
};
use fo_core::util::jsoncmp::diff;
use serde_json::{json, Map, Value};
use std::io::Read;

fn root() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden(name: &str) -> Value {
    let f = std::fs::File::open(root().join("tests/golden").join(name)).expect("golden file");
    let mut s = String::new();
    flate2::read::GzDecoder::new(f)
        .read_to_string(&mut s)
        .expect("gzip");
    serde_json::from_str(&s).expect("json")
}

fn ingredient(i: &Ingredient) -> Value {
    json!({"type": i.type_, "name": i.name, "amount": i.amount, "fluidbox_index": i.fluidbox_index,
        "temperature": i.temperature, "minimum_temperature": i.minimum_temperature, "maximum_temperature": i.maximum_temperature})
}

fn product(p: &Product) -> Value {
    json!({"type": p.type_, "name": p.name, "amount": p.amount, "probability": p.probability, "temperature": p.temperature,
        "fluidbox_index": p.fluidbox_index, "expected": p.expected_amount(), "chance": p.chance(), "mean": p.mean_amount()})
}

fn dump(d: &RootData) -> Value {
    let g = game();
    let mut root = Map::new();
    root.insert("game_version".into(), json!(d.game_version));
    root.insert(
        "recipe_order".into(),
        json!(d.recipes.keys().collect::<Vec<_>>()),
    );
    let mut recipes = Map::new();
    for r in d.recipes.values() {
        let ae = r.allowed_effects;
        recipes.insert(
            r.name.clone(),
            json!({"name": r.name, "category": r.category, "all_categories": r.all_categories(),
                "ingredients": r.ingredients.iter().map(ingredient).collect::<Vec<_>>(),
                "products": r.products.iter().map(product).collect::<Vec<_>>(),
                "main_product": r.main_product.as_ref().map(product),
                "allowed_effects": {"consumption": ae.consumption, "speed": ae.speed, "productivity": ae.productivity, "pollution": ae.pollution, "quality": ae.quality},
                "maximum_productivity": r.maximum_productivity, "energy": r.energy, "enabled": r.enabled, "hidden": r.hidden,
                "productivity_bonus": r.productivity_bonus, "allowed_module_categories": r.allowed_module_categories, "translated_name": r.translated_name}),
        );
    }
    root.insert("recipes".into(), Value::Object(recipes));
    let mut fluid_names: Vec<&String> = d.fluids.keys().collect();
    fluid_names.sort();
    root.insert("fluid_names_sorted".into(), json!(fluid_names));
    let mut fluids = Map::new();
    for f in d.fluids.values() {
        fluids.insert(f.name.clone(), json!({"default_temperature": f.default_temperature, "max_temperature": f.max_temperature, "translated_name": f.translated_name, "fuel_value": f.fuel_value}));
    }
    root.insert("fluids".into(), Value::Object(fluids));
    root.insert(
        "item_order".into(),
        json!(d.items.keys().collect::<Vec<_>>()),
    );
    let mut items = Map::new();
    for i in d.items.values() {
        let me = i.module_effects.map(|m| json!({"consumption": m.consumption, "speed": m.speed, "productivity": m.productivity, "pollution": m.pollution, "quality": m.quality}));
        items.insert(
            i.name.clone(),
            json!({"type": i.type_, "stack_size": i.stack_size, "fuel_value": i.fuel_value, "all_fuel_categories": i.all_fuel_categories(),
                "burnt_result": i.burnt_result, "category": i.category, "flags": i.flags, "module_effects": me}),
        );
    }
    root.insert("items".into(), Value::Object(items));
    root.insert(
        "entity_order".into(),
        json!(d.entities.keys().collect::<Vec<_>>()),
    );
    let mut ents = Map::new();
    for e in d.entities.values() {
        let mut o = json!({"type": e.type_(), "width": e.width(), "height": e.height(), "module_inventory_size": e.module_inventory_size()});
        let m = o.as_object_mut().unwrap();
        match e {
            Entity::AssemblingMachine(a) | Entity::Furnace(a) => {
                m.insert("crafting_speed".into(), json!(a.crafting_speed));
                m.insert("crafting_categories".into(), json!(a.crafting_categories));
                m.insert("energy_source".into(), json!(a.energy_source));
                if matches!(e, Entity::AssemblingMachine(_)) {
                    m.insert("fixed_recipe".into(), json!(a.fixed_recipe));
                }
                m.insert(
                    "allowed_module_categories".into(),
                    json!(a.allowed_module_categories),
                );
                m.insert("energy_consumption".into(), json!(a.energy_consumption));
                m.insert("base_effect".into(), json!(a.effect_receiver.base_effect));
            }
            Entity::RocketSilo(a) => {
                m.insert("crafting_speed".into(), json!(a.crafting_speed));
                m.insert("crafting_categories".into(), json!(a.crafting_categories));
                m.insert("energy_source".into(), json!(a.energy_source));
                m.insert("fixed_recipe".into(), json!(a.fixed_recipe));
                m.insert(
                    "rocket_parts_required".into(),
                    json!(a.rocket_parts_required),
                );
            }
            Entity::Beacon(a) => {
                m.insert(
                    "distribution_effectivity".into(),
                    json!(a.distribution_effectivity),
                );
                m.insert("supply_area_distance".into(), json!(a.supply_area_distance));
                m.insert("allowed_effects".into(), json!(a.allowed_effects));
            }
            Entity::Boiler(_) => {}
        }
        ents.insert(e.name().to_string(), o);
    }
    root.insert("entities".into(), Value::Object(ents));

    let mut t = Map::new();
    let tiers: Map<String, Value> = g
        .belt_tiers
        .values()
        .map(|b| (b.key.clone(), json!({"belt": b.belt, "underground": b.underground, "splitter": b.splitter, "gap": b.max_underground_gap, "throughput": b.throughput})))
        .collect();
    t.insert("belt_tiers".into(), Value::Object(tiers));
    t.insert(
        "belt_tier_order".into(),
        json!(g.belt_tiers.keys().collect::<Vec<_>>()),
    );
    let inss: Map<String, Value> = g
        .inserters
        .values()
        .map(|i| (i.name.clone(), json!({"reach": i.reach, "filterable": i.filterable, "base_rate": i.base_rate, "bulk": i.bulk, "tier_cost": i.tier_cost, "filter_slots": i.filter_slots})))
        .collect();
    t.insert("inserters".into(), Value::Object(inss));
    t.insert(
        "inserter_order".into(),
        json!(g.inserters.keys().collect::<Vec<_>>()),
    );
    let poles: Map<String, Value> = g
        .poles
        .values()
        .map(|p| {
            (
                p.name.clone(),
                json!({"size": p.size, "supply_half": p.supply_half, "wire_reach": p.wire_reach}),
            )
        })
        .collect();
    t.insert("poles".into(), Value::Object(poles));
    t.insert("roboport".into(), json!(g.roboport.name));
    let sizes: Map<String, Value> = g
        .machine_sizes
        .iter()
        .map(|(k, v)| (k.clone(), json!([v.0, v.1])))
        .collect();
    t.insert("machine_sizes".into(), Value::Object(sizes));
    t.insert("supported_machines".into(), json!(g.supported_machines));
    t.insert("made_temperatures".into(), json!(g.made_temperatures));
    let mut voids = Map::new();
    for f in &fluid_names {
        if let Some(v) = g.fluid_void(f) {
            voids.insert((*f).clone(), json!([v.0, v.1]));
        }
    }
    t.insert("fluid_voids".into(), Value::Object(voids));
    let mut machines = Map::new();
    for (m, sz) in &g.machine_sizes {
        let conns: Vec<Value> = g
            .base_fluid_connections(m)
            .iter()
            .map(|c| json!({"flow": if c.flow == Flow::Input { "INPUT" } else { "OUTPUT" }, "index": c.index, "dx": c.dx, "dy": c.dy, "side": c.side.name()}))
            .collect();
        let tile = |t: Option<fo_core::geom::Tile>| t.map(|t| json!([t.x, t.y]));
        machines.insert(
            m.clone(),
            json!({"takes_recipe": g.takes_recipe(m), "launches": g.launches(m), "connections": conns, "only_with_fluid": g.connections_only_with_fluid_recipe(m),
                "fuel_input": g.fuel_input_index(m), "result_tile": tile(g.result_tile(m, sz.0, sz.1, 0, 0, 0, false)),
                "result_tile_r1m": tile(g.result_tile(m, sz.0, sz.1, 10, 20, 1, true))}),
        );
    }
    t.insert("machines".into(), Value::Object(machines));
    root.insert("tables".into(), Value::Object(t));

    let mut boxes = Map::new();
    for r in d.recipes.values() {
        let fluid = r.ingredients.iter().any(|i| i.is_fluid())
            || r.products.iter().any(|p| p.type_ == "fluid");
        if !fluid {
            continue;
        }
        let mut per = Map::new();
        let cats = r.all_categories();
        for e in d.entities.values() {
            let mc = d.crafting_categories(e.name());
            if !mc.iter().any(|c| cats.contains(&c.as_str())) {
                continue;
            }
            let (i, o) = d.fluid_boxes(r, Some(e.name()));
            per.insert(e.name().to_string(), json!([i, o]));
        }
        let (i, o) = d.fluid_boxes(r, None);
        per.insert(String::new(), json!([i, o]));
        boxes.insert(r.name.clone(), Value::Object(per));
    }
    root.insert("fluid_boxes".into(), Value::Object(boxes));
    Value::Object(root)
}

fn check(file: &str, golden_name: &str) {
    let path = if file.contains('/') {
        root().join(file).to_string_lossy().to_string()
    } else {
        file.to_string()
    };
    let d = parse_root_data(&read_resource_or_file(&path).expect("data")).expect("parse");
    fo_core::data::game_constants::register(&d);
    let mine = dump(&d);
    let theirs = golden(golden_name);
    // (Guards against an empty or truncated golden file passing by default.)
    let n = theirs["recipe_order"]
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    assert!(
        n > 100 && n == d.recipes.len(),
        "{}: {} recipes in the golden file, {} here",
        file,
        n,
        d.recipes.len()
    );
    assert_eq!(
        theirs["fluid_boxes"].as_object().map(|o| o.len()),
        mine["fluid_boxes"].as_object().map(|o| o.len())
    );
    let diffs = diff(&theirs, &mine, 0.0, 40);
    assert!(
        diffs.is_empty(),
        "{}: {} difference(s), first ones:\n{}",
        file,
        diffs.len(),
        diffs.join("\n")
    );
}

#[test]
fn game_data_matches_kotlin() {
    check("recipes.json", "data_recipes.json.gz");
    check("data/krastorio2.json", "data_krastorio2.json.gz");
    check("data/pyanodon.json", "data_pyanodon.json.gz");
}
