//! The sim and check phases on a run as fo-run runs it: a small base-game job (red and green science, 0.5/s each)
//! planned, searched and emitted, then run in the flow model at L0 (it has to pass: every pack at its plan), stopped
//! early by a command (the report covers what ran), and, where a headless Factorio is installed (FACTORIO, else
//! /opt/factorio/bin/x64/factorio), checked in the game at L0 (it has to pass too).

use fo_run::commands::send;
use fo_run::{run_phase, Outcome, Phase, PhaseOptions, RunDir};
use serde_json::Value;
use std::path::PathBuf;
use std::time::Duration;

/// A run of src/test/resources/jobs/t3.json (fo-check's levels test uses it too), searched and emitted. The run is
/// made once and shared by the tests (they take turns on its phases).
fn emitted_run() -> RunDir {
    static RUN: std::sync::OnceLock<RunDir> = std::sync::OnceLock::new();
    RUN.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let job = std::fs::read_to_string(root.join("src/test/resources/jobs/t3.json")).expect("t3.json");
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

/// One lock for the tests that run the sim phase (one process per phase and run).
static SIM: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn the_flow_model_passes_a_valid_factory_at_level_0() {
    let run = emitted_run();
    let _g = SIM.lock().unwrap_or_else(|e| e.into_inner());
    let o = phase(
        &run,
        Phase::Sim,
        PhaseOptions { level: Some("L0".into()), check_flags: flags("--warmup 600 --measure 3600"), ..Default::default() },
    );
    let log = log_of(&run, Phase::Sim);
    assert_eq!(o.state, "done", "{}\n{log}", o.summary);
    assert!(o.summary.starts_with("L0: PASS"), "{}\n{log}", o.summary);
    assert!(o.summary.contains("automation-science-pack") && o.summary.contains("logistic-science-pack"), "{}", o.summary);
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Sim).join("report.json")).unwrap()).unwrap();
    assert_eq!(report["pass"], true);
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
        PhaseOptions { level: Some("L0".into()), check_flags: flags("--warmup 600 --measure 3600000"), ..Default::default() },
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
