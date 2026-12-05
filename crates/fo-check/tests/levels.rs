//! The help levels on a real run (tests/golden/check/runs/t3: src/test/resources/jobs/t3.json, a 90 s search, run by
//! `fo run`): each level's params table and blueprint, and the command line around them. No game is started.

mod common;

use common::*;
use fo_check::inputs::{CheckInputs, GameEnv};
use fo_check::launch::plan;
use fo_check::options::Level;
use fo_check::tag::decode;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

fn t3() -> PathBuf {
    root().join("tests/golden/check/runs/t3")
}

/// No game installed: a user folder with no mods (the base game's mods are built in).
fn no_game(name: &str) -> GameEnv {
    let d = scratch(name);
    std::fs::create_dir_all(d.join("user/mods")).unwrap();
    GameEnv { binary: d.join("no-factorio"), user_dir: d.join("user"), repo: root() }
}

fn keys(v: &Value) -> BTreeSet<String> {
    v.as_object().unwrap().keys().cloned().collect()
}

/// What every level sends: the run, the ports' rates and positions, the targets.
const COMMON: [&str; 11] = [
    "warmup_s",
    "measure_s",
    "speed",
    "inserter_capacity",
    "belt_stack_size",
    "sink_rates",
    "source_rates",
    "prime_all",
    "demand_of",
    "targets",
    "target_at",
];

/// Level -> keys its params must have besides COMMON, and keys they must not have.
fn wanted() -> Vec<(&'static str, Vec<&'static str>, Vec<&'static str>)> {
    let rules = vec!["flow", "pull", "rate_cap", "relief", "relief_exits", "real_voids", "out_share", "loop_first"];
    let with = |a: &[&'static str], b: &[&'static str]| -> Vec<&'static str> { [a, b].concat() };
    vec![
        (
            "L5",
            vec!["prime_full", "feed_short", "feed_rates", "feed_crafts", "void_full"],
            vec!["flow", "pull", "circuit", "mod_settings", "relief"],
        ),
        (
            "L4",
            vec![
                "flow",
                "pull",
                "virtual_bots",
                "vb_fluids",
                "meter",
                "meter_start",
                "plan_crafts",
                "void_full",
                "belt_pull",
            ],
            vec!["feed_short", "circuit", "mod_settings", "relief", "seed_stop"],
        ),
        (
            "L3s",
            with(&rules, &["seed_through", "carrier_kit"]),
            vec!["seed_stop", "mod_settings", "circuit", "void_full"],
        ),
        (
            "L2s",
            vec!["mod_settings", "raise_built", "bootstrap", "rate_cap", "relief_exits", "seed_through"],
            vec!["flow", "pull", "seed_stop", "circuit", "out_share", "loop_first"],
        ),
        (
            "L3",
            with(&rules, &["seed_stop", "carrier_kit"]),
            vec!["seed_through", "mod_settings", "circuit", "void_full"],
        ),
        (
            "L2",
            vec!["mod_settings", "raise_built", "bootstrap", "rate_cap", "relief_exits", "seed_stop"],
            vec!["flow", "pull", "seed_through", "circuit"],
        ),
        (
            "L1",
            vec![
                "pull_built",
                "self_exit_built",
                "reserve_built",
                "reserve_self",
                "relief_exits",
                "real_voids",
                "seed_stop",
            ],
            vec!["flow", "pull", "mod_settings", "circuit", "rate_cap"],
        ),
        (
            "L1c",
            vec!["circuit", "relief_exits", "real_voids", "seed_stop", "bootstrap"],
            vec!["flow", "pull", "mod_settings", "pull_built", "rate_cap"],
        ),
        (
            "L1s",
            vec!["pull_built", "self_exit_built", "reserve_built", "reserve_self", "seed_through"],
            vec!["seed_stop", "flow", "pull", "circuit", "mod_settings"],
        ),
        ("L0", vec![], vec![]),
    ]
}

/// Machines with flow tags, and those of them tagged as making a target.
fn tagged(bp: &str) -> (usize, Vec<String>) {
    let bp = decode(bp).unwrap();
    let ents = bp["blueprint"]["entities"].as_array().unwrap();
    let flow: Vec<&Value> = ents.iter().filter_map(|e| e.pointer("/tags/flow")).collect();
    let targets = ents
        .iter()
        .filter(|e| e.pointer("/tags/flow/target") == Some(&json!(true)))
        .map(|e| e["recipe"].as_str().unwrap_or_default().to_string())
        .collect();
    (flow.len(), targets)
}

