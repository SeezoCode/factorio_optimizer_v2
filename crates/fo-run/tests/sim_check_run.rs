//! The sim and check phases on a run as fo-run runs it: a small base-game job (red and green science, 0.5/s each)
//! planned, searched and emitted, then run in the flow model at L0 (it has to pass: every pack at its plan), stopped
//! early by a command (the report covers what ran), and, where a headless Factorio is installed (FACTORIO, else
//! /opt/factorio/bin/x64/factorio), checked in the game at L0 (it has to pass too).

use fo_run::commands::send;
use fo_run::{run_phase, Outcome, Phase, PhaseOptions, RunDir};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// A run of tests/jobs/t3.json (fo-check's levels test uses it too), searched and emitted. The run is
/// made once and shared by the tests (they take turns on its phases).
fn emitted_run() -> RunDir {
    static RUN: std::sync::OnceLock<RunDir> = std::sync::OnceLock::new();
    RUN.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let job = std::fs::read_to_string(root.join("tests/jobs/t3.json")).expect("t3.json");
        let mut job: Value = serde_json::from_str(&job).unwrap();
        job["search"] = serde_json::json!({"time_budget_s": 40, "threads": 2, "seed": 7});
        let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sim_check_run");
        let _ = std::fs::remove_dir_all(parent.join("t3"));
        std::fs::create_dir_all(&parent).unwrap();
        let run = RunDir::create(&parent, "t3", &job.to_string(), None).expect("run folder");
        for (p, limit) in [(Phase::Plan, None), (Phase::Search, Some(40.0)), (Phase::Emit, None)] {
            let o = phase(&run, p, PhaseOptions { limit_s: limit, threads: Some(2), ..Default::default() });
            assert_eq!(o.state, "done", "{p}: {}\n{}", o.summary, log_of(&run, p));
        }
        run
    })
    .clone()
}

fn phase(run: &RunDir, p: Phase, o: PhaseOptions) -> Outcome {
    run_phase(run, p, o).expect("the phase")
}

fn log_of(run: &RunDir, p: Phase) -> String {
    std::fs::read_to_string(run.dir(p).join("log.txt")).unwrap_or_default()
}

fn flags(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

fn decode(text: &str) -> Value {
    fo_check::tag::decode(text.trim()).unwrap()["blueprint"].clone()
}

fn names(bp: &Value) -> Vec<&str> {
    bp["entities"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect()
}

/// The emit phase writes each help level's blueprint (emit/levels/): the test copy as the check leaves it after its
/// build, and the factory with the level's parts and without the test's feeds; one line each in its log.
#[test]
fn the_emit_phase_writes_the_level_blueprints() {
    let run = emitted_run();
    let dir = run.dir(Phase::Emit).join("levels");
    let index: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("levels.json")).unwrap()).unwrap();
    let levels = index["levels"].as_array().unwrap();
    let written: Vec<&str> = levels.iter().map(|l| l["level"].as_str().unwrap()).collect();
    assert_eq!(written, ["L1c", "L1", "L1s", "L2", "L2s"]);
    assert!(index["none"]["L0"].is_string() && index["none"]["L5"].is_string());
    let log = log_of(&run, Phase::Emit);
    let factory = decode(&std::fs::read_to_string(run.dir(Phase::Emit).join("best_output_string.txt")).unwrap());
    let test = decode(&std::fs::read_to_string(run.dir(Phase::Emit).join("test_output_string.txt")).unwrap());
    let feed = |n: &str| n.contains("infinity") || n.contains("loader");
    for l in levels {
        let name = l["level"].as_str().unwrap();
        assert!(
            log.lines().any(|x| x.contains(&format!("{name} ({})", l["label"].as_str().unwrap()))),
            "{name}\n{log}"
        );
        let t = decode(&std::fs::read_to_string(dir.join(l["test"]["file"].as_str().unwrap())).unwrap());
        let f = decode(&std::fs::read_to_string(dir.join(l["factory"]["file"].as_str().unwrap())).unwrap());
        // The test copy keeps its feeds, the factory has none; both have the parts and the factory's own entities.
        assert_eq!(
            names(&t).iter().filter(|n| feed(n)).count(),
            names(&test).iter().filter(|n| feed(n)).count(),
            "{name}"
        );
        assert!(!names(&f).iter().any(|n| feed(n)), "{name}: a feed in the factory blueprint");
        let parts: i64 = l["test"]["parts"].as_object().unwrap().values().map(|v| v.as_i64().unwrap()).sum();
        assert_eq!(names(&t).len() as i64, names(&test).len() as i64 + parts, "{name}");
        let replaced: i64 = l["factory"]["replaced"].as_object().unwrap().values().map(|v| v.as_i64().unwrap()).sum();
        assert_eq!(names(&f).len() as i64, names(&factory).len() as i64 + parts - replaced, "{name}");
        assert!(l["left_out"].as_array().is_some_and(|a| !a.is_empty()), "{name}");
        fn cells(bp: &Value) -> Vec<&Value> {
            bp["entities"].as_array().unwrap().iter().filter(|e| e["name"] == "flow-combinator").collect()
        }
        if name == "L1c" {
            // One flow combinator per machine, each with its program; the machines read their contents.
            assert!(!cells(&f).is_empty() && cells(&f).len() == cells(&t).len(), "{name}");
            assert!(cells(&f).iter().all(|c| c.pointer("/tags/flow_combinator/program").is_some()), "{name}");
            assert!(l["test"]["settings"].as_i64().unwrap() > 0 && l["test"]["wires"].as_i64().unwrap() > 0);
        } else {
            assert!(cells(&t).is_empty(), "{name}");
        }
    }
}

