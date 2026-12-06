//! Parity of the whole trial with the Kotlin version: every trial in tests/golden/trials (written by
//! tests/golden/src/TrialDump.java) runs again at the same box and seed, and every stage must make the same thing, in
//! the same order: the model, clusters, the starting placement and every anneal, every routing run, spread and nudge,
//! ring ports, port ends, controls, harness, beacons, drains, heat, poles, the layout and its errors; then the trial's
//! result (stage, score, starting temperature, layout, placement, errors, notes, ports, summary, heat ports). A trial
//! that differs on purpose (fixed orders where Kotlin's came from Java's hash tables and priority queues, the shuffles
//! of the endgame and the nudges) passes while it runs as blessed (common::Blessed,
//! tests/golden/blessed/trial_parity.json).
//!
//! The Kotlin endgame had no time limit when the goldens were taken (TrialTrace.untimed), so neither has this one here,
//! and the trials have no deadline.
//!
//! Set FO_TRIAL_FILTER to a substring of the file names to run only those.

mod common;

use common::kotlin::*;
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::geom::{Layout, PlacedEntity, Tile};
use fo_core::place::{AnnealStats, Cluster, Placement};
use fo_core::plan::{prepare, ProductionPlan};
use fo_core::search::{run_trial, AttemptSummary, TrialEvent, TrialResult, TrialSetup};
use fo_core::validate::{ErrorType, OutputSpec, SourceSpec, ValidationError};
use serde_json::Value;
use std::fmt::Debug;
use std::time::Instant;

fn same<T: PartialEq + Debug>(what: &str, kotlin: T, ours: T) -> Option<String> {
    if kotlin == ours {
        None
    } else {
        Some(format!("{}: {:?} vs Kotlin's {:?}", what, ours, kotlin))
    }
}

/// The first of several checks that fails.
macro_rules! first {
    ($($e:expr),* $(,)?) => {{
        let mut d: Option<String> = None;
        $( if d.is_none() { d = $e; } )*
        d
    }};
}

fn entities(v: &Value) -> Vec<PlacedEntity> {
    v.as_array().unwrap_or_else(|| panic!("entities: {}", v)).iter().map(entity).collect()
}
fn sources(v: &Value) -> Vec<SourceSpec> {
    v.as_array().unwrap().iter().map(source).collect()
}
fn outputs(v: &Value) -> Vec<OutputSpec> {
    v.as_array().unwrap().iter().map(output).collect()
}
fn strings(v: &Value) -> Vec<String> {
    strs(v).unwrap_or_default()
}
fn pairs(v: &Value) -> Vec<(usize, usize)> {
    v.as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize)).collect()
}
fn triples(v: &Value) -> Vec<(usize, usize, i32)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize, int(&p["third"])))
        .collect()
}

fn placement_diff(what: &str, k: &Value, ours: Option<&Placement>) -> Option<String> {
    match (k.is_null(), ours) {
        (true, None) => None,
        (true, Some(_)) => Some(format!("{}: a placement vs Kotlin's none", what)),
        (false, None) => Some(format!("{}: none vs Kotlin's placement", what)),
        (false, Some(p)) => {
            let kp = placement(k);
            let key = |p: &Placement| -> Vec<(i32, i32, i32, &'static str, bool)> {
                p.machines.iter().map(|m| (m.id, m.x, m.y, m.rot.name(), m.mirror)).collect()
            };
            first!(
                same(&format!("{} box", what), (kp.w, kp.h), (p.w, p.h)),
                list_diff(&format!("{} machines", what), &key(&kp), &key(p)),
            )
        }
    }
}

fn anneal_stats_diff(k: &Value, s: &AnnealStats) -> Option<String> {
    let ks = AnnealStats {
        initial_cost: num(&k["initialCost"]),
        final_cost: num(&k["finalCost"]),
        t0: num(&k["t0"]),
        moves: k["moves"].as_i64().unwrap(),
        temperatures: int(&k["temperatures"]),
    };
    same("anneal stats", ks, s.clone())
}