#[test]
fn every_level_builds_its_params_from_a_run() {
    let env = no_game("levels");
    let inputs = CheckInputs::from_run_folder(&t3()).unwrap();
    assert_eq!(inputs.out.as_deref(), Some(t3().join("check").as_path()));
    assert_eq!(inputs.targets(), ["automation-science-pack", "logistic-science-pack"].map(String::from).into());
    let levels = Level::all();
    assert_eq!(
        levels.iter().map(|l| l.name).collect::<Vec<_>>(),
        ["L5", "L4", "L3s", "L2s", "L3", "L2", "L1", "L1c", "L1s", "L0"]
    );
    for (name, must, must_not) in wanted() {
        let level = Level::parse(name).unwrap();
        let o = level.options();
        let p = plan(&inputs, &o, &env).unwrap_or_else(|e| panic!("{name}: {e:#}"));
        let params = &p.prepared.params;
        let have = keys(params);
        for k in COMMON.iter().chain(&must) {
            assert!(have.contains(*k), "{name}: no {k} in {have:?}");
        }
        for k in &must_not {
            assert!(!have.contains(*k), "{name}: {k} in {have:?}");
        }
        if name == "L0" {
            assert_eq!(have, COMMON.iter().map(|s| s.to_string()).collect(), "L0 sends only the run");
            assert_eq!(p.prepared.blueprint, inputs.blueprint, "L0 builds the test copy as it is");
        }
        assert_eq!(params["warmup_s"].as_f64(), Some(level.warmup_s as f64), "{name}");
        assert_eq!(params["measure_s"].as_f64(), Some(level.measure_s as f64), "{name}");
        assert_eq!(params["speed"], json!(1000), "{name}");
        assert_eq!(params["targets"], json!(["automation-science-pack", "logistic-science-pack"]), "{name}");
        assert_eq!(params["target_at"], json!([[13.5, -0.5], [14.5, 17.5]]), "{name}");
        assert_eq!(
            params["sink_rates"],
            json!({"automation-science-pack": 0.5, "logistic-science-pack": 0.5}),
            "{name}"
        );
        assert_eq!(
            params["source_rates"],
            json!([[-0.5, 0.5, "copper-plate", 1.25], [-0.5, 13.5, "iron-plate", 3.75]]),
            "{name}"
        );
        // A base game job without a data file: the game's own mods, Space Age included.
        assert_eq!(p.mods.enabled, ["base", "elevated-rails", "quality", "recycler", "space-age"], "{name}");
        let (n, makers) = tagged(&p.prepared.blueprint);
        let machines = p.prepared.lines.iter().any(|l| l.contains("11 machines"));
        if matches!(name, "L2" | "L2s" | "L1c") {
            // Tagged from the plan: every machine, and the makers of the targets as such (built-in game data).
            assert_eq!(n, 11, "{name}");
            assert!(machines, "{name}: {:?}", p.prepared.lines);
            assert!(!makers.is_empty(), "{name}: no maker of a target tagged");
            assert!(makers.iter().all(|r| r.ends_with("science-pack")), "{name}: {makers:?}");
        } else {
            assert_eq!(n, 0, "{name}: the blueprint is tagged only for the mod and the circuit");
        }
    }
    let _ = std::fs::remove_dir_all(env.user_dir.parent().unwrap());
}

#[test]
fn level_flags_and_overrides() {
    let l1c = Level::parse("L1c").unwrap();
    assert_eq!(l1c.label, "circuit");
    assert!(l1c.flags.contains(&"--circuit".to_string()));
    let f = l1c.flags_for(&["--warmup", "60", "--speed", "64"]);
    assert_eq!(f.iter().filter(|x| *x == "--warmup").count(), 1, "the level's warm-up gives way: {f:?}");
    assert!(f.ends_with(&["--measure", "36000", "--warmup", "60", "--speed", "64"].map(String::from)));
    let o = l1c.options_with(&["--warmup", "60", "--measure", "120"]).unwrap();
    assert!(o.circuit && o.relief_exits && o.real_voids);
    let env = no_game("overrides");
    let inputs = CheckInputs::from_run_folder(&t3()).unwrap();
    let p = plan(&inputs, &o, &env).unwrap();
    assert_eq!(p.prepared.params["warmup_s"].as_f64(), Some(60.0));
    assert_eq!(p.prepared.params["measure_s"].as_f64(), Some(120.0));
    let e = Level::parse("L9").unwrap_err().to_string();
    assert_eq!(e, "no level L9 (levels: L5, L4, L3s, L2s, L3, L2, L1, L1c, L1s, L0)");
    // Conflicting options are refused before any game starts.
    let o = Level::parse("L2").unwrap().options_with(&["--flow"]).unwrap();
    let e = plan(&inputs, &o, &env).err().expect("--flow-mod with --flow").to_string();
    assert!(e.contains("--flow-mod runs the factory-flow mod instead of the check's own --flow/--pull"), "{e}");
    let o = l1c.options_with(&["--pull-built"]).unwrap();
    let e = plan(&inputs, &o, &env).err().expect("--circuit with --pull-built").to_string();
    assert!(e.starts_with("--circuit runs the factory by flow combinators"), "{e}");
    // (Refused before the built copy is even read: verify.py merged it first.)
    let o = Level::parse("L2").unwrap().options_with(&["--with-built", "/no/such/file"]).unwrap();
    let e = plan(&inputs, &o, &env).err().expect("--with-built with --relief-exits").to_string();
    assert!(e.starts_with("--with-built brings the exits and voids with the blueprint"), "{e}");
    // A bare blueprint has no plan to tag from.
    let bare = CheckInputs::from_texts(&inputs.blueprint, None, None, None, None).unwrap();
    let e = plan(&bare, &l1c.options(), &env).err().expect("--circuit without a run").to_string();
    assert!(e.contains("needs a run's out folder"), "{e}");
    // A mod the user has not installed.
    let o = Level::parse("L0").unwrap().options_with(&["--mods", "pyalienlife"]).unwrap();
    let e = plan(&inputs, &o, &env).err().expect("a missing mod").to_string();
    assert!(e.starts_with("mod 'pyalienlife' is not in "), "{e}");
    let _ = std::fs::remove_dir_all(env.user_dir.parent().unwrap());
}

