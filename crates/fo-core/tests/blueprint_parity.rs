//! Parity with the Kotlin version: blueprints read into layouts and written back. The golden file comes from
//! tests/golden/src/BlueprintDump.java (tests/golden/make.sh): a hand-made blueprint with every feature this tool
//! writes (base game), and factories and their test copies from solves/ (Pyanodon), up to 58,000 entities.
//!
//! Game data loads set process-wide tables, so the cases run one after another in one test.

mod common;
use common::{bless, blessing, golden, root, summary};
use fo_core::data::load_root_data;
use fo_core::emit::{decode_blueprint, encode_blueprint, to_blueprint, to_layout, Blueprint, BuildQuality};
use fo_core::geom::{CircuitCondition, Layout};
use fo_core::util::jsoncmp::diff;
use serde_json::{json, Value};

fn cond(c: &Option<CircuitCondition>) -> Value {
    match c {
        None => Value::Null,
        Some(c) => json!({"signal": c.signal, "comparator": c.comparator, "constant": c.constant, "fluid": c.fluid}),
    }
}

fn dump(l: &Layout) -> Value {
    let entities: Vec<Value> = l
        .entities
        .iter()
        .map(|e| {
            json!({
                "name": e.name, "kind": e.kind.name(), "x": e.x, "y": e.y, "dir": e.dir.name(), "recipe": e.recipe,
                "item": e.item, "fluid": e.fluid, "net": e.net, "mirror": e.mirror, "drain": e.drain, "w": e.w, "h": e.h,
                "circuit": cond(&e.circuit), "modules": e.modules, "blacklist": e.blacklist, "whitelist": e.whitelist,
                "seeds": e.seeds.as_ref().map(|s| s.iter().map(|(a, b, c)| json!([a, b, c])).collect::<Vec<_>>()),
                "keep_at_most": e.keep_at_most, "read_belt": e.read_belt, "read_contents": e.read_contents,
                "request": e.request, "bar": e.bar, "logistic": cond(&e.logistic),
            })
        })
        .collect();
    json!({
        "w": l.w, "h": l.h, "label": l.label, "entities": entities,
        "wires": l.wires.iter().map(|(a, b)| json!([a, b])).collect::<Vec<_>>(),
        "tiles": l.tiles.iter().map(|t| json!([t.name, t.x, t.y])).collect::<Vec<_>>(),
        "circuit_wires": l.circuit_wires.iter().map(|(a, b, c)| json!([a, b, c])).collect::<Vec<_>>(),
    })
}

#[test]
fn blueprints_read_and_write_as_in_kotlin() {
    std::env::set_current_dir(root()).expect("cd to the repository");
    let g = golden("blueprints.json.gz");
    let mut blessed = g.clone();
    let cases = g["cases"].as_array().unwrap();
    assert!(cases.len() >= 12);
    let mut failures = Vec::new();
    // (Failures that blessing does not excuse.)
    let mut hard: Vec<String> = Vec::new();
    for (ci, case) in cases.iter().enumerate() {
        let name = case["name"].as_str().unwrap();
        load_root_data(case["data"].as_str().unwrap()).expect("game data");
        let file = case["file"].as_str().unwrap();
        let text = std::fs::read_to_string(file).expect("blueprint file");
        let bp = if file.ends_with(".json") { Blueprint::from_json(&text) } else { decode_blueprint(&text) }
            .unwrap_or_else(|e| panic!("{}: {:#}", name, e));
        let mut layout = to_layout(&bp, 50, 40).unwrap_or_else(|e| panic!("{}: {:#}", name, e));
        let mut q = BuildQuality::default();
        if name == "features" {
            layout.entities[0].seeds = Some(vec![("iron-plate".into(), 0, 10), ("copper-plate".into(), 1, 5)]);
            layout.entities[19].keep_at_most = Some(0.5);
            q = BuildQuality {
                machines: "rare".into(),
                beacons: "epic".into(),
                modules: "legendary".into(),
                pipe: "ht-pipes".into(),
                pipe_to_ground: "ht-pipes-to-ground".into(),
            };
        }
        let max = if blessing() { usize::MAX } else { 10 };
        for d in diff(&case["layout"], &dump(&layout), 0.0, max) {
            failures.push(format!("{} layout: {}", name, d));
        }
        let ours = to_blueprint(&layout, &q);
        let ours_json: Value = serde_json::from_str(&ours.to_json()).unwrap();
        for d in diff(&case["blueprint"], &ours_json, 0.0, max) {
            failures.push(format!("{} blueprint: {}", name, d));
        }
        blessed["cases"][ci]["layout"] = dump(&layout);
        blessed["cases"][ci]["blueprint"] = ours_json;
        // Our own string round trip.
        let again = decode_blueprint(&encode_blueprint(&ours)).unwrap();
        if again != ours {
            hard.push(format!("{}: the blueprint string does not read back the same", name));
        }
        eprintln!("{}: {} entities", name, layout.entities.len());
    }
    assert!(hard.is_empty(), "{}", hard.join("\n"));
    if blessing() {
        eprintln!("blessing blueprints.json.gz; {} differences:\n{}", failures.len(), summary(&failures));
        bless("blueprints.json.gz", &blessed);
        return;
    }
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
}