/// One lock for the tests that run the sim phase (one process per phase and run).
static SIM: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_flow_model_passes_a_valid_factory_at_level_0() {
    let run = emitted_run();
    let _g = SIM.lock().unwrap_or_else(|e| e.into_inner());
    let o = phase(
        &run,
        Phase::Sim,
        PhaseOptions {
            level: Some("L0".into()),
            check_flags: flags("--warmup 600 --measure 3600 --history-s 120"),
            ..Default::default()
        },
    );
    let log = log_of(&run, Phase::Sim);
    assert_eq!(o.state, "done", "{}\n{log}", o.summary);
    assert!(o.summary.starts_with("L0: PASS"), "{}\n{log}", o.summary);
    // The history (--history-s): a sample every 2 game minutes, every planned recipe and each target's output, the
    // totals never falling; the samples are not kept twice in the report.
    let series: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Sim).join("series.json")).unwrap()).unwrap();
    let t: Vec<f64> = series["t"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
    assert!((34..=36).contains(&t.len()), "{} samples", t.len());
    assert_eq!(t[0], 120.0);
    assert_eq!(series["warmup_s"], 600.0);
    for o in series["outputs"].as_array().unwrap() {
        let total: Vec<f64> = o["total"].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect();
        assert_eq!(total.len(), t.len());
        assert!(total.windows(2).all(|w| w[1] >= w[0]) && *total.last().unwrap() > 0.0, "{}: {total:?}", o["item"]);
        assert!(o["plan_per_s"].as_f64().unwrap() > 0.0);
    }
    let recipes = series["recipes"].as_array().unwrap();
    assert!(recipes.iter().all(|r| r["machines"].as_u64().unwrap() > 0), "a recipe not in the plan");
    assert!(recipes.iter().any(|r| r["recipe"] == "automation-science-pack"));
    assert!(
        o.summary.contains("automation-science-pack") && o.summary.contains("logistic-science-pack"),
        "{}",
        o.summary
    );
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Sim).join("report.json")).unwrap()).unwrap();
    assert_eq!(report["pass"], true);
    assert_eq!(report["series"], serde_json::json!([]));
    for item in ["automation-science-pack", "logistic-science-pack"] {
        let pct = report["ports"][item]["pct"].as_f64().unwrap();
        assert!(pct >= 95.0, "{item} at {pct}% of its plan\n{log}");
    }
    // An hour measured after 10 minutes' warm-up: the run's game time.
    let game_s = report["game_seconds"].as_f64().unwrap();
    assert!((4100.0..=4300.0).contains(&game_s), "ran {game_s} game seconds");
    assert!(run.dir(Phase::Sim).join("model.json.gz").is_file());
    // The page's Live panel got status events with the game hour.
    let events = std::fs::read_to_string(run.root.join("events.jsonl")).unwrap();
    assert!(events.lines().any(|l| l.contains("\"status\"") && l.contains("game time")), "no status events");
}

