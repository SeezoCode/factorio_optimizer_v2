//! bench (bench.py) without a game or a solver: the job with the bench's overrides, the job list, the layout's box and
//! part counts, the row's verdict and game rates, and a whole bench run with a stand-in `fo` (--no-game).

mod common;

use common::{env, scratch};
use fo_check::bench::{self, BenchArgs, Metrics};
use fo_check::judge::Verdict;
use fo_check::launch::{CheckEnd, CheckResult};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_job_gets_the_benchs_tuning_budget_and_threads() {
    let mut a = BenchArgs::new(vec![], Path::new("/repo"));
    assert_eq!(a.out, Path::new("/repo/solves/bench"));
    a.tuning = json!({"place": {"duos": true}, "route": 3});
    a.budget = Some(120.0);
    a.threads = Some(0);
    let job = json!({"targets": [], "tuning": {"place": {"duos": false, "keep": 1}, "route": {"x": 1}},
                     "search": {"seed": 7}});
    let got = bench::job_for(job, &a);
    assert_eq!(got["tuning"], json!({"place": {"duos": true, "keep": 1}, "route": 3}));
    // A budget is set, threads of none are not (bench.py: `if args.threads:`).
    assert_eq!(got["search"], json!({"seed": 7, "time_budget_s": 120.0}));
    let got = bench::job_for(json!({"tuning": 5}), &BenchArgs { budget: Some(0.0), threads: Some(4), ..a });
    assert_eq!(got, json!({"tuning": {"place": {"duos": true}, "route": 3}, "search": {"threads": 4}}));
}

#[test]
fn job_patterns_are_expanded_in_order() {
    let d = scratch("bench-expand");
    for f in ["b.json", "a.json", ".hidden.json", "c.txt", "ab.json"] {
        write(&d.join("jobs").join(f), "{}");
    }
    let j = |f: &str| d.join("jobs").join(f).display().to_string();
    assert_eq!(
        bench::expand(&[j("*.json"), j("a?.json"), j("none*.json"), "plain.json".into()]),
        vec![j("a.json"), j("ab.json"), j("b.json"), j("ab.json"), j("none*.json"), "plain.json".into()]
    );
    let _ = std::fs::remove_dir_all(&d);
}

fn blueprint() -> Value {
    let e = |name: &str, x: f64, y: f64| json!({"name": name, "position": {"x": x, "y": y}});
    let mut machine = e("assembling-machine-2", 1.5, 1.5);
    machine["recipe"] = json!("gear");
    let mut empty = e("assembling-machine-2", 4.5, 1.5);
    empty["recipe"] = json!("");
    json!({"blueprint": {"entities": [
        machine, empty,
        e("transport-belt", 0.5, 4.5), e("fast-transport-belt", 1.5, 4.5), e("express-underground-belt", 2.5, 4.5),
        e("inserter", 1.5, 3.5), e("long-handed-inserter", 2.5, 3.5), e("splitter", 3.0, 5.5),
    ]}})
}

