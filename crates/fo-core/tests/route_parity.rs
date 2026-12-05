//! Parity of the router with the Kotlin version: every routing run in tests/golden/trials (written by
//! tests/golden/src/TrialDump.java) is run again on the same placement, obstacles and tuning, and its result must be
//! the same: entities, iterations, overuse, congestion history (exact `f32` values, in Java's order), sources and
//! outputs, conflicts, direct insertion, chain statistics and the log, line by line.
//!
//! The runs are the trial's feedback rounds ("round N", on the placement of the anneal before it), its spread retries
//! ("spread N", endgame seed 100 + N) and its near misses ("near miss N", the endgame given more rounds, seed N). The
//! Kotlin endgame had no time limit when the goldens were taken (TrialTrace.untimed), so neither has this one here.
//!
//! Set FO_ROUTE_FILTER to a substring of the file names to run only those.

mod common;

use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::geom::{CircuitCondition, Dir, Kind, PlacedEntity, Rect, Tile};
use fo_core::place::{PlacedMachine, Placement};
use fo_core::plan::{beacon_spec, prepare, ProductionPlan};
use fo_core::power::{beacon_needs, pick_beacon_spots};
use indexmap::IndexMap;
use fo_core::route::{route, RouteProblem, RouteResult};
use fo_core::validate::{OutputSpec, SourceSpec};
use serde_json::Value;
use std::time::Instant;

const KINDS: [Kind; 19] = [
    Kind::Machine,
    Kind::Belt,
    Kind::UgIn,
    Kind::UgOut,
    Kind::Splitter,
    Kind::Inserter,
    Kind::Chest,
    Kind::Pole,
    Kind::InfinityPipe,
    Kind::InfinityChest,
    Kind::Pipe,
    Kind::PipeUg,
    Kind::Tank,
    Kind::Beacon,
    Kind::LoaderIn,
    Kind::LoaderOut,
    Kind::HeatPipe,
    Kind::Valve,
    Kind::Roboport,
];

fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or_else(|| panic!("int: {}", v)) as i32
}
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("number: {}", v))
}
fn tile(v: &Value) -> Tile {
    Tile::new(int(&v[0]), int(&v[1]))
}
fn tiles(v: &Value) -> Vec<Tile> {
    v.as_array().unwrap().iter().map(tile).collect()
}
fn ints(v: &Value) -> Vec<i32> {
    v.as_array().unwrap().iter().map(int).collect()
}
fn string(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string())
}
fn strs(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
}
fn get<'v>(v: &'v Value, k: &str) -> &'v Value {
    v.get(k).unwrap_or(&Value::Null)
}
fn flag(v: &Value, k: &str) -> bool {
    get(v, k).as_bool().unwrap_or(false)
}
fn cond(v: &Value) -> Option<CircuitCondition> {
    if v.is_null() {
        return None;
    }
    Some(CircuitCondition::new(
        v["signal"].as_str().unwrap(),
        v["comparator"].as_str().unwrap(),
        int(&v["constant"]),
        v["fluid"].as_bool().unwrap(),
    ))
}

fn placement(v: &Value) -> Placement {
    Placement {
        w: int(&v["w"]),
        h: int(&v["h"]),
        machines: v["machines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| PlacedMachine {
                id: int(&m["id"]),
                x: int(&m["x"]),
                y: int(&m["y"]),
                rot: Dir::from_name(m["rot"].as_str().unwrap()),
                mirror: m["mirror"].as_bool().unwrap(),
            })
            .collect(),
    }
}