fn clusters_diff(k: &Value, ours: &[Cluster]) -> Option<String> {
    let ks: Vec<Cluster> = k
        .as_array()
        .unwrap()
        .iter()
        .map(|c| Cluster {
            members: ints(&c["members"]).into_iter().map(|m| m as usize).collect(),
            dx: ints(&c["dx"]),
            dy: ints(&c["dy"]),
            kind: c["kind"].as_str().unwrap().to_string(),
        })
        .collect();
    list_diff("clusters", &ks, ours)
}

fn ports_diff(what: &str, k: &Value, es: &[PlacedEntity], ss: &[SourceSpec], os: &[OutputSpec]) -> Option<String> {
    first!(
        list_diff(&format!("{} entities", what), &entities(&k["entities"]), es),
        list_diff(&format!("{} sources", what), &sources(&k["sources"]), ss),
        list_diff(&format!("{} outputs", what), &outputs(&k["outputs"]), os),
    )
}

fn errors(v: &Value) -> Vec<ValidationError> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| ValidationError {
            type_: ErrorType::from_name(e["type"].as_str().unwrap()).unwrap_or_else(|| panic!("error type {}", e["type"])),
            tile: tile(&e["tile"]),
            message: e["message"].as_str().unwrap().to_string(),
        })
        .collect()
}

