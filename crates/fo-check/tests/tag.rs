//! Tagging for the factory-flow mod and the flow combinators, and merging the check's built copy, on small hand-made
//! blueprints.

mod common;

use common::scratch;
use fo_check::tag::{
    carriers, decode, encode, loops, merge_built, overflow_ports, recipes_for, tag, tag_blueprint, tag_run, Recipes,
    TagArgs,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;

fn ent(n: i64, name: &str, x: f64, y: f64) -> Value {
    json!({"entity_number": n, "name": name, "position": {"x": x, "y": y}})
}

fn with(mut e: Value, k: &str, v: Value) -> Value {
    e[k] = v;
    e
}

/// Gears and red science in assemblers, a furnace with no recipe, a belt at a by-product's port, an inserter into a
/// chest at a local sink, a provider chest of a robot link.
fn blueprint() -> Value {
    json!({"blueprint": {"item": "blueprint", "entities": [
        with(ent(1, "assembling-machine-2", 1.5, 1.5), "recipe", json!("iron-gear-wheel")),
        with(ent(2, "assembling-machine-2", 5.5, 1.5), "recipe", json!("automation-science-pack")),
        ent(3, "electric-furnace", 9.5, 1.5),
        ent(4, "transport-belt", 12.5, 0.5),
        ent(5, "inserter", 1.5, 4.5),
        ent(6, "wooden-chest", 1.5, 5.5),
        ent(7, "passive-provider-chest", 14.5, 3.5),
        ent(8, "transport-belt", 12.5, 2.5)
    ], "wires": []}})
}

fn machine(recipe: &str, kind: &str, crafts: f64, demand: Value) -> Value {
    json!({"recipe": recipe, "machine": kind, "crafts": crafts, "product": recipe, "products": {recipe: crafts},
           "demand": demand})
}

fn plan() -> Value {
    json!({"machines": [
        machine("iron-gear-wheel", "assembling-machine-2", 0.5, json!({"iron-plate": 1.0})),
        machine("iron-gear-wheel", "assembling-machine-2", 0.3, json!({"iron-plate": 0.6})),
        machine("automation-science-pack", "assembling-machine-2", 0.1,
                json!({"iron-gear-wheel": 0.1, "copper-plate": 0.1})),
        machine("iron-plate", "electric-furnace", 0.3, json!({"iron-ore": 0.3})),
        machine("stone-brick", "electric-furnace", 0.2, json!({"stone": 0.4}))
    ], "terminals": [{"role": "CONSUMER", "item": "iron-gear-wheel"}]})
}

fn ports() -> Value {
    json!({"outputs": [
        {"item": "automation-science-pack", "x": 12, "y": 2, "rate": 0.1},
        {"item": "stone-brick", "x": 12, "y": 0, "rate": 0},
        {"item": "iron-gear-wheel", "x": 20, "y": 20, "rate": 0.2},
        {"item": "wood", "x": 1, "y": 3, "rate": 0, "local": true},
        {"item": "steam", "x": 0, "y": 0, "rate": 0, "fluid": true}
    ], "inputs": [], "bots": {"providers": [{"item": "iron-plate", "x": 14, "y": 3}]}})
}

fn recipes() -> Recipes {
    [("automation-science-pack", "automation-science-pack"), ("iron-gear-wheel", "iron-gear-wheel")]
        .into_iter()
        .map(|(r, p)| (r.to_string(), vec![p.to_string()]))
        .collect()
}

fn set(xs: &[&str]) -> BTreeSet<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

fn flow(bp: &Value, n: usize) -> &Value {
    &bp["blueprint"]["entities"][n]["tags"]["flow"]
}

#[test]
fn machines_ports_sinks_and_robot_links_are_tagged() {
    let mut bp = blueprint();
    let targets = set(&["automation-science-pack"]);
    let (machines, ends) = tag(&mut bp, &plan(), &ports(), &targets, &recipes(), None);
    assert_eq!((machines, ends), (3, 1));
    // Intake and crafts are the means over the recipe's machines.
    assert_eq!(*flow(&bp, 0), json!({"take": {"iron-plate": 0.8}, "purpose": ["iron-gear-wheel"], "crafts": 0.4}));
    assert_eq!(
        *flow(&bp, 1),
        json!({"take": {"iron-gear-wheel": 0.1, "copper-plate": 0.1}, "purpose": ["automation-science-pack"],
               "crafts": 0.1, "target": true})
    );
    // A furnace without a recipe gets the plan's recipes for furnaces to pick from.
    let c = &flow(&bp, 2)["candidates"];
    assert_eq!(c.as_object().unwrap().keys().collect::<Vec<_>>(), ["iron-plate", "stone-brick"]);
    assert_eq!(c["stone-brick"]["take"], json!({"stone": 0.4}));
    // The 0/s by-product's belt; not the target's port, nor a port with no belt on its tile, nor a fluid.
    assert_eq!(*flow(&bp, 3), json!({"overflow": "stone-brick"}));
    assert_eq!(bp["blueprint"]["entities"][7].get("tags"), None);
    assert_eq!(*flow(&bp, 4), json!({"sink": "wood"}));
    assert_eq!(bp["blueprint"]["entities"][5].get("tags"), None);
    assert_eq!(*flow(&bp, 6), json!({"bot": "iron-plate"}));
    // Without game data, nothing is known to make a target.
    let mut bp = blueprint();
    tag(&mut bp, &plan(), &ports(), &targets, &Recipes::new(), None);
    assert_eq!(flow(&bp, 1).get("target"), None);
}

#[test]
fn overflow_ports_are_by_products_and_items_used_inside() {
    let p = ports();
    let items: Vec<&str> = overflow_ports(&plan(), &p, &set(&["automation-science-pack"]))
        .iter()
        .map(|o| o["item"].as_str().unwrap())
        .collect();
    assert_eq!(items, ["stone-brick", "iron-gear-wheel", "wood"]);
    // A target is never an overflow, even at 0/s.
    let items = overflow_ports(&plan(), &p, &set(&["stone-brick", "iron-gear-wheel", "wood"]));
    assert!(items.is_empty());
}

#[test]
fn loop_users_inside_and_outside() {
    // a makes x from y, b makes y from x (a loop), c makes z from x: x's own loop is b, c takes what it leaves.
    let m = |r: &str, d: &str, p: &str| json!({"recipe": r, "demand": {d: 1.0}, "products": {p: 1.0}});
    let pl = json!({"machines": [m("a", "y", "x"), m("b", "x", "y"), m("c", "x", "z")]});
    let (inside, outside) = loops(&pl, &json!({}), None, &BTreeSet::new());
    assert_eq!(inside.get("x"), Some(&set(&["b"])));
    assert_eq!(outside.get("x"), Some(&set(&["c"])));
    assert_eq!(inside.len(), 1, "y has users of one kind only: {inside:?}");
    let mut bp = json!({"blueprint": {"entities": [
        with(ent(1, "assembler", 0.5, 0.5), "recipe", json!("b")),
        with(ent(2, "assembler", 4.5, 0.5), "recipe", json!("c"))]}});
    tag(&mut bp, &pl, &json!({}), &BTreeSet::new(), &Recipes::new(), None);
    assert_eq!(flow(&bp, 0)["loop_in"], json!(["x"]));
    assert_eq!(flow(&bp, 1)["loop_out"], json!(["x"]));
    // A barrel going round between filling and emptying is a loop carrier; a machine taking it says so.
    let pl = json!({"seedCarriers": ["barrel"], "machines": [
        {"recipe": "fill", "demand": {"barrel": 1.0, "water": 50.0}, "products": {"water-barrel": 1.0}},
        {"recipe": "empty", "demand": {"water-barrel": 1.0}, "products": {"barrel": 1.0, "water": 50.0}}]});
    let c = carriers(&pl);
    assert!(c.contains("barrel") && c.contains("water-barrel"), "{c:?}");
    let mut bp = json!({"blueprint": {"entities": [with(ent(1, "assembler", 0.5, 0.5), "recipe", json!("fill"))]}});
    tag(&mut bp, &pl, &json!({}), &BTreeSet::new(), &Recipes::new(), None);
    assert_eq!(flow(&bp, 0)["carriers"], json!(["barrel"]));
}

/// The blueprint the check built, 10 tiles right and 4 up of the original: the test copy's loader and infinity
/// chest first, the factory, and what the check added (an exit inserter, its chest, a decider, a pipe), wired.
fn built() -> Value {
    json!({"blueprint": {"entities": [
        ent(1, "loader", 9.5, -4.5),
        ent(2, "infinity-chest", 9.5, -5.5),
        with(with(ent(3, "assembling-machine-2", 11.5, -2.5), "recipe", json!("iron-gear-wheel")),
             "control_behavior", json!({"circuit_enabled": true})),
        ent(4, "transport-belt", 14.5, -3.5),
        ent(5, "small-electric-pole", 14.5, -1.5),
        ent(6, "pipe", 16.5, -3.5),
        ent(7, "fast-inserter", 13.5, -1.5),
        ent(8, "steel-chest", 13.5, -0.5),
        ent(9, "decider-combinator", 15.0, -0.5),
        ent(10, "pipe", 17.5, -3.5)
    ], "wires": [[7, 1, 9, 1], [9, 3, 3, 1], [5, 1, 3, 1], [1, 1, 7, 1]]}})
}

fn original() -> Value {
    json!({"blueprint": {"entities": [
        with(ent(1, "assembling-machine-2", 1.5, 1.5), "recipe", json!("iron-gear-wheel")),
        ent(2, "transport-belt", 4.5, 0.5),
        ent(3, "small-electric-pole", 4.5, 2.5),
        ent(4, "pipe", 6.5, 0.5)
    ], "wires": [[1, 1, 3, 1]]}})
}

#[test]
fn the_built_copys_parts_are_merged() {
    let mut bp = original();
    let counts = merge_built(&mut bp, &built(), &set(&["pipe"])).unwrap();
    assert_eq!(
        counts.into_iter().collect::<Vec<_>>(),
        [("fast-inserter", 1), ("steel-chest", 1), ("decider-combinator", 1), ("pipe", 1), ("wires", 2)]
            .map(|(k, v)| (k.to_string(), v))
    );
    let ents = bp["blueprint"]["entities"].as_array().unwrap();
    let added: Vec<(i64, &str, f64, f64)> = ents[4..]
        .iter()
        .map(|e| {
            let p = &e["position"];
            (
                e["entity_number"].as_i64().unwrap(),
                e["name"].as_str().unwrap(),
                p["x"].as_f64().unwrap(),
                p["y"].as_f64().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        added,
        [
            (5, "fast-inserter", 3.5, 2.5),
            (6, "steel-chest", 3.5, 3.5),
            (7, "decider-combinator", 5.0, 3.5),
            (8, "pipe", 7.5, 0.5)
        ]
    );
    // The new wires, renumbered; the pole's wire to the machine was there already; the loader's is not the factory's.
    assert_eq!(bp["blueprint"]["wires"], json!([[1, 1, 3, 1], [5, 1, 7, 1], [7, 3, 1, 1]]));
    // The wired machine takes the circuit settings the check gave it.
    assert_eq!(ents[0]["control_behavior"], json!({"circuit_enabled": true}));
    assert_eq!(ents[2].get("control_behavior"), None);
}

#[test]
fn a_built_copy_of_another_blueprint_is_refused() {
    let mut b = built();
    // (The first entity both should have, sampled, is a belt the original has nowhere near.)
    b["blueprint"]["entities"].as_array_mut().unwrap().insert(2, ent(11, "transport-belt", 30.5, 30.5));
    let e = merge_built(&mut original(), &b, &set(&["pipe"])).unwrap_err().to_string();
    assert_eq!(e, "the built copy does not match this blueprint");
    let mut no_recipe = original();
    no_recipe["blueprint"]["entities"][0]["recipe"] = Value::Null;
    let e = merge_built(&mut no_recipe, &built(), &set(&["pipe"])).unwrap_err().to_string();
    assert_eq!(e, "the blueprint has no machine with a recipe to match the built copy by");
}

#[test]
fn tag_blueprint_tags_and_merges() {
    let text = encode(&original());
    assert_eq!(decode(&text).unwrap(), original(), "encode and decode round trip");
    let built_text = encode(&built());
    let pl = plan();
    let t = tag_blueprint(
        &text,
        &pl,
        &json!({}),
        &BTreeSet::new(),
        &recipes(),
        None,
        Some(&built_text),
        false,
        Path::new("out.txt"),
    )
    .unwrap();
    assert_eq!((t.machines, t.ends), (1, 0));
    assert_eq!(
        t.lines,
        [
            "1 machines and 0 overflow belts tagged -> out.txt",
            "added from the built copy: 1 decider-combinator, 1 fast-inserter, 1 pipe, 1 steel-chest, 2 wires"
        ]
    );
    let bp = decode(&t.blueprint).unwrap();
    assert_eq!(bp["blueprint"]["entities"].as_array().unwrap().len(), 8);
    assert!(flow(&bp, 0).is_object());
    // --merge-only: the parts, no tags.
    let t = tag_blueprint(
        &text,
        &pl,
        &json!({}),
        &BTreeSet::new(),
        &recipes(),
        None,
        Some(&built_text),
        true,
        Path::new("o"),
    )
    .unwrap();
    assert_eq!(t.machines, 0);
    assert_eq!(decode(&t.blueprint).unwrap()["blueprint"]["entities"][0].get("tags"), None);
}

#[test]
fn recipes_and_run_folders() {
    let dir = scratch("tag-recipes");
    // The built-in game data when the job names none.
    let r = recipes_for(&json!({}), None, &dir).unwrap();
    assert_eq!(r.get("automation-science-pack"), Some(&vec!["automation-science-pack".to_string()]));
    // A file given, read from the working folder; a missing one gives no recipes.
    std::fs::write(
        dir.join("mine.json"),
        r#"{"recipes": {"r": {"products": [{"name": "p"}, {"name": "q"}]}, "e": {"products": {}}}}"#,
    )
    .unwrap();
    let r = recipes_for(&json!({"data": "elsewhere.json"}), Some("mine.json"), &dir).unwrap();
    assert_eq!(
        r.into_iter().collect::<Vec<_>>(),
        [("r".to_string(), vec!["p".to_string(), "q".to_string()]), ("e".to_string(), vec![])]
    );
    let r = recipes_for(&json!({"data": "mine.json"}), None, &dir).unwrap();
    assert_eq!(r.len(), 2);
    assert!(recipes_for(&json!({"data": "none.json"}), None, &dir).unwrap().is_empty());

    // A Rust run folder: the blueprint and ports.json in emit/, the plan in plan/ (or split/ when rebalanced).
    std::fs::create_dir_all(dir.join("run/emit")).unwrap();
    std::fs::create_dir_all(dir.join("run/plan")).unwrap();
    std::fs::write(dir.join("run/job.json"), r#"{"targets": [{"name": "automation-science-pack"}]}"#).unwrap();
    std::fs::write(dir.join("run/emit/best_output_string.txt"), encode(&blueprint())).unwrap();
    std::fs::write(dir.join("run/emit/ports.json"), ports().to_string()).unwrap();
    std::fs::write(dir.join("run/plan/plan.json"), plan().to_string()).unwrap();
    let job: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("run/job.json")).unwrap()).unwrap();
    let a = TagArgs { job, ..Default::default() };
    let (t, path) = tag_run(&dir.join("run"), &a, &recipes()).unwrap();
    assert_eq!(path, dir.join("run/emit/flow_blueprint.txt"));
    assert_eq!((t.machines, t.ends), (3, 1));
    assert_eq!(flow(&decode(&t.blueprint).unwrap(), 1)["target"], json!(true));
    // The rebalanced plan wins.
    std::fs::create_dir_all(dir.join("run/split")).unwrap();
    std::fs::write(dir.join("run/split/plan_rebalanced.json"), json!({"machines": []}).to_string()).unwrap();
    let (t, _) = tag_run(&dir.join("run"), &a, &recipes()).unwrap();
    assert_eq!(t.machines, 0);
    let e = tag_run(&dir.join("nowhere"), &a, &recipes()).err().unwrap().to_string();
    assert!(e.ends_with("nowhere/plan.json"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