fn entity(v: &Value) -> PlacedEntity {
    let k = v["kind"].as_str().unwrap();
    let kind = *KINDS.iter().find(|x| x.name() == k).unwrap_or_else(|| panic!("kind {}", k));
    assert!(get(v, "seeds").is_null(), "seeds in a routed entity");
    PlacedEntity {
        w: int(&v["w"]),
        h: int(&v["h"]),
        recipe: string(get(v, "recipe")),
        item: string(get(v, "item")),
        fluid: string(get(v, "fluid")),
        net: get(v, "net").as_i64().map(|x| x as i32),
        mirror: flag(v, "mirror"),
        drain: flag(v, "drain"),
        circuit: cond(get(v, "circuit")),
        modules: strs(get(v, "modules")),
        blacklist: strs(get(v, "blacklist")),
        whitelist: strs(get(v, "whitelist")),
        keep_at_most: get(v, "keepAtMost").as_f64(),
        read_belt: flag(v, "readBelt"),
        read_contents: flag(v, "readContents"),
        request: get(v, "request").as_i64().map(|x| x as i32),
        bar: get(v, "bar").as_i64().map(|x| x as i32),
        logistic: cond(get(v, "logistic")),
        ..PlacedEntity::new(
            v["name"].as_str().unwrap(),
            kind,
            int(&v["x"]),
            int(&v["y"]),
            Dir::from_name(v["dir"].as_str().unwrap()),
        )
    }
}

fn source(v: &Value) -> SourceSpec {
    SourceSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        lane: int(&v["lane"]),
        port: int(&v["port"]),
        requester: v["requester"].as_bool().unwrap(),
        ..SourceSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}

fn output(v: &Value) -> OutputSpec {
    OutputSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        port: int(&v["port"]),
        local: v["local"].as_bool().unwrap(),
        sink: if v["sink"].is_null() { None } else { Some(tile(&v["sink"])) },
        bot: v["bot"].as_bool().unwrap(),
        ..OutputSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}

/// The first difference of two lists, by index (or their lengths).
fn list_diff<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: &[T], rust: &[T]) -> Option<String> {
    for (i, (k, r)) in kotlin.iter().zip(rust).enumerate() {
        if k != r {
            return Some(format!("{}[{}]: {:?} vs Kotlin's {:?}", what, i, r, k));
        }
    }
    if kotlin.len() != rust.len() {
        let extra = if rust.len() > kotlin.len() {
            format!("extra {:?}", &rust[kotlin.len()])
        } else {
            format!("missing {:?}", &kotlin[rust.len()])
        };
        return Some(format!("{}: {} vs Kotlin's {} ({})", what, rust.len(), kotlin.len(), extra));
    }
    None
}

