//! Tests of the model built from a layout (flow_sim::model): against the game's own export of the same blueprint
//! (tests/fixtures/model: two base-game and two Pyanodon layouts, the game's export written by verify.py
//! --export-only at level L0), plausibility on real layouts (a local solves/ folder, skipped when absent), and the
//! simulator's verdict on a known-good layout and the same layout broken.

use flow_sim::model::{self, compare, Built, Options, Protos, NOT_BUILT};
use flow_sim::run::{find_programs, run_model, Options as RunOptions, Report};
use fo_core::emit::blueprint::BuildQuality;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// Flow-control parts the model builds as today's check does (the fixtures above, exported fresh), which the
/// campaign's exports in solves/ were built with by the check of their day: a run with any of them is built and run
/// here, not compared with its export (logi_c1, an L1c check exported 2026-11-29, differs in every cell's wiring).
const BUILT_SINCE: &[&str] = &[
    "circuit",
    "relief_exits",
    "real_voids",
    "relief_built",
    "pull_built",
    "self_exit_built",
    "reserve_built",
    "reserve_self",
];

/// The real voids the check builds at fluid output ports (--real-voids).
const VOIDS: [&str; 2] = ["py-gas-vent", "py-sinkhole"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

fn fixture_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/model").join(name)
}

fn read_gz(p: &Path) -> Value {
    let mut s = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(p).expect("fixture")).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

/// A game data file's text by the name a run gives ("recipes.json": the built-in base game data).
fn data_text(name: &str) -> String {
    if name == "recipes.json" {
        fo_core::data::loader::read_resource_or_file("recipes.json").expect("built-in data")
    } else {
        std::fs::read_to_string(root().join(name)).expect("game data")
    }
}

struct Fixture {
    blueprint: String,
    params: Value,
    game: Value,
    data: String,
    tick: u64,
    /// The unit number the game gave the blueprint's first ghost in that run (run.json "first_unit"; the model's default
    /// otherwise): a flow combinator runs in the slot its unit number gives it, so a level with cells needs the game's.
    first_unit: u64,
}

fn fixture(name: &str) -> Fixture {
    let d = fixture_dir(name);
    let run: Value = serde_json::from_str(&std::fs::read_to_string(d.join("run.json")).unwrap()).unwrap();
    Fixture {
        blueprint: std::fs::read_to_string(d.join("blueprint.txt")).unwrap().trim().to_string(),
        params: serde_json::from_str(&std::fs::read_to_string(d.join("params.json")).unwrap()).unwrap(),
        game: read_gz(&d.join("game.json.gz")),
        data: data_text(run["data"].as_str().unwrap()),
        tick: run["tick"].as_u64().unwrap(),
        first_unit: run["first_unit"].as_u64().unwrap_or(Options::default().first_unit),
    }
}

fn build(f: &Fixture, bp: &Value) -> Built {
    let data = model::raw_root_data(&f.data).unwrap();
    let protos = Protos::built_in(&model::mods_of(&f.data)).unwrap();
    // (As the game's export right after the build has it: without the reserve gates the check sets later.)
    let opts = Options { tick: f.tick, first_unit: f.first_unit, reserve_gates: false };
    model::model_from_blueprint(bp, &data, &protos, &f.params, &opts).unwrap()
}

fn sim(m: &Value, hours: f64) -> Report {
    sim_for(m, Some(hours))
}

/// The simulator over the check's whole window (its warm-up and measured time).
fn sim_whole(m: &Value) -> Report {
    sim_for(m, None)
}

fn sim_for(m: &Value, hours: Option<f64>) -> Report {
    let o = RunOptions { hours, seed: Some(7), ..RunOptions::default() };
    let programs = find_programs(&root()).expect("tools/flow-combinator/programs");
    run_model(m, &programs, &o, 1.0, &AtomicBool::new(false), &mut |_| {})
}

