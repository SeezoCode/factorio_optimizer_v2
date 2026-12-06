//! Parity of the placer with the Kotlin version: for every trial in tests/golden/trials (written by
//! tests/golden/src/TrialDump.java), the same plan, box, obstacles and seed must give
//! - the same direct-insertion clusters;
//! - the same start placement (random, rows or columns);
//! - the same first anneal: statistics (costs, starting temperature, moves, temperatures) and placement, exactly;
//! - after each routing round the Kotlin version ran, with its congestion history fed back, the same re-anneal.
//!
//! A trial whose anneals differ on purpose (sums in index order, not Java's hash order: the last bits of a cost, and
//! so an accepted move, can differ) passes while they anneal as blessed (common::Blessed,
//! tests/golden/blessed/place_parity.json).
//!
//! The router itself is not run here: the history comes from the trace. Set FO_PLACE_FILTER to a substring of the
//! case names to run only those.

mod common;

use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::game_constants::game;
use fo_core::data::load_root_data;
use fo_core::geom::{Dir, Rect, Tile};
use fo_core::place::{
    di_clusters, static_obstacles, AnnealOpts, AnnealStats, Annealer, Cluster, PlaceModel, PlacedMachine, Placement,
};
use fo_core::plan::{beacon_spec, prepare, ProductionPlan};
use fo_core::util::random::SplittableRandom;
use indexmap::IndexMap;
use serde_json::Value;

fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or_else(|| panic!("int: {}", v)) as i32
}

