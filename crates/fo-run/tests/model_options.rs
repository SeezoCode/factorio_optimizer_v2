//! The flow model's list of the check options it builds or runs (fo_run::phases::sim::MODEL_OPTIONS), against what
//! it does on two golden runs (tests/golden/check/runs: van_rg, a vanilla red and green science factory; rs_rg, the
//! same planned and emitted by the Rust tools): every other option, added to no level at all and to L1 or taken from
//! L1, leaves the model built and the params the simulator reads as it runs as they were. An option the model learns
//! to build has to go onto the list (and the start form then offers it for the sim).
//!
//! The other way round is weaker (a layout without catalysts has no use for --exit-catalyst), so only the options
//! every layout has a use for are checked to change something.

use flow_sim::model::{model_from_blueprint, mods_of, raw_root_data, Protos};
use fo_check::{build_params, CheckInputs, GameEnv, Level, Options, Spec};
use fo_run::phases::sim::MODEL_OPTIONS;
use serde_json::{Map, Value};
use std::path::PathBuf;

/// The params the simulator reads as it runs (crates/flow-sim's load.rs and run.rs), besides the model itself.
const AT_RUN_TIME: &[&str] = &[
    "carrier_kit",
    "demand_of",
    "kit_after_s",
    "overflow",
    "relief",
    "seed_carriers",
    "seed_rates",
    "seed_stop",
    "seed_temps",
    "seed_through",
    "seeds",
    "sink_rates",
    "targets",
    "void_except",
    "history_s",
];

/// Options that change the model document but not what it runs: --flow-mod tags the machines with the mod's plan,
/// which the model carries, and runs no mod (flow_sim::model's parts list says so).
const TAGS_ONLY: &[&str] = &["--flow-mod"];

/// Arguments that give [s] a value other than [cur] (its value under the level), or None for an option the test
/// cannot give one (a file, the mods).
fn other_value(s: &Spec, cur: &Value) -> Option<Vec<String>> {
    let f = s.flag.to_string();
    Some(match s.kind {
        "flag" | "opt_float" | "opt_int" | "opt_choice" => vec![f],
        "float" => vec![f, format!("{}", cur.as_f64().map_or(3.0, |v| v * 0.5 + 1.0))],
        "int" => vec![f, format!("{}", cur.as_i64().map_or(3, |v| v + 3))],
        "choice" => vec![f, s.choices.iter().find(|c| Some(**c) != cur.as_str())?.to_string()],
        "str" => {
            let v = match s.field {
                "feed_items" => "iron-plate",
                "seed_add" => "water",
                "circuit_set" => "stock=3",
                "meter_fill" => "2:1",
                "robot" => "logistic-robot",
                _ => return None,
            };
            vec![f, v.to_string()]
        }
        _ => return None,
    })
}

struct Layout {
    name: String,
    inputs: CheckInputs,
    data: fo_core::data::data_model::RootData,
    protos: Protos,
    env: GameEnv,
}

impl Layout {
    fn load(name: &str) -> Layout {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/check/runs").join(name);
        let inputs = CheckInputs::from_run_folder(&dir).expect("run folder");
        let env = GameEnv::from_env();
        let text = fo_check::inputs::data_text("recipes.json", &env.repo).expect("base game data");
        Layout {
            name: name.into(),
            inputs,
            data: raw_root_data(&text).unwrap(),
            protos: Protos::built_in(&mods_of(&text)).unwrap(),
            env,
        }
    }

    /// The model built under [o] (without its params) and the params the simulator reads as it runs.
    fn build(&self, o: &Options) -> (Value, Value) {
        let p = build_params(&self.inputs, o, &self.env).expect("params");
        let b = model_from_blueprint(
            &Value::String(p.blueprint.clone()),
            &self.data,
            &self.protos,
            &p.params,
            &flow_sim::model::Options::default(),
        )
        .expect("model");
        let mut m = b.model;
        m.as_object_mut().unwrap().remove("params");
        let rt: Map<String, Value> =
            AT_RUN_TIME.iter().map(|k| (k.to_string(), p.params.get(*k).cloned().unwrap_or(Value::Null))).collect();
        (m, Value::Object(rt))
    }
}

/// A level's flags without the option at [i] (and its value).
fn without(level: &Level, i: usize) -> (String, Level) {
    let mut j = i + 1;
    while j < level.flags.len() && !level.flags[j].starts_with("--") {
        j += 1;
    }
    let mut less = level.clone();
    less.flags.drain(i..j);
    (level.flags[i].clone(), less)
}

#[test]
fn the_model_runs_without_the_other_options() {
    let specs = Options::specs();
    for f in MODEL_OPTIONS {
        assert!(specs.iter().any(|s| s.flag == *f), "{f} is no option of the check");
    }
    let bare = Level { name: "none", label: "", flags: vec![], warmup_s: 600, measure_s: 3600 };
    let l1 = Level::parse("L1").unwrap();
    let mut wrong = vec![];
    let mut changed = std::collections::BTreeSet::new();
    for name in ["van_rg", "rs_rg"] {
        let lay = Layout::load(name);
        for level in [&bare, &l1] {
            let base = lay.build(&level.options());
            let values = level.options().to_json();
            for s in specs.iter().filter(|s| s.group != "game") {
                let Some(extra) = other_value(s, &values[s.field]) else { continue };
                // (--circuit with L1's --pull-built is refused: the check says so.)
                let Ok(o) = level.options_with(&extra) else { continue };
                if fo_check::build_params(&lay.inputs, &o, &lay.env).is_err() {
                    continue;
                }
                if lay.build(&o) != base {
                    changed.insert(s.flag);
                    if !MODEL_OPTIONS.contains(&s.flag) && !TAGS_ONLY.contains(&s.flag) {
                        wrong.push(format!("{} on {} at {}: changes the model", extra.join(" "), lay.name, level.name));
                    }
                }
            }
            let mut i = 0;
            while i < level.flags.len() {
                let (flag, less) = without(level, i);
                i += less.flags.len().abs_diff(level.flags.len());
                if lay.build(&less.options()) != base {
                    changed.insert(specs.iter().find(|s| s.flag == flag).unwrap().flag);
                    if !MODEL_OPTIONS.contains(&flag.as_str()) && !TAGS_ONLY.contains(&flag.as_str()) {
                        wrong.push(format!("{flag} taken from {} on {}: changes the model", level.name, lay.name));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "options the model builds or runs but MODEL_OPTIONS leaves out:\n{}", wrong.join("\n"));
    // What every layout has a use for.
    for f in ["--warmup", "--measure", "--prime-all", "--circuit", "--pull-built", "--seed-stop", "--uncapped"] {
        assert!(changed.contains(f), "{f} changed nothing");
    }
}