/// The model built from the layout is the game's export of it, field for field (what the loader reads) and in the
/// same entity order (the game's spatial index: the simulator steps entities in that order), and the simulator gives
/// the same report on both.
fn calibrate(name: &str, hours: f64) {
    let f = fixture(name);
    let built = build(&f, &Value::String(f.blueprint.clone()));
    assert!(built.warnings.is_empty(), "{}: {:?}", name, built.warnings);
    let d = compare::compare(&built.model, &f.game);
    assert!(
        d.is_empty(),
        "{}: {}\n{}",
        name,
        d.summary(),
        d.lines().iter().take(20).cloned().collect::<Vec<_>>().join("\n")
    );
    // From the game's first unit number on, every unit number is the game's (each entity the check places, and each
    // it tries and takes back, uses one up).
    if f.first_unit != Options::default().first_unit {
        let ids = |m: &Value| m["entities"].as_array().unwrap().iter().map(|e| e["id"].as_u64()).collect::<Vec<_>>();
        assert_eq!(ids(&built.model), ids(&f.game), "{}: unit numbers", name);
    }
    let a = sim(&built.model, hours);
    let b = sim(&f.game, hours);
    let (mut ja, mut jb) = (a.to_json(), b.to_json());
    ja["seconds"] = json!(0);
    jb["seconds"] = json!(0);
    assert_eq!(ja, jb, "{}: the reports differ", name);
    assert!(a.by_hour.iter().sum::<u64>() > 0, "{}: nothing made", name);
}

#[test]
fn calibration_vanilla_red_green() {
    calibrate("vanilla_red_green", 3.0);
}

/// The model's warm-up and measured window come from the params as whole ticks, and a run without a number of hours
/// covers exactly that window (a window written as floats was read as none, and every run took the default 12 h).
#[test]
fn a_run_covers_the_params_window() {
    let mut f = fixture("vanilla_red_green");
    f.params["warmup_s"] = json!(600);
    f.params["measure_s"] = json!(1200);
    let built = build(&f, &Value::String(f.blueprint.clone()));
    assert_eq!(built.model["warmup"], json!(36000));
    assert_eq!(built.model["measure"], json!(72000));
    assert!(built.model["warmup"].is_u64() && built.model["measure"].is_u64());
    let r = sim_whole(&built.model);
    assert!((r.game_seconds - 1800.0).abs() < 1.0, "ran {} game seconds", r.game_seconds);
    assert!((r.measured_seconds - 1200.0).abs() < 1.0, "measured {} game seconds", r.measured_seconds);
}

/// Level L1c (params.circuit) on a run of jobs/t3.json as fo-run emits it: the poles' red and green wires, a flow
/// combinator beside each machine with its two hidden outputs, its wires to the machine, the poles and the machine's
/// inserters, the channel signals and each cell's plan, as the game check builds them; the simulator runs the cells'
/// programs alike on both.
#[test]
fn calibration_vanilla_t3_circuit() {
    calibrate("vanilla_t3_L1c", 2.0);
}

/// Level L1 (params.pull_built, self_exit_built, relief_exits) on the same run: the poles' wires, a demand decider
/// per ingredient and a pull decider per machine whose products others use, with their wires, signals and
/// conditions, as the game check builds them.
#[test]
fn calibration_vanilla_t3_built() {
    calibrate("vanilla_t3_L1", 2.0);
}

#[test]
fn calibration_vanilla_beacons() {
    calibrate("vanilla_beacons", 3.0);
}

#[test]
fn calibration_py_automation() {
    calibrate("py_automation", 3.0);
}

#[test]
fn calibration_py_science_1() {
    calibrate("py_science_1", 2.0);
}

/// Level L1c on a Py automation science layout (solves/auto_c1): besides the cells, the molten-salt port ended in a
/// real void (a pipe, Py's overflow valve and a sinkhole, which faced south before its fluid box joined the valve),
/// helper poles set toward the poles where a port's belt reaches none (one belt no chain reached keeps an unwired
/// control behaviour), as the game check builds them.
#[test]
fn calibration_py_automation_circuit() {
    calibrate("py_automation_L1c", 2.0);
}

