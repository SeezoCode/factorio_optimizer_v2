//! Parity of the machine column templates with the Kotlin version (tests/golden/templates.json.gz, written by
//! tests/golden/src/TemplateDump.java): every recorded call of layouts, columnRecipes, columnCapacity and
//! columnMachine run again on the same game data, configuration and plan, and compared exactly: each layout's size,
//! entities (field by field, in order), wires, ports, placement, score and notes, the note callback's lines word for
//! word, the recipe maps in order, the capacities. Every layout ours returns is also checked as a template must be
//! (it validates, has every port, holds every machine, is the size it claims: common::templates), and every recipe
//! map for sense, so the golden's real factory blocks (36 jobs, Pyanodon and Krastorio included) test behaviour too.
//! The golden is a regression check: where the Rust port fixes a Kotlin bug (docs/RUST_PORT.md, Known differences)
//! it is written again.

mod common;

use common::kotlin::*;
use common::templates::{column_recipes_faults, template_faults};
use fo_core::blocks::{column_capacity, column_machine, column_recipes, layouts};
use fo_core::config::RunConfiguration;
use fo_core::data::{load_root_data, RootData};
use fo_core::geom::PlacedEntity;
use fo_core::plan::{prepare, MachineInstance, ProductionPlan};
use fo_core::search::TrialResult;
use fo_core::validate::{OutputSpec, SourceSpec};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

fn read_gz(path: &std::path::Path) -> Value {
    let mut s = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(std::fs::File::open(path).expect("golden file")), &mut s)
        .expect("gzip");
    serde_json::from_str(&s).expect("json")
}

fn same<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: T, ours: T) -> Option<String> {
    (kotlin != ours).then(|| format!("{}: {:?} vs Kotlin's {:?}", what, ours, kotlin))
}

/// Where layout [r] differs from the Kotlin one [k], or none.
fn trial_diff(k: &Value, r: &TrialResult) -> Option<String> {
    let layout = r.layout.as_ref().expect("a template has its layout");
    let wires: Vec<(usize, usize)> =
        k["wires"].as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize)).collect();
    let ents: Vec<PlacedEntity> = k["entities"].as_array().unwrap().iter().map(entity).collect();
    let srcs: Vec<SourceSpec> = k["sources"].as_array().unwrap().iter().map(source).collect();
    let outs: Vec<OutputSpec> = k["outputs"].as_array().unwrap().iter().map(output).collect();
    same(
        "size, seed, stage",
        (k["success"].as_bool().unwrap(), int(&k["w"]), int(&k["h"]), k["seed"].as_i64().unwrap(), k["stage"].as_str().unwrap()),
        (r.success, r.w, r.h, r.seed, r.stage.as_str()),
    )
    .or_else(|| list_diff("notes", &strs(&k["notes"]).unwrap(), &r.notes))
    .or_else(|| same("layout size", (int(&k["layoutW"]), int(&k["layoutH"])), (layout.w, layout.h)))
    .or_else(|| list_diff("entities", &ents, &layout.entities))
    .or_else(|| list_diff("wires", &wires, &layout.wires))
    .or_else(|| {
        same(
            "label, tiles, circuit wires",
            (k["label"].as_str().unwrap(), int(&k["tiles"]) as usize, int(&k["circuitWires"]) as usize),
            (layout.label.as_str(), layout.tiles.len(), layout.circuit_wires.len()),
        )
    })
    .or_else(|| list_diff("sources", &srcs, &r.sources))
    .or_else(|| list_diff("outputs", &outs, &r.outputs))
    .or_else(|| same("placement", Some(placement(&k["placement"])), r.placement.clone()))
    .or_else(|| same("score", num(&k["score"]).to_bits(), r.score.to_bits()).map(|_| format!("score {} vs Kotlin's {}", r.score, num(&k["score"]))))
}

/// The game data of a setup record: its file (whose tables a call needs registered) and the data itself.
struct Setup {
    file: String,
    data: Arc<RootData>,
}

#[derive(Default)]
struct State {
    setups: HashMap<String, Setup>,
    configs: HashMap<String, (String, RunConfiguration)>,
    plans: HashMap<String, ProductionPlan>,
    goldens: HashMap<String, ProductionPlan>,
}

impl State {
    /// The setup and configuration of config record [id], its game tables registered as the Kotlin dump had them.
    fn config(&self, id: &str) -> (&Setup, &RunConfiguration) {
        let (sid, c) = &self.configs[id];
        let s = &self.setups[sid];
        load_root_data(&s.file).expect("game data");
        (s, c)
    }
}

