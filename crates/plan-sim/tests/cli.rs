//! The `plan-sim` command itself: its subcommands, usage and errors.

use std::process::Command;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn plan_sim(args: &[&str]) -> (i32, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_plan-sim")).args(args).output().unwrap();
    (o.status.code().unwrap(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

#[test]
fn subcommands() {
    let (code, _, err) = plan_sim(&[]);
    assert_eq!(code, 2);
    for tool in ["sim", "sim2", "margin", "lp-solve", "structure", "balance", "waits"] {
        assert!(err.contains(&format!("  plan-sim {tool} ")), "{err}");
    }
    let plan = format!("{ROOT}/tests/golden/plan_sim/py1_c1/plan_rebalanced.json.gz");
    let (code, out, _) = plan_sim(&["structure", &plan]);
    assert_eq!(code, 0);
    assert!(out.starts_with("machines 50 recipes 50"), "{out}");
    let (code, out, _) = plan_sim(&["sim", &plan, "py-science-pack-1", "rule=stock", "hours=1", "quiet=1"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("rule=stock hours=1 "), "{out}");
    let (code, out, _) = plan_sim(&["sim2", &plan, "py-science-pack-1", "cap=1.02", "hours=1", "runs=2"]);
    assert_eq!(code, 0);
    assert!(out.contains("target over 2 runs"), "{out}");
    let (code, _, err) = plan_sim(&["sim", &plan, "py-science-pack-1", "rule"]);
    assert_eq!(code, 1);
    assert!(err.starts_with("plan-sim sim: 'rule': an option is key=value"), "{err}");
    let (code, _, err) = plan_sim(&["balance", &plan]);
    assert_eq!(code, 1);
    assert!(err.contains("usage: plan-sim balance"), "{err}");
}
