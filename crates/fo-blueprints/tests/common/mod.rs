//! Hand-made blueprints for the tests: entities placed by their top-left tile and direction (N E S W = 0..3), written
//! as a 2.0 blueprint writes them (positions at the centre, 16-way directions).
#![allow(dead_code)]

use fo_blueprints::BpData;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::OnceLock;

pub const N: usize = 0;
pub const E: usize = 1;
pub const S: usize = 2;
pub const W: usize = 3;

/// Factorio 2.0.10's version number.
pub const V2: i64 = (2 << 48) | (10 << 16);

/// The built-in game data, read once.
pub fn data() -> &'static BpData {
    static D: OnceLock<BpData> = OnceLock::new();
    D.get_or_init(|| BpData::built_in().expect("built-in data"))
}

/// An entity [w] x [h] (facing north) whose top-left tile is ([x], [y]) once turned to face [d].
pub fn ent(name: &str, x: i32, y: i32, w: i32, h: i32, d: usize) -> Value {
    let (w, h) = if d % 2 == 1 { (h, w) } else { (w, h) };
    let mut e = json!({"name": name, "position": {"x": x as f64 + w as f64 / 2.0, "y": y as f64 + h as f64 / 2.0}});
    if d != 0 {
        e["direction"] = json!(d * 4);
    }
    e
}

/// A 3 x 3 crafting machine set to [recipe].
pub fn machine(name: &str, recipe: &str, x: i32, y: i32) -> Value {
    let mut e = ent(name, x, y, 3, 3, 0);
    if !recipe.is_empty() {
        e["recipe"] = json!(recipe);
    }
    e
}

pub fn belt(x: i32, y: i32, d: usize) -> Value {
    ent("transport-belt", x, y, 1, 1, d)
}

/// An inserter facing [d]: it picks up on the [d] side and drops on the other.
pub fn inserter(name: &str, x: i32, y: i32, d: usize) -> Value {
    ent(name, x, y, 1, 1, d)
}

/// An underground belt: "input" (entrance) or "output" (exit), facing the way items travel.
pub fn underground(x: i32, y: i32, d: usize, io: &str) -> Value {
    let mut e = ent("underground-belt", x, y, 1, 1, d);
    e["type"] = json!(io);
    e
}

/// A splitter whose top-left tile is (x, y): two tiles across the way it faces.
pub fn splitter(x: i32, y: i32, d: usize) -> Value {
    ent("splitter", x, y, 2, 1, d)
}

pub fn chest(x: i32, y: i32) -> Value {
    ent("wooden-chest", x, y, 1, 1, 0)
}

/// A loader (1 x 2 facing north): "input" takes from belts, "output" puts onto them.
pub fn loader(x: i32, y: i32, d: usize, io: &str) -> Value {
    let mut e = ent("loader", x, y, 1, 2, d);
    e["type"] = json!(io);
    e
}

/// Modules in the 2.0 format: one entry per (module, quality), a slot each.
pub fn with_modules(mut e: Value, modules: &[(&str, &str, usize)]) -> Value {
    let mut slot = 0;
    let items: Vec<Value> = modules
        .iter()
        .map(|(name, quality, n)| {
            let slots: Vec<Value> = (0..*n)
                .map(|_| {
                    slot += 1;
                    json!({"inventory": 4, "stack": slot - 1})
                })
                .collect();
            let mut id = json!({"name": name});
            if *quality != "normal" {
                id["quality"] = json!(quality);
            }
            json!({"id": id, "items": {"in_inventory": slots}})
        })
        .collect();
    e["items"] = Value::Array(items);
    e
}

pub fn beacon(x: i32, y: i32, modules: &[(&str, &str, usize)]) -> Value {
    with_modules(ent("beacon", x, y, 3, 3, 0), modules)
}

/// A 2.0 blueprint of [entities] (numbered in order), labelled [label].
pub fn blueprint(label: &str, entities: Vec<Value>) -> Value {
    let ents: Vec<Value> = entities
        .into_iter()
        .enumerate()
        .map(|(i, mut e)| {
            e["entity_number"] = json!(i + 1);
            e
        })
        .collect();
    json!({"item": "blueprint", "label": label, "version": V2, "entities": ents})
}

/// The blueprint object a string holds ({"blueprint": ...}).
pub fn wrap(bp: Value) -> Value {
    json!({ "blueprint": bp })
}

/// A blueprint string of [obj].
pub fn encode(obj: &Value) -> String {
    fo_core::emit::encode::compress_and_encode(&obj.to_string())
}

/// A fresh folder for one test.
pub fn scratch(name: &str) -> PathBuf {
    let d = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fo-blueprints").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch folder");
    d
}

/// The test fixtures folder.
pub fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

pub fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9 * b.abs().max(1.0)
}

#[track_caller]
pub fn assert_close(a: f64, b: f64) {
    assert!(close(a, b), "{a} != {b}");
}