#[test]
fn the_layouts_box_and_parts() {
    let d = scratch("bench-metrics");
    let emit = d.join("emit");
    assert_eq!(bench::metrics(&emit), None);
    write(&emit.join("best_blueprint.json"), &blueprint().to_string());
    // Without layout.json: bench.py's span of the entities' centres plus one.
    let parts = Metrics { box_: "5x5".into(), machines: 1, belts: 2, undergrounds: 1, inserters: 2 };
    assert_eq!(bench::metrics(&emit), Some(parts.clone()));
    // With it: the layout's own width and height.
    write(&emit.join("layout.json"), r#"{"w": 6, "h": 7, "machines": []}"#);
    assert_eq!(bench::metrics(&emit), Some(Metrics { box_: "6x7".into(), ..parts }));
    let _ = std::fs::remove_dir_all(&d);
}

fn verdict(fails: &[&str]) -> Verdict {
    Verdict {
        text: String::new(),
        fails: fails.iter().map(|s| s.to_string()).collect(),
        notes: vec![],
        passed: fails.is_empty(),
        outputs: vec![],
        inputs: vec![],
        output_totals: vec![],
        input_totals: vec![],
        launched: vec![],
        groups: vec![],
        idle: vec![],
        idle_fail: false,
        inserters_stuck: 0,
        inserters_stuck_real: 0,
        belts_stuck: 0,
    }
}

fn done(fails: &[&str]) -> anyhow::Result<CheckEnd> {
    Ok(CheckEnd::Done(Box::new(CheckResult { report: json!({}), verdict: verdict(fails), report_path: None })))
}

#[test]
fn a_rows_verdict_and_game_rates() {
    assert_eq!(bench::verdict_of(&done(&[])), "PASS");
    assert_eq!(bench::verdict_of(&done(&["gear: 0.5/s out, planned 1/s"])), "gear: 0.5/s out, planned 1/s");
    assert_eq!(
        bench::verdict_of(&done(&["a", "b - x", "c", "- d -"])),
        "b - x; c; d",
        "the last three faults, dashes and spaces trimmed"
    );
    assert_eq!(bench::verdict_of(&Ok(CheckEnd::Stopped)), "FAIL");
    assert_eq!(
        bench::verdict_of(&Err(anyhow::anyhow!("the game did not start\nlog: ..."))),
        "FAIL: the game did not start"
    );

    let report = json!({"outputs": [{"per_s": {"gear": 0.25, "pack": 0.1}}, {"per_s": {"gear": 0.5}}, {"name": "x"}]});
    assert_eq!(bench::game_rates(&report), "gear=0.750 pack=0.100");
    assert_eq!(bench::game_rates(&json!({})), "");
}

#[test]
fn a_bench_run_solves_each_job_and_writes_its_row() {
    let d = scratch("bench-run");
    write(&d.join("jobs/t1.json"), r#"{"targets": [{"name": "gear", "amount": 1}], "tuning": {"a": 1}}"#);
    write(&d.join("jobs/t2.json"), r#"{"targets": []}"#);
    // The stand-in `fo run <job> --runs DIR --name N --until emit`: a run folder with the job and the best layout
    // (none for a job without targets, as a solve that fails).
    let fo = d.join("fo");
    let bp = blueprint().to_string();
    write(
        &fo,
        &format!(
            "#!/bin/sh\n\
             echo \"fo $*\"\n\
             runs=$4; name=$6\n\
             mkdir -p \"$runs/$name/emit\"\n\
             cp \"$2\" \"$runs/$name/job.json\"\n\
             grep -q gear \"$2\" || exit 1\n\
             echo '{bp}' > \"$runs/$name/emit/best_blueprint.json\"\n\
             echo '{{\"w\": 9, \"h\": 4}}' > \"$runs/$name/emit/layout.json\"\n"
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fo, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = d.join("bench");
    // A run of the same name from before is replaced (`fo run` starts no run in a folder that holds one).
    write(&out.join("t1_duos/job.json"), "{}");
    write(&out.join("t1_duos/old.txt"), "old");

    let a = BenchArgs {
        label: "duos".into(),
        tuning: json!({"place": {"duos": true}}),
        threads: Some(2),
        out: out.clone(),
        no_game: true,
        fo: Some(fo.clone()),
        ..BenchArgs::new(vec![d.join("jobs/t*.json").display().to_string()], &d)
    };
    let said = Mutex::new(vec![]);
    bench::run(&a, &env(), &|l: &str| said.lock().unwrap().push(l.to_string())).unwrap();
    let rows = ["t1_duos\t9x4\t1\t2\t1\t2\t\tnot checked", "t2_duos\tno layout\t\t\t\t\t\tnot checked"];
    assert_eq!(std::fs::read_to_string(out.join("results.tsv")).unwrap(), format!("{}\n{}\n", rows[0], rows[1]));
    assert_eq!(said.into_inner().unwrap(), ["t1_duos: solving", rows[0], "t2_duos: solving", rows[1]]);
    assert!(!out.join("t1_duos/old.txt").exists());
    // The job as solved (bench.py's json.dump with indent 1), and what `fo` printed.
    assert_eq!(
        std::fs::read_to_string(out.join("t1_duos.json")).unwrap(),
        "{\n \"targets\": [\n  {\n   \"name\": \"gear\",\n   \"amount\": 1\n  }\n ],\n \"tuning\": {\n  \"a\": 1,\n  \
         \"place\": {\n   \"duos\": true\n  }\n },\n \"search\": {\n  \"threads\": 2\n }\n}"
    );
    let canon = out.canonicalize().unwrap();
    assert_eq!(
        std::fs::read_to_string(out.join("t1_duos.log")).unwrap(),
        format!("fo run {}/t1_duos.json --runs {} --name t1_duos --until emit\n", canon.display(), canon.display())
    );
    // Rows are appended.
    bench::run(&BenchArgs { jobs: vec![d.join("jobs/t2.json").display().to_string()], ..a }, &env(), &|_: &str| {})
        .unwrap();
    assert_eq!(std::fs::read_to_string(out.join("results.tsv")).unwrap().lines().count(), 3);
    let _ = std::fs::remove_dir_all(&d);
}