fn layout_diff(what: &str, k: &Value, l: Option<&Layout>) -> Option<String> {
    let l = match (k.is_null(), l) {
        (true, None) => return None,
        (true, Some(_)) => return Some(format!("{}: a layout vs Kotlin's none", what)),
        (false, None) => return Some(format!("{}: none vs Kotlin's layout", what)),
        (false, Some(l)) => l,
    };
    let ground: Vec<(String, i32, i32)> = k["tiles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["name"].as_str().unwrap().to_string(), int(&t["x"]), int(&t["y"])))
        .collect();
    let ours_ground: Vec<(String, i32, i32)> = l.tiles.iter().map(|t| (t.name.clone(), t.x, t.y)).collect();
    first!(
        same(&format!("{} box", what), (int(&k["w"]), int(&k["h"])), (l.w, l.h)),
        list_diff(&format!("{} entities", what), &entities(&k["entities"]), &l.entities),
        list_diff(&format!("{} wires", what), &pairs(&k["wires"]), &l.wires),
        same(&format!("{} label", what), k["label"].as_str().unwrap(), l.label.as_str()),
        list_diff(&format!("{} tiles", what), &ground, &ours_ground),
        list_diff(&format!("{} circuit wires", what), &triples(&k["circuitWires"]), &l.circuit_wires),
    )
}

fn summary_diff(k: &Value, s: Option<&AttemptSummary>) -> Option<String> {
    let s = match (k.is_null(), s) {
        (true, None) => return None,
        (true, Some(_)) => return Some("summary: one vs Kotlin's none".to_string()),
        (false, None) => return Some("summary: none vs Kotlin's".to_string()),
        (false, Some(s)) => s,
    };
    let hot: Vec<(Tile, Vec<i32>)> =
        k["hotspots"]["$map"].as_array().unwrap().iter().map(|e| (tile(&e[0]), ints(&e[1]))).collect();
    let ours_hot: Vec<(Tile, Vec<i32>)> = s.hotspots.iter().map(|(t, v)| (*t, v.clone())).collect();
    first!(
        same("summary rounds", int(&k["rounds"]), s.rounds),
        same("summary overuse", int(&k["overuse"]), s.overuse),
        list_diff("summary failed nets", &ints(&k["failedNets"]), &s.failed_nets),
        list_diff("summary hotspots", &hot, &ours_hot),
    )
}

/// Where a stage's output differs from the Kotlin one ([stage], [k]), or none.
fn event_diff(stage: &str, k: &Value, e: &TrialEvent<'_>) -> Option<String> {
    let ours_stage = match e {
        TrialEvent::Model { .. } => "model",
        TrialEvent::Clusters(_) => "clusters",
        TrialEvent::Start { .. } => "start",
        TrialEvent::Anneal { .. } => "anneal",
        TrialEvent::Route { .. } => "route",
        TrialEvent::Spread { .. } => "spread",
        TrialEvent::Nudge { .. } => "nudge",
        TrialEvent::Ringed { .. } => "ringed",
        TrialEvent::Ends(_) => "ends",
        TrialEvent::Control { .. } => "control",
        TrialEvent::Harness(_) => "harness",
        TrialEvent::Beacons(_) => "beacons",
        TrialEvent::Drains(_) => "drains",
        TrialEvent::Heat0(_) => "heat0",
        TrialEvent::Poles { .. } => "poles",
        TrialEvent::Heat1(_) => "heat1",
        TrialEvent::Layout { .. } => "layout",
    };
    if ours_stage != stage {
        return Some(format!("stage {} vs Kotlin's {}", ours_stage, stage));
    }
    let none_or = |what: &str, present: bool| -> Option<String> {
        if k.is_null() == !present {
            None
        } else {
            Some(format!("{}: {} vs Kotlin's {}", what, if present { "one" } else { "none" }, if k.is_null() { "none" } else { "one" }))
        }
    };
    match e {
        TrialEvent::Model { w, h, seed, statics, spots, lattice, beacon_lattice } => first!(
            same("model box", (int(&k[0]), int(&k[1])), (*w, *h)),
            same("model seed", k[2].as_i64().unwrap(), *seed),
            tile_set_diff("static obstacles", &tiles(&k[3]), statics),
            list_diff("beacon spots", &tiles(&k[4]), spots),
            same("lattices", (k[5].as_bool().unwrap(), k[6].as_bool().unwrap()), (*lattice, *beacon_lattice)),
        ),
        TrialEvent::Clusters(cs) => clusters_diff(k, cs),
        TrialEvent::Start { kind, placement } => first!(
            same("start", k[0].as_str().unwrap(), *kind),
            placement_diff("start placement", &k[1], placement.as_ref()),
        ),
        TrialEvent::Anneal { stats, placement } => {
            first!(anneal_stats_diff(&k[0], stats), placement_diff("anneal placement", &k[1], Some(placement)))
        }
        TrialEvent::Route { label, result } => first!(
            same("route label", k[0].as_str().unwrap(), label.as_str()),
            result_diff(&k[1], result).map(|d| format!("{}: {}", label, d)),
        ),
        TrialEvent::Spread { moved, placement } => first!(
            same("spread moved", int(&k[0]) as usize, *moved),
            placement_diff("spread placement", &k[1], Some(placement)),
        ),
        TrialEvent::Nudge { moved, placement } => first!(
            same("nudge moved", k[0].as_i64().map(|m| m as usize), *moved),
            placement_diff("nudge placement", &k[1], Some(placement)),
        ),
        TrialEvent::Ringed { attempt, ringed } => first!(
            same("ringed attempt", int(&k[0]), *attempt),
            ports_diff("ringed", &k[1], &ringed.entities, &ringed.sources, &ringed.outputs),
        ),
        TrialEvent::Ends(ends) => first!(
            ports_diff("ends", k, &ends.entities, &ends.sources, &ends.outputs),
            tile_set_diff("ends outside", &tiles(&k["outside"]), &ends.outside.iter().copied().collect::<Vec<Tile>>()),
            list_diff("ends missing", &strings(&k["missing"]), &ends.missing),
        ),
        TrialEvent::Control { ctl0, ctl1, ctl } => {
            let mut d = None;
            for (i, c) in [ctl0, ctl1, ctl].iter().enumerate() {
                let kc = &k[i];
                d = first!(
                    d,
                    list_diff(&format!("control {} entities", i), &entities(&kc["entities"]), &c.entities),
                    list_diff(&format!("control {} circuit wires", i), &triples(&kc["circuitWires"]), &c.circuit_wires),
                    list_diff(&format!("control {} notes", i), &strings(&kc["notes"]), &c.notes),
                );
            }
            d
        }
        TrialEvent::Harness(hn) => first!(
            none_or("harness", hn.is_some()),
            hn.and_then(|hn| first!(
                list_diff("harness entities", &entities(&k["entities"]), &hn.entities),
                tile_set_diff("harness tiles", &tiles(&k["tiles"]), &hn.tiles.iter().copied().collect::<Vec<Tile>>()),
                list_diff("harness warnings", &strings(&k["warnings"]), &hn.warnings),
            )),
        ),
        TrialEvent::Beacons(b) => first!(
            none_or("beacons", b.is_some()),
            b.and_then(|b| first!(
                list_diff("beacons", &entities(&k["beacons"]), &b.beacons),
                list_diff("beacons short", &tiles(&k["short"]), &b.short),
            )),
        ),
        TrialEvent::Drains(d) => first!(
            none_or("drains", d.is_some()),
            d.and_then(|d| first!(
                same("drains ok", k["ok"].as_bool().unwrap(), d.ok),
                list_diff("drains", &entities(&k["drains"]), &d.drains),
                list_diff("drains stuck", &tiles(&k["stuck"]), &d.stuck.iter().copied().collect::<Vec<Tile>>()),
            )),
        ),
        TrialEvent::Heat0(hr) | TrialEvent::Heat1(hr) => first!(
            none_or(stage, hr.is_some()),
            hr.and_then(|hr| first!(
                same(&format!("{} ok", stage), k["ok"].as_bool().unwrap(), hr.ok),
                list_diff(&format!("{} entities", stage), &entities(&k["entities"]), &hr.entities),
                list_diff(&format!("{} pipes", stage), &entities(&k["pipes"]), &hr.pipes),
                list_diff(&format!("{} ports", stage), &tiles(&k["ports"]), &hr.ports),
                list_diff(&format!("{} cold", stage), &entities(&k["cold"]), &hr.cold),
            )),
        ),
        TrialEvent::Poles { poles, wires, ok, uncovered } => first!(
            list_diff("poles", &entities(&k[0]), poles),
            list_diff("pole wires", &pairs(&k[1]), wires),
            same("poles ok", k[2].as_bool().unwrap(), *ok),
            list_diff("uncovered", &tiles(&k[3]), uncovered),
        ),
        TrialEvent::Layout { layout, errors: es } => first!(
            layout_diff("layout", &k[0], Some(layout)),
            list_diff("layout errors", &errors(&k[1]), es),
        ),
    }
}

/// Where the trial's result differs from the Kotlin one, or none.
fn trial_result_diff(k: &Value, r: &TrialResult) -> Option<String> {
    first!(
        same("stage", k["stage"].as_str().unwrap(), r.stage.as_str()),
        same("success", k["success"].as_bool().unwrap(), r.success),
        same("score", num(&k["score"]), r.score),
        same("anneal t0", num(&k["anneal_t0"]), r.anneal_t0),
        layout_diff("result layout", &k["layout"], r.layout.as_ref()),
        placement_diff("result placement", &k["placement"], r.placement.as_ref()),
        list_diff("result errors", &errors(&k["errors"]), &r.errors),
        list_diff("notes", &strings(&k["notes"]), &r.notes),
        list_diff("result sources", &sources(&k["sources"]), &r.sources),
        list_diff("result outputs", &outputs(&k["outputs"]), &r.outputs),
        summary_diff(&k["summary"], r.summary.as_ref()),
        list_diff("heat ports", &tiles(&k["heat_ports"]), &r.heat_ports),
    )
}

#[derive(Default)]
struct Tally {
    trials: usize,
    ok: usize,
    events: usize,
    failures: Vec<String>,
}

fn run_file(path: &std::path::Path, tally: &mut Tally, blessed: &mut common::Blessed) {
    let g = {
        let f = std::fs::File::open(path).unwrap();
        let mut s = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(f), &mut s).unwrap();
        serde_json::from_str::<Value>(&s).unwrap()
    };
    let name = g["name"].as_str().unwrap().to_string();
    let base = load_root_data(g["data"].as_str().unwrap()).expect("game data");
    let text = std::fs::read_to_string(common::root().join(g["file"].as_str().unwrap())).expect("job file");
    let config0 = RunConfiguration::parse(&text).expect("job");
    let (data, config) = prepare(&base, &config0);
    let plan: ProductionPlan = serde_json::from_value(g["plan"].clone()).expect("plan");
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    for t in g["trials"].as_array().unwrap() {
        let (size, seed) = (int(&t["size"]), t["seed"].as_i64().unwrap());
        let label = format!("{} {} seed {}", name, size, seed);
        let events: Vec<(&str, &Value)> =
            t["events"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap(), &e[1])).collect();
        let mut setup = TrialSetup::new(&data, &plan, &config, &tuning, size, size, seed);
        setup.untimed_endgame = true;
        let mut i = 0usize;
        let mut diff: Option<String> = None;
        // Everything the trial made (timings left out), for the blessed digest.
        let mut dg = common::Digest::default();
        let t0 = Instant::now();
        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_trial(&setup, &mut |e| {
                match &e {
                    TrialEvent::Route { label, result } => dg.add_debug(&(label, untimed_route(result))),
                    e => dg.add_debug(e),
                }
                if diff.is_none() {
                    diff = match events.get(i) {
                        None => Some(format!("event {}: an extra event after Kotlin's {}", i, events.len())),
                        Some((stage, k)) => event_diff(stage, k, &e).map(|d| format!("event {} ({}): {}", i, stage, d)),
                    };
                }
                i += 1;
            })
        }));
        let secs = t0.elapsed().as_secs_f64();
        match &run {
            Ok(r) => dg.add_debug(&TrialResult { millis: 0, route: r.route.as_ref().map(untimed_route), ..r.clone() }),
            Err(_) => dg.add("panicked"),
        }
        tally.trials += 1;
        tally.events += i.min(events.len());
        let diff = match &run {
            // (The events up to the panic matched unless [diff] says otherwise.)
            Err(_) => Some(diff.unwrap_or_else(|| format!("panicked after {} matching events", i))),
            Ok(result) => first!(
                diff,
                if i < events.len() {
                    Some(format!("{} events vs Kotlin's {} (next: {})", i, events.len(), events[i].0))
                } else {
                    None
                },
                trial_result_diff(&t["result"], result).map(|d| format!("result: {}", d)),
            ),
        };
        match blessed.check(&label, diff, dg.hex()) {
            None => {
                tally.ok += 1;
                let stage = run.as_ref().map(|r| r.stage.as_str()).unwrap_or("?");
                eprintln!("  {}: ok ({}, {} events, {:.2}s, Kotlin {:.2}s)", label, stage, i, secs, num(&t["seconds"]));
            }
            Some(d) => {
                eprintln!("  {}: {}", label, d);
                tally.failures.push(format!("{}: {}", label, d));
            }
        }
    }
}

#[test]
fn trials_match_kotlin() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let filter = std::env::var("FO_TRIAL_FILTER").ok();
            let mut files: Vec<_> = std::fs::read_dir(common::root().join("tests/golden/trials"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.to_string_lossy().ends_with(".json.gz"))
                .filter(|p| {
                    filter.as_ref().is_none_or(|f| p.file_name().unwrap().to_string_lossy().contains(f.as_str()))
                })
                .collect();
            files.sort();
            let mut tally = Tally::default();
            let mut blessed = common::Blessed::load("trial_parity");
            for f in &files {
                eprintln!("{}", f.file_name().unwrap().to_string_lossy());
                run_file(f, &mut tally, &mut blessed);
            }
            blessed.save();
            eprintln!("{}/{} trials identical or blessed ({} events)", tally.ok, tally.trials, tally.events);
            for f in &tally.failures {
                eprintln!("FAIL {}", f);
            }
            assert!(tally.failures.is_empty(), "{} failures", tally.failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
