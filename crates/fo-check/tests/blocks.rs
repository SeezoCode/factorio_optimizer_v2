//! blocks (blocks.py) without a game: the blocks of a run folder in either layout, the check's options for a block,
//! and the summary of block reports already there (--report-only), as blocks.py printed it.

mod common;

use common::{env, scratch};
use fo_check::blocks::{self, BlocksArgs};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn machine(
    recipe: &str,
    (x, y): (f64, f64),
    crafts: i64,
    status: &str,
    statuses: Value,
    input: Value,
    output: Value,
) -> Value {
    json!({"recipe": recipe, "x": x, "y": y, "crafts": crafts, "status": status, "statuses": statuses,
           "input": input, "output": output})
}

/// A block report: a catalyst machine standing full with its own ingredient in its output (deadlocked), one standing
/// full of its product, one full a third of the time, and twelve machines that crafted nothing (one of a recipe the
/// plan names with a temperature tag, one working that has just started, one the plan does not have).
fn block_report() -> Value {
    let mut ms = vec![
        machine(
            "catalyst",
            (10.5, 4.5),
            3,
            "full_output",
            json!({"full_output": 8, "working": 2}),
            json!({"cat": 1, "ore": 4}),
            json!({"cat": 2, "pure": 10}),
        ),
        machine(
            "gear",
            (3.0, 7.0),
            90,
            "full_output",
            json!({"full_output": 5, "working": 5}),
            json!({"plate": 4}),
            json!({"gear": 50}),
        ),
        machine(
            "gear",
            (6.0, 7.0),
            120,
            "working",
            json!({"full_output": 3, "working": 7}),
            json!({}),
            json!({"gear": 1}),
        ),
        machine(
            "agar",
            (0.5, 0.5),
            0,
            "fluid_ingredient_shortage",
            json!({"fluid_ingredient_shortage": 10}),
            json!({}),
            json!({}),
        ),
        machine("gear", (9.0, 7.0), 0, "working", json!({"working": 1}), json!({}), json!({})),
        machine("unplanned", (1.0, 1.0), 0, "no_power", json!({}), json!({}), json!({})),
    ];
    for i in 0..10 {
        ms.push(machine(
            "plate",
            (20.0 + i as f64, 2.0),
            0,
            "item_ingredient_shortage",
            json!({"item_ingredient_shortage": 4}),
            json!({}),
            Value::Null,
        ));
    }
    json!({"measured_s": 600, "machines": ms})
}

fn block_plan() -> Value {
    let m = |r: &str| json!({"recipe": r, "crafts": 1.0});
    json!({"machines": [m("catalyst"), m("gear"), m("gear"), m("gear"), m("agar#150"), m("plate"), m("plate")]})
}