/// Level L1 on a Py automation science layout (solves/auto_L1): the real void, the demand and pull deciders.
#[test]
fn calibration_py_automation_built() {
    calibrate("py_automation_L1", 2.0);
}

/// Level L1 on Py science 1 (solves/py1_L1d, 2,540 entities): relief exits (a fast inserter, the steel chest that
/// took the infinity chest's place and deciders at seven machines; the spore collector, with no room, goes without),
/// the moss farm's self exit for the coarse it gives back, gas vents and sinkholes where the fluid ports find room,
/// and the demand and pull deciders (157 deciders in all), as the game check builds them.
#[test]
fn calibration_py_science_1_built() {
    calibrate("py_science_1_L1", 1.0);
}

/// Level L1c on Py science 1 (solves/py1_L1c, the check's params for it from fo-check's build_params; 2,470
/// entities): 65 cells, relief exits and real voids, and helper poles, two of which stand on a pipe (the check's
/// find_non_colliding_position finds the spot free before create_entity puts the pole on the tile's centre).
#[test]
fn calibration_py_science_1_circuit() {
    calibrate("py_science_1_L1c", 1.0);
}

/// params.reserve_built's gates, which the check sets ten seconds into its run (after its export at the build): on
/// the same Py layout with params.reserve_items (a gate past the last user of every item on each belt network), the
/// belts' circuit settings and wires as the game's export 1,481 ticks into the run has them (live_belts.json.gz, its
/// belts only): eleven gates, each moving while the sensor tile up the belt from it holds 4 or more, the sensors
/// reading what they hold.
#[test]
fn reserve_gates_as_the_game_sets_them() {
    let mut f = fixture("py_automation_L1");
    f.params["reserve_items"] = json!(true);
    let data = model::raw_root_data(&f.data).unwrap();
    let protos = Protos::built_in(&model::mods_of(&f.data)).unwrap();
    let bp = Value::String(f.blueprint.clone());
    let opts = Options { tick: f.tick, first_unit: f.first_unit, reserve_gates: true };
    let built = model::model_from_blueprint(&bp, &data, &protos, &f.params, &opts).unwrap();
    assert!(built.warnings.is_empty(), "{:?}", built.warnings);
    let belts = |m: &Value| -> Value {
        let keep = ["transport-belt", "underground-belt", "splitter"];
        let ents: Vec<Value> = m["entities"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| keep.contains(&e["type"].as_str().unwrap_or("")))
            .map(|e| {
                let o = e.as_object().unwrap();
                let fields = ["id", "name", "type", "pos", "control", "nets"];
                Value::Object(
                    o.iter()
                        .filter(|(k, _)| fields.contains(&k.as_str()))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                )
            })
            .collect();
        json!({ "entities": ents })
    };
    let live = read_gz(&fixture_dir("py_automation_L1").join("live_belts.json.gz"));
    let d = compare::compare(&belts(&built.model), &live);
    assert!(d.is_empty(), "{}\n{}", d.summary(), d.lines().iter().take(20).cloned().collect::<Vec<_>>().join("\n"));
    let gates = |m: &Value| {
        m["entities"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["control"]["condition"]["first"]["name"] == "signal-anything")
            .count()
    };
    assert_eq!(gates(&built.model), 11);
    // (Without them, the model is the factory as the export right after the build has it.)
    let opts = Options { reserve_gates: false, ..opts };
    let at_build = model::model_from_blueprint(&bp, &data, &protos, &f.params, &opts).unwrap();
    assert_eq!(gates(&at_build.model), 0);
}