fn fo_check(args: &[&str], user: &Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_fo-check"))
        .args(args)
        .env("FACTORIO_USER_DIR", user)
        .env("FACTORIO", user.join("no-factorio"))
        .env("FO_REPO", root())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn command_line() {
    let env = no_game("cli");
    let user = env.user_dir.clone();
    let t3s = t3().display().to_string();
    let (code, out, _) = fo_check(&[], &user);
    assert_eq!(code, 0);
    assert!(out.starts_with("fo-check <run folder or blueprint file>"), "{out}");

    let (code, out, err) = fo_check(&[&t3s, "--level", "L1c", "--warmup", "60", "--dump-params"], &user);
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.contains(&"circuit: 11 machines tagged with the plan; flow combinators run them (default settings)"));
    assert!(lines.contains(&"mods: base, elevated-rails, quality, recycler, space-age"));
    let params: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(params["warmup_s"].as_f64(), Some(60.0));
    assert_eq!(params["circuit"], json!({"settings": {}}));

    let (code, _, err) = fo_check(&[&t3s, "--level", "L9"], &user);
    assert_eq!((code, err.trim()), (1, "no level L9 (levels: L5, L4, L3s, L2s, L3, L2, L1, L1c, L1s, L0)"));
    let (code, _, err) = fo_check(&[&t3s, "--no-such-option"], &user);
    assert_eq!(code, 1);
    assert!(err.contains("--no-such-option"), "{err}");

    // A saved report judged again: exit 0 on PASS, 1 on FAIL.
    let run = scratch("cli-run");
    copy_dir(&t3(), &run);
    std::fs::create_dir_all(run.join("check")).unwrap();
    let report = |packs: f64| {
        json!({"build": {"revived": 1, "ghosts": 1, "power_networks": 1, "failed": {}}, "measured_s": 600, "warmup_s": 60,
               "machines": [], "inserters": 0, "stuck_inserters": [], "belts": 0, "stuck_belts": [], "inputs": [],
               "outputs": [{"x": 13.5, "y": -0.5, "per_s": {"automation-science-pack": packs}},
                           {"x": 14.5, "y": 17.5, "per_s": {"logistic-science-pack": 0.5}}]})
    };
    let rp = run.join("check/verify_report.json");
    std::fs::write(&rp, report(0.5).to_string()).unwrap();
    let r = run.display().to_string();
    let (code, out, err) = fo_check(&["judge", &r], &user);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.ends_with(&format!("\nfull report: {}\n\nPASS\n", rp.display())), "{out}");
    std::fs::write(&rp, report(0.1).to_string()).unwrap();
    let (code, out, _) = fo_check(&["judge", &r], &user);
    assert_eq!(code, 1);
    assert!(out.ends_with("\nFAIL\n  - automation-science-pack: 0.1/s out, planned 0.5/s\n"), "{out}");

    // tag.py's command line on a Rust run folder (the blueprint and ports.json in emit/).
    let job = run.join("job.json").display().to_string();
    let to = run.join("tagged.txt");
    let (code, out, err) = fo_check(&["tag", &r, "--job", &job, "-o", &to.display().to_string()], &user);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out, format!("11 machines and 0 overflow belts tagged -> {}\n", to.display()));
    let (n, makers) = tagged(&std::fs::read_to_string(&to).unwrap());
    assert_eq!(n, 11);
    assert!(!makers.is_empty());
    let (code, _, err) = fo_check(&["tag", &r], &user);
    assert_eq!((code, err.trim()), (1, "the following arguments are required: --job"));
    let _ = std::fs::remove_dir_all(&run);
    let _ = std::fs::remove_dir_all(user.parent().unwrap());
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}