fn tile(v: &Value) -> Tile {
    Tile::new(int(&v[0]), int(&v[1]))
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

fn cluster(v: &Value) -> Cluster {
    let ints = |k: &str| v[k].as_array().unwrap().iter().map(int).collect::<Vec<i32>>();
    Cluster {
        members: ints("members").into_iter().map(|m| m as usize).collect(),
        dx: ints("dx"),
        dy: ints("dy"),
        kind: v["kind"].as_str().unwrap().to_string(),
    }
}

fn stats(v: &Value) -> AnnealStats {
    AnnealStats {
        initial_cost: v["initialCost"].as_f64().unwrap(),
        final_cost: v["finalCost"].as_f64().unwrap(),
        t0: v["t0"].as_f64().unwrap(),
        moves: v["moves"].as_i64().unwrap(),
        temperatures: int(&v["temperatures"]),
    }
}

/// Where two placements first differ.
fn placement_diff(kotlin: &Placement, rust: &Placement) -> Option<String> {
    if (kotlin.w, kotlin.h) != (rust.w, rust.h) {
        return Some(format!("box {}x{} vs Kotlin's {}x{}", rust.w, rust.h, kotlin.w, kotlin.h));
    }
    for (k, r) in kotlin.machines.iter().zip(&rust.machines) {
        if k != r {
            return Some(format!("machine {:?} vs Kotlin's {:?}", r, k));
        }
    }
    None
}

#[derive(Default)]
struct Tally {
    trials: usize,
    anneals: usize,
    anneals_ok: usize,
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
    let gt = game();
    let plan: ProductionPlan = serde_json::from_value(g["plan"].clone()).expect("plan");
    let tuning0 = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    // Aquilo: machines keep more room around them (as in the trial).
    let mut tuning = tuning0.clone();
    if config.heat.mode != "off" {
        tuning.place.access_demand *= 2.0;
        tuning.route.pin_reservation *= 4.0;
    }
    let pt = &tuning.place;
    let bspec = beacon_spec(&data, &config).expect("beacon").filter(|_| plan.machines.iter().any(|m| m.beacons > 0));
    for t in g["trials"].as_array().unwrap() {
        tally.trials += 1;
        let (size, seed) = (int(&t["size"]), t["seed"].as_i64().unwrap());
        let label = format!("{} {} seed {}", name, size, seed);
        let events: Vec<(&str, &Value)> =
            t["events"].as_array().unwrap().iter().map(|e| (e[0].as_str().unwrap(), &e[1])).collect();
        let model_ev = events.iter().find(|e| e.0 == "model").expect("model event").1;
        let (w, h) = (int(&model_ev[0]), int(&model_ev[1]));
        let statics: Vec<Tile> = model_ev[3].as_array().unwrap().iter().map(tile).collect();
        let spots: Vec<Tile> = model_ev[4].as_array().unwrap().iter().map(tile).collect();
        let (lattice, heat) = (model_ev[5].as_bool().unwrap(), config.heat.mode != "off");
        // Without the pole lattice and the heat rows, the static obstacles are exactly the configured ones.
        if !lattice && !heat {
            // A set: compared row by row.
            let ours = static_obstacles(&config, &plan, w, h);
            let mut ours_v: Vec<Tile> = ours.iter().copied().collect();
            let mut theirs = statics.clone();
            ours_v.sort_by_key(|t| (t.y, t.x));
            theirs.sort_by_key(|t| (t.y, t.x));
            if ours_v != theirs {
                tally.failures.push(format!("{}: static obstacles {:?} vs Kotlin's {:?}", label, ours_v, theirs));
            }
        }
        let mut obstacles = statics.clone();
        if let Some(b) = &bspec {
            for s in &spots {
                obstacles.extend(Rect::new(s.x, s.y, b.size, b.size).tiles());
            }
        }
        let model = PlaceModel::new(&gt, &plan, &config, pt, w, h, obstacles, &spots, bspec.as_ref());
        let mut an = Annealer::new(model, SplittableRandom::new(seed), pt);

        let long = config.trick("I6") && config.inserters.allowed.iter().any(|i| i == "long-handed-inserter");
        let clusters = if pt.clusters {
            di_clusters(&plan, long, pt.cells, false)
        } else if pt.duos && config.beacons.is_none() && config.heat.mode == "off" {
            di_clusters(&plan, false, true, true)
        } else {
            vec![]
        };
        let theirs: Vec<Cluster> =
            events.iter().find(|e| e.0 == "clusters").unwrap().1.as_array().unwrap().iter().map(cluster).collect();
        if clusters != theirs {
            tally.failures.push(format!("{}: clusters {:?} vs Kotlin's {:?}", label, clusters, theirs));
            continue;
        }
        let has_clusters = !clusters.is_empty();
        if has_clusters {
            an.set_clusters(clusters);
        }
        let columns = !has_clusters
            && (pt.initial == "columns" || (pt.initial == "mixed" && seed % 2 == 0))
            && an.initial_columns(&plan);
        let started = columns || an.initial_random(500) || an.initial_rows(&plan);
        let start_ev = events.iter().find(|e| e.0 == "start").unwrap().1;
        let kind = if columns {
            "columns"
        } else if started {
            "random or rows"
        } else {
            "none"
        };
        if start_ev[0].as_str().unwrap() != kind {
            tally.failures.push(format!("{}: start {} vs Kotlin's {}", label, kind, start_ev[0]));
            continue;
        }
        if !started {
            continue;
        }
        if let Some(d) = placement_diff(&placement(&start_ev[1]), &an.model.placement()) {
            tally.failures.push(format!("{}: start placement: {}", label, d));
            continue;
        }
        let budget = pt.max_moves.min(pt.moves_per_machine * (plan.machines.len().max(5) as i64));
        let mut first = AnnealOpts::new(budget);
        if columns {
            first.start_range = Some(pt.column_start_range);
            first.refine = true;
            first.t0_scale = pt.column_t0_scale;
        }
        // The anneals in order: the first, then one after each failed routing round with its history fed back.
        let mut history: IndexMap<Tile, f64> = IndexMap::new();
        let mut opts = Some(first);
        let mut i = events.iter().position(|e| e.0 == "anneal").unwrap();
        // Every anneal runs, also after one differs from Kotlin's; what they made, for the blessed digest.
        let mut first_diff: Option<String> = None;
        let mut dg = common::Digest::default();
        loop {
            let o = opts.take().unwrap();
            let t0 = std::time::Instant::now();
            let ours = an.anneal(&o);
            let secs = t0.elapsed().as_secs_f64();
            tally.anneals += 1;
            let ev = events[i].1;
            let theirs = stats(&ev[0]);
            let what = format!("{} anneal {}", label, tally.anneals);
            dg.add_debug(&(&ours, an.model.placement()));
            let d = if ours != theirs {
                Some(format!("{}: {:?} vs Kotlin's {:?}", what, ours, theirs))
            } else {
                placement_diff(&placement(&ev[1]), &an.model.placement()).map(|d| format!("{}: {}", what, d))
            };
            match d {
                None => {
                    tally.anneals_ok += 1;
                    eprintln!("  {}: ok, {} moves in {:.2}s", what, ours.moves, secs);
                }
                Some(d) => {
                    eprintln!("  {}", d);
                    first_diff.get_or_insert(d);
                }
            }
            // A routing round that failed and fed back: [route, anneal].
            let (Some(r), Some(next)) = (events.get(i + 1), events.get(i + 2)) else { break };
            if !(r.0 == "route" && r.1[0].as_str().unwrap().starts_with("round ") && next.0 == "anneal") {
                break;
            }
            for e in r.1[1]["history"]["$map"].as_array().unwrap() {
                let (t, v) = (tile(&e[0]), e[1].as_f64().unwrap());
                match history.get_mut(&t) {
                    Some(x) => *x += v,
                    None => {
                        history.insert(t, v);
                    }
                }
            }
            an.model.set_history(&history, pt.beta2);
            opts = Some(AnnealOpts {
                t0: Some(an.last_t0() / pt.feedback_t0_divisor),
                max_moves: budget / 2,
                start_range: Some(3),
                refine: false,
                t0_scale: 1.0,
            });
            i += 2;
        }
        if let Some(d) = blessed.check(&label, first_diff, dg.hex()) {
            tally.failures.push(d);
        }
    }
}

#[test]
fn placement_matches_kotlin() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let filter = std::env::var("FO_PLACE_FILTER").ok();
            let mut files: Vec<_> = std::fs::read_dir(common::root().join("tests/golden/trials"))
                .unwrap()
                .map(|e| e.unwrap().path())
                .filter(|p| p.to_string_lossy().ends_with(".json.gz"))
                .filter(|p| filter.as_ref().is_none_or(|f| p.file_name().unwrap().to_string_lossy().contains(f.as_str())))
                .collect();
            files.sort();
            let mut tally = Tally::default();
            let mut blessed = common::Blessed::load("place_parity");
            for f in &files {
                eprintln!("{}", f.file_name().unwrap().to_string_lossy());
                run_file(f, &mut tally, &mut blessed);
            }
            blessed.save();
            eprintln!(
                "{} trials, {}/{} anneals identical, {} failures",
                tally.trials,
                tally.anneals_ok,
                tally.anneals,
                tally.failures.len()
            );
            for f in &tally.failures {
                eprintln!("FAIL {}", f);
            }
            assert!(tally.failures.is_empty(), "{} failures", tally.failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