/// From the optimizer's own Layout (the base-game blueprints read back into fo-core Layouts, which write them out
/// again): the same model as the game's export.
#[test]
fn calibration_from_layout() {
    for name in ["vanilla_red_green", "vanilla_beacons"] {
        let f = fixture(name);
        let bp = fo_core::emit::blueprint::decode_blueprint(&f.blueprint).unwrap();
        let layout = fo_core::emit::blueprint::to_layout(&bp, 1, 1).unwrap();
        let data = model::raw_root_data(&f.data).unwrap();
        let protos = Protos::built_in(&model::mods_of(&f.data)).unwrap();
        let opts = Options { tick: f.tick, first_unit: f.first_unit, reserve_gates: false };
        let built =
            model::model_from_layout(&layout, &BuildQuality::default(), &data, &protos, &f.params, &opts).unwrap();
        let d = compare::compare(&built.model, &f.game);
        assert!(
            d.is_empty(),
            "{}: {}\n{}",
            name,
            d.summary(),
            d.lines().iter().take(20).cloned().collect::<Vec<_>>().join("\n")
        );
    }
}

/// The blueprint object of a fixture, to change.
fn blueprint(f: &Fixture) -> Value {
    model::blueprint_json(&Value::String(f.blueprint.clone())).unwrap()
}

fn port_pct(r: &Report, item: &str) -> f64 {
    r.ports.get(item).map(|p| p.pct).unwrap_or(0.0)
}

/// A good layout passes; the same layout without the inserters into its logistic science assembler does not, and
/// makes no logistic science while the red science goes on.
#[test]
fn verdicts_good_and_broken() {
    let f = fixture("vanilla_red_green");
    let good = build(&f, &Value::String(f.blueprint.clone()));
    let r = sim(&good.model, 3.0);
    assert!(r.pass, "the good layout fails: {:?}", r.ports);
    for item in ["automation-science-pack", "logistic-science-pack"] {
        assert!(port_pct(&r, item) > 95.0, "{} at {}% of plan", item, port_pct(&r, item));
    }
    // Break it: the inserters dropping into the logistic science machines go.
    let mut bp = blueprint(&f);
    let ents = bp["entities"].as_array().unwrap().clone();
    let machines: Vec<(f64, f64)> = ents
        .iter()
        .filter(|e| e["recipe"] == "logistic-science-pack")
        .map(|e| (e["position"]["x"].as_f64().unwrap(), e["position"]["y"].as_f64().unwrap()))
        .collect();
    assert!(!machines.is_empty());
    let protos = Protos::built_in(&["base".to_string()]).unwrap();
    let into_machine = |e: &Value| -> bool {
        let Some(ins) = protos.entities.get(e["name"].as_str().unwrap_or("")).and_then(|p| p.inserter.clone()) else {
            return false;
        };
        let dir = e["direction"].as_u64().unwrap_or(0) as u8;
        let v = model::protos::rotate(ins.drop, dir);
        let (x, y) = (e["position"]["x"].as_f64().unwrap() + v.0, e["position"]["y"].as_f64().unwrap() + v.1);
        machines.iter().any(|m| (x - m.0).abs() < 1.5 && (y - m.1).abs() < 1.5)
    };
    let kept: Vec<Value> = ents.iter().filter(|e| !into_machine(e)).cloned().collect();
    assert!(kept.len() < ents.len(), "no inserter into the logistic science machines");
    bp["entities"] = Value::Array(kept);
    let broken = build(&f, &bp);
    let r = sim(&broken.model, 3.0);
    assert!(!r.pass, "the broken layout passes");
    assert_eq!(port_pct(&r, "logistic-science-pack"), 0.0);
    assert!(
        port_pct(&r, "automation-science-pack") > 95.0,
        "red science at {}%",
        port_pct(&r, "automation-science-pack")
    );
}

