//! The tools (flow_sim::tools, ports of tools/flow-sim's scripts) without the game and without solves/: each table
//! against the lines the script printed for the same inputs (tests/fixtures/tools, made by running the script's own
//! code on them: the game's report, timeline or samples of a past run and the simulator's part from the report the
//! script read), the old-export upgrade against an export of today's exporter, and short runs of compare and sweep.

use flow_sim::tools::{self, compare, series, supply, sweep, verdicts, RunDir};
use flow_sim::upgrade::{self, Data};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tools").join(name);
    let mut s = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(&p).expect("fixture")).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

fn model_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/model").join(name).join("game.json.gz")
}

fn lines(v: &Value) -> Vec<String> {
    v.as_array().expect("lines").iter().map(|l| l.as_str().expect("a line").to_string()).collect()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("flow-sim-tools-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn supply_lists_what_the_script_lists() {
    // (supply.py on the game's exports of two layouts with flow combinators, everyone listed with --min -1)
    let want = fixture("supply.json.gz");
    for name in ["py_automation_L1c", "vanilla_t3_L1c"] {
        let (m, _) = upgrade::read_model(&model_fixture(name), &Data::Off).unwrap();
        for (min, w) in want[name].as_object().unwrap() {
            let got = supply::supply(&m, min.parse().unwrap(), None);
            assert_eq!(got, lines(w), "{name} --min {min}");
        }
        // --item: only that item's users
        let one = supply::supply(&m, -1.0, Some("iron-gear-wheel"));
        assert!(
            one[1..].iter().filter(|l| l.starts_with("  #")).all(|l| l.contains("item/iron-gear-wheel:")),
            "{one:?}"
        );
    }
}

#[test]
fn compare_table_is_the_scripts() {
    // py1_x1: the game's 12 hours and the simulator's report of the same window
    let f = fixture("compare.json.gz");
    let game: Vec<_> = f["game"].as_array().unwrap().iter().map(compare::game_entry).collect();
    let sim: Vec<_> = f["sim"].as_array().unwrap().iter().map(compare::game_entry).collect();
    let targets: Vec<String> = lines(&f["targets"]);
    assert_eq!(compare::table(&game, &sim, &targets), lines(&f["expected"]));
    // no game timeline (a check under an hour): the table is empty, not an error
    let none = compare::table(&[], &sim, &targets);
    assert_eq!(none[0], "hour  game-target  sim-target");
    assert_eq!(none.last().unwrap(), "recipes over hours []..[] (largest differences): recipe game sim");
}

#[test]
fn verdicts_recipe_line_and_game_verdict_are_the_scripts() {
    let f = fixture("verdicts.json.gz");
    let model: Vec<(String, f64)> = f["recipes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["recipe"].as_str().unwrap().to_string(), r["crafts"].as_f64().unwrap()))
        .collect();
    let rows = verdicts::apart(&json!({"machines": f["machines"]}), &model);
    assert_eq!(vec![verdicts::recipe_line(&rows)], lines(&f["expected"]));
    let (v, rates) = verdicts::verdict_of(f["verify_out"].as_str().unwrap());
    assert_eq!(v, f["game_verdict"][0].as_str().unwrap());
    let want: Vec<Vec<String>> = f["game_verdict"][1].as_array().unwrap().iter().map(lines).collect();
    let got: Vec<Vec<String>> =
        rates.iter().map(|r| vec![r.item.clone(), r.rate.clone(), r.planned.clone(), r.pct.clone()]).collect();
    assert_eq!(got, want);
    // A machine without a recipe sorts below the recipes it ties with (the script could not compare None and str).
    let rows = verdicts::apart(&json!({"machines": [{"crafts": 5}, {"recipe": "a", "crafts": 5}]}), &[]);
    assert_eq!(rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>(), vec![Some("a".to_string()), None]);
}

#[test]
fn series_lines_are_the_scripts() {
    // auto_t1: the game sampled every few seconds while it ran, against the simulator's series to the last sample
    let f = fixture("series.json.gz");
    let g = series::samples(f["samples"].as_str().unwrap()).unwrap();
    let s: Vec<series::Sample> = f["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| (tools::int(x.get("t")), x.get("pf").map(series::crafts).unwrap_or_default()))
        .collect();
    assert_eq!(series::series_lines(&g, &s).unwrap(), lines(&f["expected"]));
    // a game sample whose crafts are an empty table counts as none (the script stopped with AttributeError)
    let g = series::samples("{\"t\": 60, \"pf\": []}\n").unwrap();
    assert!(series::series_lines(&g, &s).is_ok());
    assert!(series::series_lines(&g, &[]).is_err());
}

#[test]
fn mseries_lines_are_the_scripts() {
    // logi_t1: the game's first 6000 ticks machine by machine (the first 400 machines of the record)
    let f = fixture("mseries.json.gz");
    let g = series::mrecords(f["game"].as_array().unwrap().iter().map(|l| l.as_str().unwrap())).unwrap();
    let s = series::mrecords(f["sim"].as_array().unwrap().iter().map(|l| l.as_str().unwrap())).unwrap();
    let rec = series::recipes_of(&json!({"entities": f["entities"]}));
    assert_eq!(series::mseries_lines(&g, &s, &rec).unwrap(), lines(&f["expected"]));
}

/// [m] without the products' probabilities [which] picks.
fn without_probability(m: &Value, which: fn(f64) -> bool) -> Value {
    let mut m = m.clone();
    for r in m["recipes"].as_object_mut().unwrap().values_mut() {
        for p in r["products"].as_array_mut().into_iter().flatten() {
            if p["probability"].as_f64().is_some_and(which) {
                p.as_object_mut().unwrap().shift_remove("probability");
            }
        }
    }
    m
}

/// The export with what an old exporter left out taken away: the products' chances, the items' fuel categories, the
/// flow cells' util.
fn as_old(m: &Value) -> Value {
    let mut m = without_probability(m, |_| true);
    for it in m["items"].as_object_mut().unwrap().values_mut() {
        it.as_object_mut().unwrap().shift_remove("fuel_categories");
    }
    for e in m["entities"].as_array_mut().unwrap() {
        if let Some(p) = e.pointer_mut("/flow_cfg/params").and_then(Value::as_object_mut) {
            p.shift_remove("util");
        }
    }
    m
}

/// Every number of [a] and [b] equal (to 1e-12 of its size), and everything else.
fn same(a: &Value, b: &Value, at: &str) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            assert!((x - y).abs() <= 1e-12 * x.abs().max(1.0), "{at}: {x} != {y}");
        }
        (Value::Object(x), Value::Object(y)) => {
            assert_eq!(x.keys().collect::<Vec<_>>(), y.keys().collect::<Vec<_>>(), "{at}");
            for (k, v) in x {
                same(v, &y[k], &format!("{at}/{k}"));
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            assert_eq!(x.len(), y.len(), "{at}");
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                same(p, q, &format!("{at}/{i}"));
            }
        }
        _ => assert_eq!(a, b, "{at}"),
    }
}

