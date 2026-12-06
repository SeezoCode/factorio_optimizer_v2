//! Parity of the router with the Kotlin version: every routing run in tests/golden/trials (written by
//! tests/golden/src/TrialDump.java) is run again on the same placement, obstacles and tuning, and its result must be
//! the same: entities, iterations, overuse, congestion history (exact `f32` values, as a map), sources and
//! outputs, conflicts, direct insertion, chain statistics and the log, line by line. A run that differs on purpose
//! (fixed sink and set orders, the endgame's shuffles) passes while it routes as blessed (common::Blessed,
//! tests/golden/blessed/route_parity.json).
//!
//! The runs are the trial's feedback rounds ("round N", on the placement of the anneal before it), its spread retries
//! ("spread N", endgame seed 100 + N) and its near misses ("near miss N", the endgame given more rounds, seed N). The
//! Kotlin endgame had no time limit when the goldens were taken (TrialTrace.untimed), so neither has this one here.
//!
//! Set FO_ROUTE_FILTER to a substring of the file names to run only those.

mod common;

use common::kotlin::*;

use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::geom::{Rect, Tile};
use fo_core::place::Placement;
use fo_core::plan::{beacon_spec, prepare, ProductionPlan};
use fo_core::power::{beacon_needs, pick_beacon_spots};
use indexmap::IndexMap;
use fo_core::route::{route, RouteProblem};
use serde_json::Value;
use std::time::Instant;

#[derive(Default)]
struct Tally {
    runs: usize,
    ok: usize,
    skipped: usize,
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
            let case = format!("{} {}", label, what);
            match blessed.check(&case, result_diff(&ev[1], &ours), common::digest_of(&untimed_route(&ours))) {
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
            let mut blessed = common::Blessed::load("route_parity");
            for f in &files {
                eprintln!("{}", f.file_name().unwrap().to_string_lossy());
                run_file(f, &mut tally, &mut blessed);
            }
            blessed.save();
            eprintln!("{}/{} routing runs identical or blessed, {} skipped", tally.ok, tally.runs, tally.skipped);
            for f in &tally.failures {
                eprintln!("FAIL {}", f);
            }
            assert!(tally.failures.is_empty(), "{} failures", tally.failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