/// Plausibility of a model built from a real layout: everything of the blueprint is in it, every inserter reaches
/// what it stands between, every underground entrance has its exit, every machine has its recipe and a speed, every
/// fluid box of a machine's recipe is joined to a pipe, the loaders' chests are sources and sinks.
fn plausible(name: &str, bp: &Value, m: &Value) -> Vec<String> {
    let mut bad = vec![];
    let ents = m["entities"].as_array().unwrap();
    let mut want: BTreeMap<String, i64> = BTreeMap::new();
    for e in bp["entities"].as_array().unwrap() {
        *want.entry(e["name"].as_str().unwrap().to_string()).or_insert(0) += 1;
    }
    let mut have: BTreeMap<String, i64> = BTreeMap::new();
    for e in ents {
        *have.entry(e["name"].as_str().unwrap().to_string()).or_insert(0) += 1;
    }
    // (a real void, a gas vent or a sinkhole behind an overflow valve, takes the place of an output port's infinity pipe)
    let voids: i64 = VOIDS.iter().map(|v| have.get(*v).copied().unwrap_or(0)).sum();
    for (n, k) in &want {
        let h = have.get(n).copied().unwrap_or(0) + if n == "infinity-pipe" { voids } else { 0 };
        if h < *k {
            bad.push(format!("{}: {} of {} {} in the model", name, h, k, n));
        }
    }
    let by_id: BTreeMap<u64, &Value> = ents.iter().map(|e| (e["id"].as_u64().unwrap(), e)).collect();
    let near = |e: &Value, p: &Value| {
        let b = &e["bbox"];
        let (x, y) = (p[0].as_f64().unwrap(), p[1].as_f64().unwrap());
        x >= b[0].as_f64().unwrap() - 0.05
            && x <= b[2].as_f64().unwrap() + 0.05
            && y >= b[1].as_f64().unwrap() - 0.05
            && y <= b[3].as_f64().unwrap() + 0.05
    };
    for e in ents {
        let t = e["type"].as_str().unwrap();
        let what = format!("{}: {} at {}", name, e["name"], e["pos"]);
        match t {
            "inserter" => {
                for (k, pk) in [("pickup", "pickup_pos"), ("drop", "drop_pos")] {
                    if let Some(id) = e[k].as_u64() {
                        match by_id.get(&id) {
                            Some(o) if near(o, &e[pk]) => {}
                            _ => bad.push(format!("{}: {} is not at its {}", what, k, pk)),
                        }
                    }
                }
                if e["stack"].as_f64().unwrap_or(0.0) < 1.0 || e["rotation"].as_f64().unwrap_or(0.0) <= 0.0 {
                    bad.push(format!("{}: no hand size or speed", what));
                }
            }
            "underground-belt" if e["ug"] == "input" => match e["ug_pair"].as_u64().and_then(|p| by_id.get(&p)) {
                Some(o) if o["ug"] == "output" && o["name"] == e["name"] => {}
                _ => bad.push(format!("{}: an underground entrance without its exit", what)),
            },
            "transport-belt" | "underground-belt" | "splitter" | "loader" => {
                let lanes = e["lanes"].as_array().unwrap();
                if lanes.len() < 2
                    || lanes.iter().any(|l| l["length"].as_f64().unwrap_or(0.0) <= 0.0)
                    || e["belt_speed"].as_f64().unwrap_or(0.0) <= 0.0
                {
                    bad.push(format!("{}: lanes or speed", what));
                }
            }
            // (a void takes whatever fluid comes: its recipe is set when the first arrives, as in the game's export)
            "furnace" if VOIDS.contains(&e["name"].as_str().unwrap_or("")) => {}
            "assembling-machine" | "furnace" => {
                let recipe = e["recipe"].as_str();
                if recipe.is_none() || e["speed"].as_f64().unwrap_or(0.0) <= 0.0 {
                    bad.push(format!("{}: no recipe or speed", what));
                }
                if let (Some(r), Some(boxes)) = (recipe.and_then(|r| m["recipes"].get(r)), e["boxes"].as_array()) {
                    let fluids =
                        |k: &str| model::protos::list(r.get(k)).iter().filter(|x| x["type"] == "fluid").count();
                    if t == "furnace" {
                        // (a furnace's boxes take no filter from its recipe: its first input boxes take the
                        // recipe's fluids in, its first output boxes the fluids out)
                        for (kind, n) in [("input", fluids("ingredients")), ("output", fluids("products"))] {
                            let of_kind: Vec<&Value> = boxes.iter().filter(|b| b["kind"] == kind).collect();
                            if of_kind.len() < n {
                                bad.push(format!("{}: {} {} boxes for {} fluids", what, of_kind.len(), kind, n));
                            }
                            for b in of_kind.iter().take(n) {
                                if model::protos::list(b.get("links")).is_empty() {
                                    bad.push(format!("{}: its {} box {} joins no pipe", what, kind, b["i"]));
                                }
                            }
                        }
                    } else {
                        let n = fluids("ingredients") + fluids("products");
                        let recipe_boxes =
                            boxes.iter().filter(|b| b.get("filter").is_some() && b["kind"] != "none").count();
                        if recipe_boxes < n {
                            bad.push(format!("{}: {} boxes for {} fluids", what, recipe_boxes, n));
                        }
                        for b in boxes.iter().filter(|b| b.get("filter").is_some()) {
                            if model::protos::list(b.get("links")).is_empty() {
                                bad.push(format!("{}: its {} box joins no pipe", what, b["filter"]));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let loaders = ents.iter().filter(|e| e["type"] == "loader" || e["type"] == "loader-1x1").count();
    let ports = model::protos::list(m.get("sources")).len()
        + model::protos::list(m.get("sinks")).iter().filter(|s| s.get("loader").is_some()).count();
    if ports != loaders {
        bad.push(format!("{}: {} loaders, {} sources and sinks", name, loaders, ports));
    }
    bad
}

#[test]
fn plausible_on_fixtures() {
    for name in ["vanilla_red_green", "vanilla_beacons", "py_automation", "py_science_1"] {
        let f = fixture(name);
        let built = build(&f, &Value::String(f.blueprint.clone()));
        let bad = plausible(name, &blueprint(&f), &built.model);
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

/// Real layouts from a solves/ folder (FLOW_SIM_SOLVES, else the repository's), each layout once: built from the
/// run folder's emitted test copy, under the run's own params where the game's export of the run is there
/// (flow_sim_replay_model.json; without the flow-control parts a layout's model lacks), else under level-0-like
/// params; checked for plausibility; the simulator runs an hour of each. Where the run was a level-0 check in the
/// game, the built model's entities, sources, sinks and primes are the game's export's, and the simulator over the
/// whole check gives the game's verdict (verify.out). Skipped when there is no such folder.
#[test]
fn plausible_on_solves() {
    let dir = std::env::var("FLOW_SIM_SOLVES").map(PathBuf::from).unwrap_or_else(|_| root().join("solves"));
    let mut runs: Vec<PathBuf> = match std::fs::read_dir(&dir) {
        Ok(rd) => {
            rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join("test_output_string.txt").exists()).collect()
        }
        Err(_) => vec![],
    };
    if runs.is_empty() {
        eprintln!("no run folders with test_output_string.txt in {}: skipped", dir.display());
        return;
    }
    // (of the runs sharing a layout, one the game exported is taken: its params are the run's own)
    runs.sort_by_key(|r| (!r.join("flow_sim_replay_model.json").exists(), r.clone()));
    // (FLOW_SIM_SOLVES_ONLY: run names separated by commas, to check those alone)
    if let Ok(only) = std::env::var("FLOW_SIM_SOLVES_ONLY") {
        let names: Vec<&str> = only.split(',').map(|s| s.trim()).collect();
        runs.retain(|r| names.contains(&r.file_name().unwrap().to_string_lossy().as_ref()));
    }
    let limit: usize = std::env::var("FLOW_SIM_SOLVES_LIMIT").ok().and_then(|x| x.parse().ok()).unwrap_or(6);
    let default_params = json!({"warmup_s": 1800, "measure_s": 1800, "inserter_capacity": 7, "belt_stack_size": 1, "prime_all": true, "speed": 1000});
    let vanilla = Protos::built_in(&["base".to_string()]).unwrap();
    let mut bad = vec![];
    let mut done = 0;
    // (runs of one search share their layout: each layout once)
    let mut seen = std::collections::HashSet::new();
    for run in &runs {
        if done >= limit {
            break;
        }
        let bp_text = std::fs::read_to_string(run.join("test_output_string.txt")).unwrap().trim().to_string();
        if !seen.insert(bp_text.clone()) {
            continue;
        }
        // (the run's game data: its job's, else Pyanodon's where the blueprint has entities the base game has not)
        let job: Value = std::fs::read_to_string(run.join("resume/job.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null);
        let bp = model::blueprint_json(&Value::String(bp_text)).unwrap();
        let foreign = bp["entities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| !vanilla.entities.contains_key(e["name"].as_str().unwrap_or("")));
        let data_name =
            job["data"].as_str().unwrap_or(if foreign { "data/pyanodon.json" } else { "recipes.json" }).to_string();
        let text = if data_name == "recipes.json" {
            data_text("recipes.json")
        } else {
            match std::fs::read_to_string(root().join(&data_name)).or_else(|_| std::fs::read_to_string(&data_name)) {
                Ok(t) => t,
                Err(_) => continue,
            }
        };
        let name = run.file_name().unwrap().to_string_lossy().to_string();
        // (the run's own params where the game's export of it is there, without the parts a layout's model lacks)
        let game: Option<Value> = std::fs::read_to_string(run.join("flow_sim_replay_model.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let mut params = default_params.clone();
        let mut opts = Options::default();
        let mut level_0 = false;
        if let Some(g) = &game {
            let mut p = g["params"].as_object().cloned().unwrap_or_default();
            level_0 = NOT_BUILT.iter().chain(BUILT_SINCE).all(|k| p.get(*k).is_none_or(|v| v.is_null() || v == false));
            p.remove("export_model");
            for k in NOT_BUILT {
                p.remove(*k);
            }
            params = Value::Object(p);
            opts.tick = g["tick"].as_u64().unwrap_or(opts.tick);
        }
        let started = std::time::Instant::now();
        let built = match model::model_from_run(run, &text, &params, &opts) {
            Ok(b) => b,
            Err(e) => {
                bad.push(format!("{}: {}", name, e));
                continue;
            }
        };
        bad.extend(built.warnings.iter().map(|w| format!("{}: {}", name, w)));
        bad.extend(plausible(&name, &bp, &built.model));
        let build_s = started.elapsed().as_secs_f64();
        // (a level-0 check the game made of this layout: the same model, and over the whole check the game's verdict)
        let verdict = std::fs::read_to_string(run.join("verify.out"))
            .ok()
            .and_then(|t| t.lines().rev().map(|l| l.trim().to_string()).find(|l| !l.is_empty()))
            .filter(|l| l == "PASS" || l == "FAIL");
        let r = match (&game, &verdict) {
            (Some(g), Some(v)) if level_0 => {
                let d = compare::compare(&built.model, g);
                // (the older exporter wrote recipes without probabilities, items without fuel categories, no fluids)
                for (k, n) in &d.by_field {
                    if !["recipes", "items", "fluids", "params"].contains(&k.as_str()) {
                        bad.push(format!("{}: {} differences from the game's export in {}", name, n, k));
                    }
                }
                let r = sim_whole(&built.model);
                if r.pass != (v == "PASS") {
                    bad.push(format!("{}: the simulator says pass {}, the game said {}", name, r.pass, v));
                }
                r
            }
            _ => {
                let r = sim(&built.model, 1.0);
                if r.game_seconds < 3599.0 {
                    bad.push(format!("{}: the simulator stopped at {} s", name, r.game_seconds));
                }
                r
            }
        };
        eprintln!(
            "{}: {} entities ({}), built in {:.1} s, simulated {:.0} h in {:.1} s: {:?} packs, pass {}{}",
            name,
            bp["entities"].as_array().map_or(0, |a| a.len()),
            data_name,
            build_s,
            r.game_seconds / 3600.0,
            r.seconds,
            r.by_hour,
            r.pass,
            verdict.filter(|_| level_0).map(|v| format!(" (the game: {})", v)).unwrap_or_default()
        );
        done += 1;
    }
    eprintln!("{} real layouts built and run", done);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