#[test]
fn the_blocks_of_either_layout() {
    let d = scratch("blocks-layouts");
    // verify.py's layout: block_<n>/ with the test copy; the check writes into it.
    let k = d.join("kotlin");
    for n in ["1", "10", "2"] {
        write(&k.join(format!("block_{n}/plan.json")), "{}");
    }
    write(&k.join("block_1/test_output_string.txt"), "0e");
    write(&k.join("block_10/test_output_string.txt"), "0e");
    write(&k.join("block_x/test_output_string.txt"), "0e");
    write(&k.join("block_+3/test_output_string.txt"), "0e");
    write(&k.join("test_output_string.txt"), "0e");
    write(&k.join("resume/job.json"), "{}");
    let bs = blocks::blocks_of(&k);
    assert_eq!(bs.iter().map(|b| b.n).collect::<Vec<_>>(), vec![1, 10], "block_2 has no test copy");
    assert_eq!(bs[0].out, k.join("block_1"));
    assert_eq!(bs[0].test_copy, k.join("block_1/test_output_string.txt"));
    assert_eq!(bs[1].ports, k.join("block_10/ports.json"));
    assert_eq!(blocks::default_job(&k), Some(k.join("resume/job.json")));

    // The Rust run folder: blocks/block_<n>/ with its plan and result/; the check writes into its check/.
    let r = d.join("rust");
    write(&r.join("job.json"), "{}");
    write(&r.join("blocks/block_3/plan.json"), "{}");
    write(&r.join("blocks/block_3/result/test_output_string.txt"), "0e");
    write(&r.join("blocks/block_4/plan.json"), "{}");
    let bs = blocks::blocks_of(&r);
    assert_eq!(bs.len(), 1);
    assert_eq!(bs[0].n, 3);
    assert_eq!(bs[0].out, r.join("blocks/block_3/check"));
    assert_eq!(bs[0].plan, r.join("blocks/block_3/plan.json"));
    assert_eq!(bs[0].ports, r.join("blocks/block_3/result/ports.json"));
    assert_eq!(blocks::default_job(&r), Some(r.join("job.json")));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_blocks_check_has_verify_pys_options() {
    let a = BlocksArgs::default();
    assert_eq!(blocks::check_flags(&a), ["--warmup", "1800.0", "--measure", "600.0", "--machines", "--uncapped"]);
    let a = BlocksArgs { job: Some("jobs/x.json".into()), flow: true, capped: true, warmup: 60.0, measure: 30.5, ..a };
    assert_eq!(
        blocks::check_flags(&a),
        ["--warmup", "60.0", "--measure", "30.5", "--machines", "--job", "jobs/x.json", "--flow"]
    );
}

#[test]
fn report_only_summarizes_the_block_reports() {
    let d = scratch("blocks-summary");
    let run = d.join("run");
    write(&run.join("resume/job.json"), "{}");
    for n in [1, 2, 5] {
        write(&run.join(format!("block_{n}/test_output_string.txt")), "0e");
        write(&run.join(format!("block_{n}/plan.json")), &block_plan().to_string());
    }
    write(&run.join("block_1/verify_report.json"), &block_report().to_string());
    // Block 2 ran clean; block 5 has no report yet.
    let clean =
        json!({"machines": [machine("gear", (1.0, 1.0), 50, "working", json!({"working": 9}), json!({}), json!({}))]});
    write(&run.join("block_2/verify_report.json"), &clean.to_string());

    let said = Mutex::new(vec![]);
    let say = |l: &str| said.lock().unwrap().push(l.to_string());
    let a = BlocksArgs { report_only: true, ..Default::default() };
    let code = blocks::run(&run, &a, &env(), &say).unwrap();
    assert_eq!(code, 1, "a block has a deadlocked machine");
    let text = "block 1: 16 machines, 2 standing full, 1 deadlocked, 11 crafted nothing while measured\n\
                \x20 DEADLOCK catalyst at (10.5,4.5): its output holds its own ingredient cat\n\
                \x20 full gear at (3.0,7.0): output {'gear': 50}\n\
                \x20 idle agar at (0.5,0.5): fluid_ingredient_shortage\n\
                \x20 idle plate at (20.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (21.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (22.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (23.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (24.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (25.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (26.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (27.0,2.0): item_ingredient_shortage\n\
                \x20 idle plate at (28.0,2.0): item_ingredient_shortage\n\
                \x20 ... 1 more idle\n\
                block 2: 1 machines, 0 standing full, 0 deadlocked, 0 crafted nothing while measured\n\
                block 5: no report";
    assert_eq!(said.lock().unwrap().as_slice(), [text]);
    assert_eq!(std::fs::read_to_string(run.join("blocks_check.txt")).unwrap(), format!("{text}\n"));

    // --only: block 2 alone, no deadlock.
    let a = BlocksArgs { only: Some(vec![2, 7]), ..a };
    assert_eq!(blocks::run(&run, &a, &env(), &|_: &str| {}).unwrap(), 0);
    assert_eq!(
        std::fs::read_to_string(run.join("blocks_check.txt")).unwrap(),
        "block 2: 1 machines, 0 standing full, 0 deadlocked, 0 crafted nothing while measured\n"
    );
    let _ = std::fs::remove_dir_all(&d);
}