#[test]
fn an_old_export_is_read_as_todays_exporter_writes_it() {
    // py_science_1: two products by chance (yaedols-spores 0.9, iron-oxide 0.3) and fuel; py_automation_L1c: fuel and
    // 13 flow cells with util. An export of today's exporter needs nothing.
    for (name, chances, util) in [("py_science_1", 2, 0), ("py_automation_L1c", 0, 13)] {
        let path = model_fixture(name);
        let (today, done) = upgrade::read_model(&path, &Data::Auto).unwrap();
        assert!(!done.changed() && done.note().is_none(), "{name}: {done:?}");
        let mut old = as_old(&today);
        let done = upgrade::upgrade(&mut old, &Data::Auto).unwrap();
        assert_eq!((done.chances.len(), done.util), (chances, util), "{name}: {done:?}");
        assert!(!done.fuel_categories.is_empty(), "{name}: {done:?}");
        assert_eq!(done.source.as_deref(), Some("data/pyanodon.json"));
        assert!(done.unmatched.is_empty(), "{:?}", done.unmatched);
        // (a sure product is left without a probability, as fix_probs.py left it: today's exporter writes 1; an item
        // the game data gives no categories, as agar in data/pyanodon.json, stays without, as add_fuel_cats.py left it)
        let mut want = without_probability(&today, |c| c >= 1.0);
        for (n, it) in want["items"].as_object_mut().unwrap() {
            if !done.fuel_categories.contains(n) {
                it.as_object_mut().unwrap().shift_remove("fuel_categories");
            }
        }
        same(&old, &want, name);
        // (the keys stay in sorted order: the loader numbers signals in the order it meets them)
        assert_eq!(old, flow_sim::json::canonical(old.clone()));
        if chances > 0 {
            assert!(done.chances.contains(&"coal-gas->iron-oxide:1->0.3".to_string()), "{:?}", done.chances);
        }
        // --no-upgrade reads it as it is
        let mut kept = as_old(&today);
        assert!(!upgrade::upgrade(&mut kept, &Data::Off).unwrap().changed());
        assert_eq!(kept, as_old(&today));
    }
}

/// A run folder as the tools find one: the model and the game's report in it.
fn run_folder(name: &str, model: &str, timeline: Option<Value>) -> PathBuf {
    let d = scratch(name).join("t3_run");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::copy(model_fixture(model), d.join("flow_sim_model.json.gz")).unwrap();
    let mut rep = json!({"machines": []});
    if let Some(t) = timeline {
        rep["timeline"] = t;
    }
    std::fs::write(d.join("verify_report.json"), rep.to_string()).unwrap();
    d
}