/// Where [ours] differs from the Kotlin result [k], or none.
fn result_diff(k: &Value, ours: &RouteResult) -> Option<String> {
    let scalars = [
        ("success", k["success"].as_bool().unwrap().to_string(), ours.success.to_string()),
        ("iterations", int(&k["iterations"]).to_string(), ours.iterations.to_string()),
        ("overuse", int(&k["overuse"]).to_string(), ours.overuse.to_string()),
        ("chains", int(&k["chains"]).to_string(), ours.chains.to_string()),
    ];
    let log: Vec<String> = k["log"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
    // The log first: it says the most about where the runs parted.
    if let Some(d) = list_diff("log", &log, &ours.log) {
        return Some(d);
    }
    for (what, theirs, mine) in scalars {
        if theirs != mine {
            return Some(format!("{}: {} vs Kotlin's {}", what, mine, theirs));
        }
    }
    let ents: Vec<PlacedEntity> = k["entities"].as_array().unwrap().iter().map(entity).collect();
    if let Some(d) = list_diff("entities", &ents, &ours.entities) {
        return Some(d);
    }
    if let Some(d) = list_diff("failedNets", &ints(&k["failedNets"]), &ours.failed_nets) {
        return Some(d);
    }
    let hist: Vec<(Tile, f64)> =
        k["history"]["$map"].as_array().unwrap().iter().map(|e| (tile(&e[0]), num(&e[1]))).collect();
    let ours_hist: Vec<(Tile, f64)> = ours.history.iter().map(|(t, v)| (*t, *v)).collect();
    if let Some(d) = list_diff("history", &hist, &ours_hist) {
        return Some(d);
    }
    let raw: Vec<f32> = k["rawHistory"].as_array().unwrap().iter().map(|v| num(v) as f32).collect();
    if let Some(d) = list_diff("rawHistory", &raw, &ours.raw_history) {
        return Some(d);
    }
    let srcs: Vec<SourceSpec> = k["sources"].as_array().unwrap().iter().map(source).collect();
    if let Some(d) = list_diff("sources", &srcs, &ours.sources) {
        return Some(d);
    }
    let outs: Vec<OutputSpec> = k["outputs"].as_array().unwrap().iter().map(output).collect();
    if let Some(d) = list_diff("outputs", &outs, &ours.outputs) {
        return Some(d);
    }
    if let Some(d) = list_diff("conflicts", &tiles(&k["conflicts"]), &ours.conflicts) {
        return Some(d);
    }
    if let Some(d) = list_diff("unreached", &tiles(&k["unreached"]), &ours.unreached) {
        return Some(d);
    }
    let cn: Vec<(Tile, Vec<i32>)> =
        k["conflictNets"]["$map"].as_array().unwrap().iter().map(|e| (tile(&e[0]), ints(&e[1]))).collect();
    let ours_cn: Vec<(Tile, Vec<i32>)> = ours.conflict_nets.iter().map(|(t, v)| (*t, v.clone())).collect();
    if let Some(d) = list_diff("conflictNets", &cn, &ours_cn) {
        return Some(d);
    }
    let di: Vec<String> = k["di"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            format!(
                "{} {} {} {} {:?} {} {}",
                int(&d["producer"]),
                int(&d["consumer"]),
                d["item"].as_str().unwrap(),
                num(&d["flow"]),
                tiles(&d["tiles"]),
                d["long"].as_bool().unwrap(),
                d["insDir"].as_str().unwrap()
            )
        })
        .collect();
    let ours_di: Vec<String> = ours
        .di
        .iter()
        .map(|d| {
            format!("{} {} {} {} {:?} {} {}", d.producer, d.consumer, d.item, d.flow, d.tiles, d.long, d.ins_dir.name())
        })
        .collect();
    if let Some(d) = list_diff("di", &di, &ours_di) {
        return Some(d);
    }
    let st = &k["stats"];
    let stats = (int(&st["belts"]), int(&st["undergrounds"]), int(&st["inserters"]));
    if stats != (ours.stats.belts, ours.stats.undergrounds, ours.stats.inserters) {
        return Some(format!("stats {:?} vs Kotlin's {:?}", ours.stats, stats));
    }
    let cs: Vec<(String, i32, i32, i32)> = k["chainStats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["item"].as_str().unwrap().to_string(), int(&c["terminals"]), int(&c["hpwl"]), int(&c["tiles"])))
        .collect();
    let ours_cs: Vec<(String, i32, i32, i32)> =
        ours.chain_stats.iter().map(|c| (c.item.clone(), c.terminals, c.hpwl, c.tiles)).collect();
    list_diff("chainStats", &cs, &ours_cs)
}

#[derive(Default)]
struct Tally {
    runs: usize,
    ok: usize,
    skipped: usize,
    failures: Vec<String>,
}

fn run_file(path: &std::path::Path, tally: &mut Tally) {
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
    let bspec = beacon_spec(&data, &config).expect("beacon").filter(|_| plan.machines.iter().any(|m| m.beacons > 0));
    let mut tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    // Aquilo: belts keep off the tiles around machines (as in the trial).
    if config.heat.mode != "off" {
        tuning.place.access_demand *= 2.0;
        tuning.route.pin_reservation *= 4.0;
    }
    let f = tuning.place.near_miss_endgame_factor;
    let mut near_miss = tuning.route.clone();
    near_miss.endgame_rounds = (tuning.route.endgame_rounds as f64 * f) as i32;
    near_miss.endgame_time_factor = tuning.route.endgame_time_factor * f;
    for t in g["trials"].as_array().unwrap() {
        let (size, seed) = (int(&t["size"]), t["seed"].as_i64().unwrap());
        let label = format!("{} {} seed {}", name, size, seed);
        let events: Vec<(&str, &Value)> =
            t["events"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap(), &e[1])).collect();
        let Some(model_ev) = events.iter().find(|e| e.0 == "model").map(|e| e.1) else { continue };
        let statics: Vec<Tile> = tiles(&model_ev[3]);
        let spots: Vec<Tile> = tiles(&model_ev[4]);
        let mut current: Option<Placement> = None;
        for (kind, ev) in &events {
            match *kind {
                "anneal" => current = Some(placement(&ev[1])),
                "spread" | "nudge" => current = Some(placement(&ev[1])),
                "route" => {}
                _ => continue,
            }
            if *kind != "route" {
                continue;
            }
            let what = ev[0].as_str().unwrap();
            let (rt, endgame_seed) = if let Some(n) = what.strip_prefix("round ") {
                let _ = n;
                (&tuning.route, 0)
            } else if let Some(n) = what.strip_prefix("spread ") {
                (&tuning.route, 100 + n.parse::<i64>().unwrap())
            } else if let Some(n) = what.strip_prefix("near miss ") {
                (&near_miss, n.parse::<i64>().unwrap())
            } else {
                // Reroutes for power, heat and drains: not yet.
                tally.skipped += 1;
                continue;
            };
            let p = current.as_ref().expect("a placement before the route");
            // The beacon spots that serve the placed machines stay obstacles; the others are free for belts and pipes.
            let mut obstacles = statics.clone();
            if !spots.is_empty() {
                let b = bspec.as_ref().expect("beacon spots without beacons");
                let placed: IndexMap<usize, Tile> = p.machines.iter().map(|m| (m.id as usize, Tile::new(m.x, m.y))).collect();
                let rects: Vec<Rect> = p
                    .machines
                    .iter()
                    .map(|pm| {
                        let m = &plan.machines[pm.id as usize];
                        let r = pm.rot.ordinal() % 2 == 1;
                        Rect::new(pm.x, pm.y, if r { m.h } else { m.w }, if r { m.w } else { m.h })
                    })
                    .collect();
                for s in pick_beacon_spots(b, &beacon_needs(&plan, &placed), &rects, &spots) {
                    obstacles.extend(Rect::new(s.x, s.y, b.size, b.size).tiles());
                }
            }
            let mut problem = RouteProblem::new(&plan, &config, rt, p);
            problem.obstacles = obstacles;
            problem.endgame_seed = endgame_seed;
            problem.untimed_endgame = true;
            let t0 = Instant::now();
            let ours = route(&problem);
            let secs = t0.elapsed().as_secs_f64();
            tally.runs += 1;
            match result_diff(&ev[1], &ours) {
                None => {
                    tally.ok += 1;
                    eprintln!("  {} {}: ok ({} iterations, {:.2}s)", label, what, ours.iterations, secs);
                }
                Some(d) => {
                    eprintln!("  {} {}: {}", label, what, d);
                    tally.failures.push(format!("{} {}: {}", label, what, d));
                }
            }
        }
    }
}

#[test]
fn routing_matches_kotlin() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let filter = std::env::var("FO_ROUTE_FILTER").ok();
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
            for f in &files {
                eprintln!("{}", f.file_name().unwrap().to_string_lossy());
                run_file(f, &mut tally);
            }
            eprintln!("{}/{} routing runs identical, {} skipped", tally.ok, tally.runs, tally.skipped);
            for f in &tally.failures {
                eprintln!("FAIL {}", f);
            }
            assert!(tally.failures.is_empty(), "{} failures", tally.failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
