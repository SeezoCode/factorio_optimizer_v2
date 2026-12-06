//! Belt joins in the simulator, on small hand-made models.

use flow_sim::run::{find_programs, run_model, Options, Report};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::AtomicBool;

const SPEED: f64 = 0.0625; // a fast belt: tiles a tick

fn belt(id: u64, x: f64, y: f64, dir: u32, inputs: &[u64], outputs: &[u64]) -> Value {
    json!({"id": id, "name": "fast-transport-belt", "type": "transport-belt", "pos": [x, y], "dir": dir,
           "bbox": [x - 0.4, y - 0.4, x + 0.4, y + 0.4], "active": true, "status": 1, "belt_speed": SPEED,
           "outputs": outputs, "inputs": inputs,
           "lanes": [{"length": 1.0, "items": {}}, {"length": 1.0, "items": {}}]})
}

/// A loader two tiles long centred on (x, y): "output" puts its chest's items onto [belt], "input" takes from it.
fn loader(id: u64, x: f64, y: f64, dir: u32, kind: &str, belt: u64) -> Value {
    let (out, inp) = if kind == "output" { (json!([belt]), json!({})) } else { (json!({}), json!([belt])) };
    let (hx, hy) = if dir == 4 || dir == 12 { (0.9, 0.4) } else { (0.4, 0.9) };
    json!({"id": id, "name": "fast-loader", "type": "loader", "pos": [x, y], "dir": dir,
           "bbox": [x - hx, y - hy, x + hx, y + hy], "active": true, "status": 1, "belt_speed": SPEED,
           "outputs": out, "inputs": inp,
           "lanes": [{"length": 0.5, "items": {}}, {"length": 0.5, "items": {}}], "loader_type": kind})
}

fn chest(id: u64, x: f64, y: f64) -> Value {
    json!({"id": id, "name": "infinity-chest", "type": "infinity-container", "pos": [x, y], "dir": 0,
           "bbox": [x - 0.35, y - 0.35, x + 0.35, y + 0.35], "active": true, "status": 2, "contents": {}, "slots": 48})
}

fn run(entities: Vec<Value>, sources: Value, sink: Value, items: &[&str]) -> Report {
    let it: serde_json::Map<String, Value> = items.iter().map(|i| (i.to_string(), json!({"stack": 50}))).collect();
    let model = json!({
        "version": 1, "tick": 60, "t0": 60, "warmup": 3600, "measure": 36000, "phase": "warmup",
        "sources": sources, "sinks": [sink], "primes": {}, "rx_chests": {}, "rx_done": {}, "carrier_base": {},
        "entities": entities, "recipes": {}, "items": it, "fluids": {},
        "params": {"warmup_s": 60.0, "measure_s": 600.0}
    });
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let programs = find_programs(&root).expect("mods/flow-combinator/programs");
    run_model(
        &model,
        &programs,
        &Options { seed: Some(7), ..Options::default() },
        1.0,
        &AtomicBool::new(false),
        &mut |_| {},
    )
}

/// A belt fed from both sides and from nowhere behind is straight, and both feeders side-load onto it, each onto the
/// lane on its own side (a curve is a belt with exactly one side feeder): iron ore from the south and coal from the
/// north each arrive on a lane of their own, half the belt each, though both come on both lanes. The model took both
/// feeders for curves into the same two lanes: the ore, coming full on both lanes, kept the coal out (a factory's
/// smelting column, ore and coal sideloaded onto its belt from either side, had every furnace out of fuel).
#[test]
fn a_belt_fed_from_both_sides_takes_each_onto_its_own_lane() {
    // The junction at (0.5, 0.5) heading east (dir 4); ore comes north (dir 0) from below, coal south (dir 8) from above.
    let entities = vec![
        chest(1, 0.5, 4.5),
        loader(2, 0.5, 3.0, 0, "output", 10),
        belt(10, 0.5, 1.5, 0, &[2], &[12]),
        chest(3, 0.5, -3.5),
        loader(4, 0.5, -2.0, 8, "output", 11),
        belt(11, 0.5, -0.5, 8, &[4], &[12]),
        belt(12, 0.5, 0.5, 4, &[10, 11], &[13]),
        belt(13, 1.5, 0.5, 4, &[12], &[14]),
        belt(14, 2.5, 0.5, 4, &[13], &[5]),
        loader(5, 4.0, 0.5, 4, "input", 14),
        chest(6, 5.5, 0.5),
    ];
    let sources = json!([
        {"chest": 1, "loader": 2, "keep": [{"name": "iron-ore", "count": 50.0}]},
        {"chest": 3, "loader": 4, "keep": [{"name": "coal", "count": 50.0}]}
    ]);
    let sink = json!({"chest": 6, "gate": 5, "loader": 5, "target": false, "pos": {"x": 5.5, "y": 0.5}});
    let r = run(entities, sources, sink, &["iron-ore", "coal"]);
    let lane = SPEED * 60.0 * 4.0; // items/s on one lane
    for item in ["iron-ore", "coal"] {
        let got = *r.taken_measure.get(item).unwrap_or(&0) as f64 / r.measured_seconds;
        assert!((got - lane).abs() < 0.05 * lane, "{item}: {got:.2}/s, one lane is {lane}/s ({:?})", r.taken_measure);
    }
}