/// Level L1c in the flow model: the check's flow combinators built from the layout (a cell beside each machine
/// running the flow program, wired to the machine, its inserters and the poles), and the factory passes under them.
#[test]
fn the_flow_model_passes_a_valid_factory_at_level_1c() {
    let run = emitted_run();
    let _g = SIM.lock().unwrap_or_else(|e| e.into_inner());
    let o = phase(
        &run,
        Phase::Sim,
        PhaseOptions {
            level: Some("L1c".into()),
            check_flags: flags("--warmup 600 --measure 3600"),
            ..Default::default()
        },
    );
    let log = log_of(&run, Phase::Sim);
    assert_eq!(o.state, "done", "{}\n{log}", o.summary);
    assert!(o.summary.starts_with("L1c: PASS"), "{}\n{log}", o.summary);
    assert!(!log.contains("is not built from the layout"), "{log}");
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Sim).join("report.json")).unwrap()).unwrap();
    assert_eq!(report["pass"], true);
    for item in ["automation-science-pack", "logistic-science-pack"] {
        let pct = report["ports"][item]["pct"].as_f64().unwrap();
        assert!(pct >= 95.0, "{item} at {pct}% of its plan\n{log}");
    }
    // A cell per machine, each running its program without an error.
    let mut text = String::new();
    let f = std::fs::File::open(run.dir(Phase::Sim).join("model.json.gz")).unwrap();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(f), &mut text).unwrap();
    let model: Value = serde_json::from_str(&text).unwrap();
    let ents = model["entities"].as_array().unwrap();
    let machines = ents.iter().filter(|e| e["type"] == "assembling-machine").count();
    let cells = ents.iter().filter(|e| e["name"] == "flow-combinator").count();
    assert!(machines > 0 && cells == machines, "{cells} cells for {machines} machines");
    assert!(ents.iter().filter(|e| e["type"] == "assembling-machine").all(|e| e["cell"].is_u64()));
    assert_eq!(report["cells"]["count"].as_u64(), Some(cells as u64), "{}", report["cells"]);
    assert_eq!(report["cells"]["errors"].as_u64(), Some(0), "{}", report["cells"]);
}

#[test]
fn a_stop_ends_the_flow_model_early_with_a_report() {
    let run = emitted_run();
    let _g = SIM.lock().unwrap_or_else(|e| e.into_inner());
    let root = run.root.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(4));
        send(&root, "sim", "stop").unwrap();
    });
    // 1000 game hours would take minutes: the stop comes first.
    let o = phase(
        &run,
        Phase::Sim,
        PhaseOptions {
            level: Some("L0".into()),
            check_flags: flags("--warmup 600 --measure 3600000"),
            ..Default::default()
        },
    );
    stopper.join().unwrap();
    assert_eq!(o.state, "stopped", "{}\n{}", o.summary, log_of(&run, Phase::Sim));
    assert!(o.summary.contains("stopped early"), "{}", o.summary);
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Sim).join("report.json")).unwrap()).unwrap();
    let game_s = report["game_seconds"].as_f64().unwrap();
    assert!(game_s > 0.0 && game_s < 3600000.0, "ran {game_s} game seconds");
    // Rates are over the measured time that ran, not the whole window.
    let measured = report["measured_seconds"].as_f64().unwrap();
    assert!(measured < game_s, "measured {measured} s of {game_s} s");
}

#[test]
fn an_unknown_level_fails_the_phase_with_the_levels_named() {
    let run = emitted_run();
    let _g = SIM.lock().unwrap_or_else(|e| e.into_inner());
    let o = phase(&run, Phase::Sim, PhaseOptions { level: Some("L9".into()), ..Default::default() });
    assert_eq!(o.state, "failed");
    assert!(o.summary.contains("L9") && o.summary.contains("L0"), "{}", o.summary);
}

#[test]
fn the_game_check_passes_the_factory_at_level_0() {
    let env = fo_check::GameEnv::from_env();
    if !env.binary.is_file() {
        eprintln!("no Factorio at {}: the game check is not tried", env.binary.display());
        return;
    }
    let run = emitted_run();
    let o = phase(
        &run,
        Phase::Check,
        PhaseOptions {
            level: Some("L0".into()),
            check_flags: flags("--warmup 60 --measure 900"),
            fresh: true,
            ..Default::default()
        },
    );
    let log = log_of(&run, Phase::Check);
    assert_eq!(o.state, "done", "{}\n{log}", o.summary);
    assert!(o.summary.starts_with("L0: PASS"), "{}\n{log}", o.summary);
    let verdict: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Check).join("verdict.json")).unwrap()).unwrap();
    assert_eq!(verdict["passed"], true);
    assert!(run.dir(Phase::Check).join("verify_report.json").is_file());
}