#[test]
fn run_folders_old_and_new() {
    let d = scratch("rundir");
    // a campaign folder: the export and the report beside cmd.txt; a run folder of `fo`: the check's, else the sim's
    std::fs::create_dir_all(d.join("old")).unwrap();
    std::fs::write(d.join("old/flow_sim_model.json"), "{}").unwrap();
    std::fs::write(d.join("old/verify_report.json"), "{}").unwrap();
    let old = RunDir::find(d.join("old").to_str().unwrap());
    assert_eq!(old.name, "old");
    assert_eq!(old.model(), d.join("old/flow_sim_model.json"));
    assert_eq!(old.game_report(), Some(d.join("old/verify_report.json")));
    std::fs::create_dir_all(d.join("new/sim")).unwrap();
    std::fs::create_dir_all(d.join("new/check")).unwrap();
    std::fs::write(d.join("new/sim/model.json.gz"), "").unwrap();
    let new = RunDir::find(d.join("new").to_str().unwrap());
    assert_eq!(new.model(), d.join("new/sim/model.json.gz"));
    assert_eq!(new.game_report(), None);
    std::fs::write(d.join("new/check/flow_sim_model.json.gz"), "").unwrap();
    std::fs::write(d.join("new/check/verify_report.json"), "{}").unwrap();
    assert_eq!(new.model(), d.join("new/check/flow_sim_model.json.gz"));
    assert_eq!(new.game_report(), Some(d.join("new/check/verify_report.json")));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn compare_runs_the_model_of_a_run_folder() {
    // (the game's crafts by recipe at each hour since the start)
    let tl = json!([{"h": 1.0, "pf": {"automation-science-pack": 1800, "iron-gear-wheel": 30}},
                    {"h": 2.0, "pf": {"automation-science-pack": 3600, "iron-gear-wheel": 60}}]);
    let d = run_folder("compare", "vanilla_t3_L1c", Some(tl));
    let a = compare::CompareArgs { run: d.display().to_string(), hours: Some(2.0), ..Default::default() };
    let mut out = vec![];
    compare::compare(&a, &mut |l| out.push(l.to_string())).unwrap();
    assert!(out[0].starts_with("pack crafts by game hour: "), "{out:?}");
    let h = out.iter().position(|l| l == "hour  game-target  sim-target").expect("the table");
    assert!(out[h - 1].ends_with("PASS") || out[h - 1].ends_with("FAIL"), "{out:?}");
    assert!(out[h + 1].starts_with("   1         1800  "), "{out:?}");
    assert!(out[h + 2].starts_with("   2         1800  "), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("recipes over hours [1]..")), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("  iron-gear-wheel ")), "{out:?}");
    // A report without a timeline compares as none.
    std::fs::write(d.join("verify_report.json"), "{}").unwrap();
    let mut out = vec![];
    compare::compare(&a, &mut |l| out.push(l.to_string())).unwrap();
    assert!(out.iter().any(|l| l.starts_with("recipes over hours []..[]")), "{out:?}");
    let _ = std::fs::remove_dir_all(d.parent().unwrap());
}

#[test]
fn sweep_runs_each_variant_and_seed() {
    let d = run_folder("sweep", "vanilla_t3_L1c", None);
    let out = d.parent().unwrap().join("sweep.json");
    let a = sweep::SweepArgs {
        models: vec![(d.display().to_string(), 0.02)],
        seeds: vec![1, 2],
        variants: vec![
            "base".into(),
            "quiet:p.loop_quiet == true=>p.loop_quiet ~= false".into(),
            "set:loop_quiet=1".into(),
        ],
        jobs: 2,
        out: Some(out.clone()),
        native: false,
        progs: None,
        limit_speed: sweep::LIMIT_SPEED,
        data: Data::Auto,
    };
    let mut said = vec![];
    let res = sweep::sweep(&a, &mut |l| said.push(l.to_string())).unwrap();
    assert_eq!(res.len(), 6);
    // (the runs' lines in the order of the jobs, then the table)
    let order: Vec<(String, u64)> = res.iter().map(|r| (r.variant.clone(), r.seed)).collect();
    assert_eq!(order[0], ("base".to_string(), 1));
    assert_eq!(order[5], ("set".to_string(), 2));
    assert!(res.iter().all(|r| r.verdict == "PASS" || r.verdict == "FAIL"), "{res:?}");
    assert_eq!(said[6], "");
    assert!(said[7].starts_with("variant      model"), "{said:?}");
    assert_eq!(said.len(), 8 + 3);
    let written: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(written.as_array().unwrap().len(), 6);
    assert_eq!(written[0]["hours"], json!(0.02));
    // The base run of seed 1 is the simulator's own run with --seed 1.
    let (m, _) = upgrade::read_model(&d.join("flow_sim_model.json.gz"), &Data::Auto).unwrap();
    let o = flow_sim::run::Options { hours: Some(0.02), seed: Some(1), ..Default::default() };
    let (_, rep) = tools::run(&m, &tools::programs(None), &o, None);
    assert_eq!(res[0].by_hour, rep.by_hour);
    assert_eq!(res[0].verdict, if rep.pass { "PASS" } else { "FAIL" });
    // An unknown replacement stops the sweep before any run.
    let bad = sweep::SweepArgs { variants: vec!["x:no such text=>y".into()], ..a.clone() };
    assert!(sweep::sweep(&bad, &mut |_| {}).unwrap_err().to_string().contains("not found in flow.lua"));
    let _ = std::fs::remove_dir_all(d.parent().unwrap());
}
