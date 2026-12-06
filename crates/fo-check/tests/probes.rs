//! The probes' readings (peek, its chain and item views, sum, samples): parity with the scripts (peek2.py,
//! chainlive.py, item.py, sum.py, sa.py) on the hand-made replies of tests/golden/check/probes.json.gz (from dump.py,
//! which runs the scripts with the reply given instead of asked from the game), and the scripts' crashes on replies
//! they could not read.

mod common;

use common::golden;
use fo_check::analysis::GameData;
use fo_check::probes::{self, Timeline, SAMPLE_ITEMS, SAMPLE_PACKS};
use serde_json::{json, Value};

fn fixtures() -> (Value, Vec<Value>) {
    let g = golden("probes.json.gz").expect("tests/golden/check/probes.json.gz");
    (g["fixtures"].clone(), g["cases"].as_array().unwrap().clone())
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_readings_print_what_the_scripts_printed() {
    let (f, cases) = fixtures();
    let data = GameData::parse(&f["data"].to_string()).unwrap();
    let plan = Some(&f["plan"]);
    let state = &f["peek"];
    let mut checked = 0;
    for c in &cases {
        let case = c["case"].as_array().unwrap();
        assert_eq!(c["code"], 0, "{case:?}: the script failed: {}", c["error"]);
        let arg = |i: usize| case[i].as_str().unwrap().to_string();
        let window = |i: usize| case[i].as_u64().unwrap() as usize;
        let rust = match case[0].as_str().unwrap() {
            "peek" => probes::peek("mini", state, plan, &data),
            "chain" => probes::chain("mini", state, plan, &arg(1)),
            "item" => probes::item("mini", state, plan, &arg(1)),
            "sum" if case[1] == "report" => {
                probes::sum("mini_done", &Timeline::from_report(&f["report"]), plan, "pack", window(2))
            }
            "sum" => {
                let reply = &f["tl"][case[2].as_u64().unwrap() as usize];
                probes::sum("mini", &Timeline::from_probe(reply), plan, "pack", window(3))
            }
            "samples" => {
                let rows = f["samples"].as_array().unwrap();
                probes::samples("mini", rows, &strings(&SAMPLE_ITEMS), &strings(&SAMPLE_PACKS))
            }
            other => panic!("unknown case {other}"),
        };
        assert_eq!(rust, c["out"].as_str().unwrap(), "{case:?}");
        checked += 1;
    }
    assert_eq!(checked, 21);
}

#[test]
fn sum_reads_what_the_script_could_not() {
    let (f, _) = fixtures();
    let plan = Some(&f["plan"]);
    let tl = Timeline::from_report(&f["report"]);
    let first = "mini_done: hour 6.0 (finished); pack crafts 850, due 2160; by hour 100 150 150 160 140 150\n";
    let last = "   carriers handed in so far: barrel 6, cell 1; real fluid voids destroyed steam 25k, water 1k\n";
    // A window of none: the script divided by its hours (ZeroDivisionError); its lines are left out.
    assert_eq!(probes::sum("mini_done", &tl, plan, "pack", 0), format!("{first}{last}"));
    // A target whose recipe has another name than the item: the script divided by its planned rate
    // (ZeroDivisionError); its share is "n/a".
    let text = probes::sum("mini_done", &tl, plan, "toy-pack", 1);
    assert!(text.contains("   last 1.0 h: packs 0 of 0.0 due (n/a); recipes due two crafts or more: 5,"), "{text}");
    // The two ends of the window at the same hour: the script divided by none (ZeroDivisionError).
    let mut same = f["report"].clone();
    let timeline = same["timeline"].as_array_mut().unwrap();
    let mut again = timeline[5].clone();
    again["pf"]["pack"] = json!(860);
    timeline.push(again);
    let text = probes::sum("mini_done", &Timeline::from_report(&same), plan, "pack", 1);
    assert_eq!(text.lines().count(), 2, "{text}");
    assert!(text.starts_with(
        "mini_done: hour 6.0 (finished); pack crafts 860, due 2160; by hour 100 150 150 160 140 150 10\n"
    ));
    // A report without a timeline (a check of under an hour): the script stopped with KeyError.
    let empty = Timeline::from_report(&json!({"machines": []}));
    assert_eq!(
        probes::sum("short", &empty, plan, "pack", 4),
        "short: hour 0.0 (finished); pack crafts 0, due 0; by hour \n   carriers handed in so far: none; real fluid voids destroyed n/a\n"
    );
}

#[test]
fn peek_skips_a_recipe_the_data_does_not_know() {
    let (f, _) = fixtures();
    let data = GameData::parse(&f["data"].to_string()).unwrap();
    let mut state = f["peek"].clone();
    // (peek2.py stopped with KeyError on a recipe its data file does not have: a mod's recipe, another data file.)
    state["rec"]["modded"] = json!({"pf": 0, "n": 1, "st": {"no_power": 1}, "lack": {}, "out": {}});
    let text = probes::peek("mini", &state, Some(&f["plan"]), &data);
    assert!(text.starts_with("mini hour 1.0 measure ; recipes under 85% of plan so far: 3 of 8\n"), "{text}");
    assert!(text.contains("       lacks plate (stock 5; makers plate 97%)\n"));
}

#[test]
fn samples_take_the_first_of_each_hour_and_any_items() {
    let rows = vec![
        json!({"h": 0.2, "nets": {"coal": {"1": 3}}, "m": [["pack@normal@0,0", "working", 4, "coal<1=2 ore>6"]]}),
        json!({"h": 1.0, "nets": {"coal": {"1": 1, "2": 1}}, "m": [["pack@normal@0,0", "working", 9, "coal<1=0"]]}),
        json!({"h": 1.5, "nets": {}, "m": [["pack@normal@0,0", "working", 12, "ore>2"]]}),
    ];
    let text = probes::samples("t3", &rows, &strings(&["coal", "ore"]), &strings(&["pack@"]));
    assert_eq!(
        text,
        "t3           h 1.5  packs/h 5 3\n   coal              5 2 | now 0\n   ore               6 0 | now 2\n"
    );
    assert_eq!(probes::samples("none", &[], &strings(&["coal"]), &strings(&["pack@"])), "");
}