/// Runs record [c] (or takes in its setup, configuration or plan): the difference from the Kotlin result, if any.
fn check(c: &Value, st: &mut State) -> Option<String> {
    let fname = c["fn"].as_str().unwrap();
    match fname {
        "setup" => {
            let file = c["data"].as_str().unwrap().to_string();
            let base = load_root_data(&file).expect("game data");
            let data = match c["job"].as_str() {
                None => base,
                Some(job) => {
                    let config0 = RunConfiguration::parse(job).expect("job");
                    load_root_data(&file).expect("game data");
                    Arc::new(prepare(&base, &config0).0)
                }
            };
            st.setups.insert(c["id"].as_str().unwrap().to_string(), Setup { file, data });
            None
        }
        "config" => {
            let config = RunConfiguration::parse(&c["config"].to_string()).expect("Kotlin configuration reads back");
            st.configs.insert(c["id"].as_str().unwrap().to_string(), (c["setup"].as_str().unwrap().to_string(), config));
            None
        }
        "plan" => {
            let plan = match c["golden"].as_str() {
                Some(path) => st
                    .goldens
                    .entry(path.to_string())
                    .or_insert_with(|| {
                        let g = read_gz(&common::root().join(path));
                        ProductionPlan::parse(&g["plan"].to_string()).expect("plan golden")
                    })
                    .clone(),
                None => ProductionPlan::parse(&c["plan"].to_string()).expect("Kotlin plan reads back"),
            };
            st.plans.insert(c["id"].as_str().unwrap().to_string(), plan);
            None
        }
        "layouts" => {
            let plan = &st.plans[c["plan"].as_str().unwrap()];
            let (s, config) = st.config(c["config"].as_str().unwrap());
            let mut config = config.clone();
            if let Some(a) = c["aspect"].as_f64() {
                config.box_.aspect = a;
            }
            let mut notes: Vec<String> = vec![];
            let ours = layouts(&s.data, &config, plan, &mut |n| notes.push(n));
            let name = c["name"].as_str().unwrap();
            let fault =
                ours.iter().enumerate().find_map(|(i, t)| template_faults(&s.data, &config, plan, t).map(|f| (i, f)));
            if let Some((i, f)) = fault {
                return Some(format!("{}: layout {} ({} x {}) is no template: {}", name, i, ours[i].w, ours[i].h, f));
            }
            let k = &c["result"];
            if k.get("error").is_some() {
                return Some(format!("{}: Kotlin failed with {}", name, k["error"]));
            }
            let kts = k.as_array().unwrap();
            list_diff("notes", &strs(&c["notes"]).unwrap(), &notes)
                .or_else(|| {
                    same(
                        "layouts",
                        kts.iter().map(|t| format!("{}x{}", t["w"], t["h"])).collect::<Vec<_>>(),
                        ours.iter().map(|t| format!("{}x{}", t.w, t.h)).collect(),
                    )
                })
                .or_else(|| kts.iter().zip(&ours).enumerate().find_map(|(i, (kt, t))| trial_diff(kt, t).map(|d| format!("layout {i}: {d}"))))
                .map(|d| format!("{}: {}", name, d))
        }
        "columnRecipes" => {
            let plan = &st.plans[c["plan"].as_str().unwrap()];
            let (_, config) = st.config(c["config"].as_str().unwrap());
            let a = ints(&c["args"]);
            let ours = column_recipes(plan, config, a[0], a[1], a[2], a[3]);
            if let Some(f) = column_recipes_faults(plan, config, a[0], a[1], a[2], a[3], &ours) {
                return Some(format!("columnRecipes {:?}: {}", a, f));
            }
            let theirs: IndexMap<String, i32> =
                c["result"]["$map"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap().to_string(), int(&e[1]))).collect();
            let (k, r): (Vec<_>, Vec<_>) = (theirs.into_iter().collect(), ours.into_iter().collect());
            list_diff(&format!("columnRecipes {:?}", a), &k, &r)
        }
        "columnCapacity" => {
            let plan = &st.plans[c["plan"].as_str().unwrap()];
            let (_, config) = st.config(c["config"].as_str().unwrap());
            let recipe = c["recipe"].as_str().unwrap();
            let mut ms: Vec<MachineInstance> = plan.machines.iter().filter(|m| m.recipe == recipe).cloned().collect();
            if let Some(t) = c["take"].as_i64() {
                ms.truncate(t as usize);
            }
            let (margin, modules) = (num(&c["margin"]), int(&c["modules"]));
            same(&format!("columnCapacity of {} ({}, {})", recipe, margin, modules), int(&c["result"]), column_capacity(&ms, config, margin, modules))
        }
        "columnMachine" => {
            let plan = &st.plans[c["plan"].as_str().unwrap()];
            let k: Vec<bool> = c["result"].as_array().unwrap().iter().map(|b| b.as_bool().unwrap()).collect();
            let r: Vec<bool> = plan.machines.iter().map(column_machine).collect();
            list_diff("columnMachine", &k, &r)
        }
        f => panic!("unknown record {}", f),
    }
}

#[test]
fn templates_match_kotlin() {
    // (TEMPLATE_GOLDEN=<file.json.gz>: another dump, e.g. while one is being made.)
    let golden = match std::env::var("TEMPLATE_GOLDEN") {
        Ok(p) => read_gz(std::path::Path::new(&p)),
        Err(_) => common::golden("templates.json.gz"),
    };
    // (Game data files by their path from the repository.)
    std::env::set_current_dir(common::root()).expect("cd to the repository");
    let mut st = State::default();
    let mut bad: Vec<String> = vec![];
    let mut calls: IndexMap<String, (usize, usize)> = IndexMap::new();
    let t0 = Instant::now();
    for c in golden.as_array().unwrap() {
        let fname = c["fn"].as_str().unwrap();
        let t = Instant::now();
        let d = check(c, &mut st);
        if matches!(fname, "setup" | "config" | "plan") {
            continue;
        }
        // (columnMachine: one record for the plan, a call per machine.)
        let n = if fname == "columnMachine" { c["result"].as_array().unwrap().len() } else { 1 };
        let e = calls.entry(fname.to_string()).or_default();
        e.0 += n;
        if fname == "layouts" {
            eprintln!(
                "  {} ({} ms): {}",
                c["name"].as_str().unwrap(),
                t.elapsed().as_millis(),
                if d.is_none() { "exact" } else { "DIFFERS" }
            );
        }
        match d {
            None => e.1 += n,
            Some(d) => {
                eprintln!("    {}", d);
                bad.push(d);
            }
        }
    }
    for (f, (n, ok)) in &calls {
        eprintln!("{}: {} of {} calls exact", f, ok, n);
    }
    eprintln!("{} ms", t0.elapsed().as_millis());
    assert!(bad.is_empty(), "{} calls differ, the first: {}", bad.len(), bad[0]);
}
