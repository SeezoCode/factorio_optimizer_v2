//! margin, structure, balance and waits: on plans and an in-game check of the repository (tests/golden/plans,
//! tests/golden/plan_sim/py1_c1: the check run solves/py1_c1, a py-science-pack-1 factory), and on small cases made by
//! hand whose answers are known.

use plan_sim::balance::{self, GameData};
use plan_sim::lp_file::{self, Lp};
use plan_sim::margin::margin_run;
use plan_sim::plan::{read_json, Plan};
use plan_sim::{structure, waits};
use serde_json::{json, Value};
use std::path::PathBuf;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

fn golden_plan(name: &str) -> String {
    format!("{ROOT}/tests/golden/plans/{name}.json.gz")
}

fn check_run(file: &str) -> String {
    format!("{ROOT}/tests/golden/plan_sim/py1_c1/{file}")
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("plan-sim-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// "... raw input 1.02x; ..." of margin's last line.
fn raw_input(line: &str) -> f64 {
    let s = line.split("raw input ").nth(1).unwrap();
    s[..s.find('x').unwrap()].parse().unwrap()
}

/// The solution meets every bound and row of the program, and its objective is what it says.
fn check_solution(lp: &Lp, x: &[f64], objective: f64) {
    let tol = |v: f64| 1e-6 * v.abs().max(1.0);
    for (k, v) in lp.vars.iter().enumerate() {
        let lb = v.lb.map_or(0.0, |b| b.f());
        assert!(x[k] >= lb - tol(lb), "x{k} = {} under {lb}", x[k]);
        if let Some(ub) = v.ub {
            assert!(x[k] <= ub.f() + tol(ub.f()), "x{k} = {} over {}", x[k], ub.f());
        }
    }
    for (r, c) in lp.cons.iter().enumerate() {
        let a: f64 = c.terms.iter().map(|&(k, a)| a * x[k]).sum();
        let scale = c.terms.iter().map(|&(k, a)| (a * x[k]).abs()).fold(1.0, f64::max);
        if let Some(lb) = c.lb {
            assert!(a >= lb.f() - 1e-6 * scale, "row {r}: {a} under {}", lb.f());
        }
        if let Some(ub) = c.ub {
            assert!(a <= ub.f() + 1e-6 * scale, "row {r}: {a} over {}", ub.f());
        }
    }
    let obj: f64 = lp.vars.iter().zip(x).map(|(v, x)| v.obj * x).sum();
    assert!((obj - objective).abs() <= 1e-6 * objective.abs().max(1.0), "{obj} against {objective}");
}

#[test]
fn margin_on_a_plan_with_rings() {
    let plan = Plan::read(&golden_plan("solves__jobs__py-science-pack-1_m2")).unwrap();
    let t = "py-science-pack-1";
    let mut last_raw = 0.0;
    for d in ["0", "0.02", "0.05", "0.1"] {
        for keep in [false, true] {
            let r = margin_run(&plan, t, d, None, keep).unwrap_or_else(|e| panic!("{d} {keep}: {e:#}"));
            assert_eq!(r.stage2.status, "OPTIMAL", "{d} {keep}");
            check_solution(&r.lp2, &r.stage2.x, r.stage2.objective);
            let caps: Value = serde_json::from_str(&r.caps.dump()).unwrap();
            let ratio: Vec<f64> = caps["ratio"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
            assert_eq!(ratio.len(), plan.machines.len());
            assert!(ratio.iter().all(|&v| v >= -1e-9), "{d} {keep}: {ratio:?}");
            if keep {
                // no recipe below its plan; with no margin asked for, the plan itself
                assert!(ratio.iter().all(|&v| v >= 1.0 - 1e-6), "{d}: {ratio:?}");
                if d == "0" {
                    assert!(ratio.iter().all(|&v| (v - 1.0).abs() < 1e-6), "{ratio:?}");
                }
            }
            // the bricks that only go round cannot be in surplus once rates may be off
            let exempt: Vec<&str> = caps["exempt"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            if d != "0" {
                assert_eq!(exempt, ["stone-brick", "warm-stone-brick"]);
            }
            let line = r.lines.last().unwrap();
            assert!(
                line.starts_with(&format!("delta {}: OPTIMAL;", &format!("{:.2}", d.parse::<f64>().unwrap()))),
                "{line}"
            );
            // a bigger margin costs raw input
            if keep {
                let raw = raw_input(line);
                assert!(raw >= last_raw - 1e-9, "{d}: raw input {raw} after {last_raw}");
                assert!(raw >= 1.0 + d.parse::<f64>().unwrap() - 0.005, "{d}: raw input {raw}");
                last_raw = raw;
            }
        }
    }
}

#[test]
fn margin_files_and_lp_solve() {
    let dir = Dir::new("margin");
    let pre = dir.path("chem");
    let plan = Plan::read(&golden_plan("solves__jobs__chemical-science-pack_m2")).unwrap();
    let mut out = Vec::new();
    let args: Vec<String> = [
        golden_plan("solves__jobs__chemical-science-pack_m2"),
        "chemical-science-pack".into(),
        pre.clone(),
        "0.02".into(),
    ]
    .into();
    plan_sim::margin::run(&args, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("12 items only go round"), "{text}");
    assert!(text.lines().last().unwrap().starts_with("delta 0.02: OPTIMAL;"), "{text}");
    let caps = read_json(&format!("{pre}_0.02.caps.json")).unwrap();
    assert_eq!(caps["ratio"].as_array().unwrap().len(), plan.machines.len());
    assert!(caps["exempt"].as_array().unwrap().iter().any(|v| v == "barrel"));
    // the programs it left solve again to the same objectives
    for f in [format!("{pre}_0.02.json"), format!("{pre}_0.02.2.json")] {
        let before = read_json(&format!("{f}.sol.json")).unwrap()["objective"].as_f64().unwrap();
        let again = lp_file::solve_file(&f).unwrap();
        assert_eq!(again.status, "OPTIMAL");
        assert!(
            (again.objective - before).abs() <= 1e-6 * before.abs().max(1.0),
            "{f}: {} against {before}",
            again.objective
        );
        let lp = Lp::from_json(&read_json(&f).unwrap()).unwrap();
        check_solution(&lp, &again.x, again.objective);
    }
    // (the same stage-2 objective as OR-Tools' GLOP found for this plan, 73.2006; see docs/RUST_PORT.md)
    let obj = read_json(&format!("{pre}_0.02.2.json.sol.json")).unwrap()["objective"].as_f64().unwrap();
    assert!((obj - 73.20059901198684).abs() < 1e-6, "{obj}");
}

/// The hand-made loop of tests/sims.rs: a barrel goes round between two machines, the target is made on the way.
fn ring_plan() -> Value {
    json!({
        "machines": [
            {"recipe": "plate", "crafts": 1.5, "maxCrafts": 2.0},
            {"recipe": "load", "crafts": 0.5, "maxCrafts": 1.0},
            {"recipe": "unload", "crafts": 0.5, "maxCrafts": 1.0},
            {"recipe": "rod", "crafts": 0.5, "maxCrafts": 2.0}
        ],
        "terminals": [
            {"role": "SOURCE", "item": "ore", "rate": 1.5},
            {"role": "CONSUMER", "item": "ore", "rate": 1.5, "machine": 0},
            {"role": "PRODUCER", "item": "plate", "rate": 1.5, "machine": 0},
            {"role": "CONSUMER", "item": "plate", "rate": 1.0, "machine": 1},
            {"role": "CONSUMER", "item": "barrel", "rate": 0.5, "machine": 1},
            {"role": "PRODUCER", "item": "full", "rate": 0.5, "machine": 1},
            {"role": "CONSUMER", "item": "full", "rate": 0.5, "machine": 2},
            {"role": "PRODUCER", "item": "barrel", "rate": 0.5, "machine": 2},
            {"role": "PRODUCER", "item": "gear", "rate": 0.5, "machine": 2},
            {"role": "CONSUMER", "item": "plate", "rate": 0.5, "machine": 3},
            {"role": "PRODUCER", "item": "rod", "rate": 0.5, "machine": 3},
            {"role": "OUTPUT", "item": "gear", "rate": 0.5},
            {"role": "OUTPUT", "item": "rod", "rate": 0.5}
        ],
        "outputs": {"gear": 0.5, "rod": 0.5},
        "rawRates": {"ore": 1.5}
    })
}

#[test]
fn structure_of_plans() {
    let mut out = Vec::new();
    structure::run(&[check_run("plan_rebalanced.json.gz")], &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.starts_with("machines 50 recipes 50\n"), "{text}");
    assert!(text.contains("items 85  made in plan 71  raw 14"), "{text}");
    assert!(text.contains("biggest loops: [3, 2, 1"), "{text}");
    // the hand-made loop: the barrel is made only next to the target (a knife edge), load and unload are one loop
    let dir = Dir::new("structure");
    let p = dir.path("ring.json");
    std::fs::write(&p, ring_plan().to_string()).unwrap();
    let big = dir.path("big.json");
    let mut out = Vec::new();
    structure::run(&[p, big.clone()], &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("     1  exact, made ONLY as one of several products (knife edge)   e.g. barrel"), "{text}");
    assert!(
        text.contains("     2  exact, made only by single-product makers (self-regulating)   e.g. full, plate"),
        "{text}"
    );
    assert!(text.contains("     2  only leaves (by-product or target)   e.g. rod, gear"), "{text}");
    assert!(text.contains("recipes in a loop with others: 2 of 4; biggest loops: [2, 1, 1]"), "{text}");
    let mut loop_: Vec<String> = serde_json::from_value(read_json(&big).unwrap()["big"].clone()).unwrap();
    loop_.sort();
    assert_eq!(loop_, ["load", "unload"]);
}

fn small_data() -> GameData {
    GameData::from_value(json!({
        "recipes": {
            "plate": {"ingredients": [{"name": "ore", "amount": 1}], "products": [{"name": "plate", "amount": 1}]},
            "gear": {"ingredients": [{"name": "plate", "amount": 2}], "products": [{"name": "gear", "amount": 1}]},
            "slag": {"ingredients": [{"name": "ore", "amount": 1}, {"name": "water", "amount": 10}],
                     "products": [{"name": "slag", "amount_min": 1, "amount_max": 3, "probability": 0.5}]}
        },
        "fluids": {"water": {}}
    }))
    .unwrap()
}

fn small_plan() -> Plan {
    Plan::from_value(&json!({
        "machines": [
            {"recipe": "plate", "crafts": 1.0, "maxCrafts": 1.0},
            {"recipe": "gear", "crafts": 0.5, "maxCrafts": 1.0},
            {"recipe": "slag", "crafts": 0.1, "maxCrafts": 1.0}
        ],
        "terminals": [
            {"role": "CONSUMER", "item": "ore", "rate": 1.0, "machine": 0},
            {"role": "PRODUCER", "item": "plate", "rate": 1.0, "machine": 0},
            {"role": "CONSUMER", "item": "plate", "rate": 1.0, "machine": 1},
            {"role": "PRODUCER", "item": "gear", "rate": 0.5, "machine": 1},
            {"role": "CONSUMER", "item": "ore", "rate": 0.1, "machine": 2},
            {"role": "CONSUMER", "item": "water", "rate": 1.0, "machine": 2},
            {"role": "PRODUCER", "item": "slag", "rate": 0.1, "machine": 2}
        ],
        "outputs": {"gear": 0.5, "slag": 0.1},
        "rawRates": {"ore": 1.1, "water": 1.0}
    }))
    .unwrap()
}

#[test]
fn balance_by_hand() {
    // 100 s: 100 plates, 40 gears, 10 slag crafts (one slag each on average); plates also left (0.2/s), which the
    // factory uses itself
    let rep = json!({
        "measured_s": 100,
        "machines": [{"recipe": "plate", "crafts": 100}, {"recipe": "gear", "crafts": 40}, {"recipe": "slag", "crafts": 10}],
        "inputs": [{"per_s": {"ore": 1.0, "water": 1.0}}, {"per_s": {"ore": 0.1}}],
        "outputs": [{"per_s": {"gear": 0.4, "plate": 0.2}}, {"per_s": {"slag": 0.1}}]
    });
    let mut out = Vec::new();
    let t = balance::balance(&small_plan(), &rep, &small_data(), &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    let near = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12;
    assert!(near(t.raw_in, (1.1, 1.1)), "{t:?}");
    assert!(near(t.leaving, (0.6, 0.7)), "{t:?}");
    assert!(near(t.made, (1.6, 1.5)), "{t:?}");
    assert!(near(t.used, (2.1, 1.9)), "{t:?}");
    assert!((t.left_beyond - 0.2).abs() < 1e-12 && (t.left_used_inside - 0.2).abs() < 1e-12, "{t:?}");
    assert!(
        text.contains(
            "    plate                        left 0.20  plan-leave 0.00  plan-use 1.00  made 1.00  plan-make 1.00"
        ),
        "{text}"
    );
    assert!(text.contains("    ore                    plan 1.10  game 1.10  (100%)"), "{text}");
    assert!(!text.contains("water"), "{text}");
}

#[test]
fn balance_of_a_check_run() {
    let plan = Plan::read(&check_run("plan_rebalanced.json.gz")).unwrap();
    let rep = read_json(&check_run("verify_report.json.gz")).unwrap();
    let d = GameData::read(&format!("{ROOT}/data/pyanodon.json")).unwrap();
    let mut out = Vec::new();
    let t = balance::balance(&plan, &rep, &d, &mut out).unwrap();
    // the planned raw input is the plan's own, items only (geothermal-water#3000 is a fluid at a temperature)
    let planned: f64 = plan.raw_rates.iter().filter(|(k, _)| !d.fluids.contains(balance::base(k))).map(|e| e.1).sum();
    assert!((t.raw_in.0 - planned).abs() < 1e-9, "{t:?}");
    // this check ran its factory at about twice the plan (8351 crafts in 7200 s against 4015 planned), and what came in,
    // was made and was used rose with it
    for (what, (p, g)) in [("raw", t.raw_in), ("made", t.made), ("used", t.used)] {
        assert!(p > 0.0 && g / p > 1.5 && g / p < 2.5, "{what}: {p} planned, {g} in game");
    }
    assert!(t.left_used_inside <= t.left_beyond + 1e-12);
}

#[test]
fn waits_by_hand() {
    // the gear maker is short of plates; the plate maker on its belt is short of ore, which nobody makes; the slag
    // maker stands full of slag nobody wants
    let rep = json!({
        "measured_s": 100,
        "machines": [
            {"recipe": "plate", "crafts": 10, "statuses": {"working": 10, "item_ingredient_shortage": 90},
             "input": {}, "output": {}, "feeds": {}, "drops": [1], "fluids": []},
            {"recipe": "gear", "crafts": 5, "statuses": {"working": 10, "item_ingredient_shortage": 90},
             "input": {"plate": 1}, "output": {}, "feeds": [1], "drops": [2], "fluids": []},
            {"recipe": "slag", "crafts": 1, "statuses": {"working": 5, "full_output": 95},
             "input": {"ore": 3}, "output": {"slag": 10}, "feeds": [3], "drops": {},
             "fluids": [{"io": "input", "name": "water", "amount": 100}]}
        ]
    });
    let (plan, d) = (small_plan(), small_data());
    let ms = waits::machines(&plan, &rep, &d).unwrap();
    let states: Vec<&str> = ms.iter().map(|m| m.state.as_str()).collect();
    assert_eq!(states, ["short", "short", "full"]);
    assert_eq!(ms[0].lack.iter().collect::<Vec<_>>(), ["ore"]);
    assert_eq!(ms[1].lack.iter().collect::<Vec<_>>(), ["plate"]);
    assert!(ms[2].lack.is_empty());
    assert_eq!(ms[2].stuck.iter().collect::<Vec<_>>(), ["slag"]);
    assert!((ms[0].rel - 0.1).abs() < 1e-12 && (ms[1].rel - 0.1).abs() < 1e-12);
    let mut out = Vec::new();
    waits::waits(&plan, &rep, &d, "gear", &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    for want in [
        "usual state: {'short': 2, 'full': 1}",
        "machines usually short: 2, lacking 2 ingredients in all; the supply side of each:",
        "     1  its maker is short itself\n             1 over belts e.g. plate for gear",
        "     1  a raw input\n             1 over robots e.g. ore for plate",
        "     1  holds what nobody lacks (idle, as it should be)\n          e.g. slag (slag)",
        "from gear down through what each machine lacks: 2 machines; the chains end at\n     1  a raw input, over robots",
        "following every wait from gear: 2 machines; their waits end at 1 roots\n    1  short of a raw input",
        "   2 machines wait on: short of a raw input\n        plate [short 90%, work 10%] 10% of plan; lacks ore; holds -  <- lacks raw ore",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
}

#[test]
fn waits_of_a_check_run() {
    let plan = Plan::read(&check_run("plan_rebalanced.json.gz")).unwrap();
    let rep = read_json(&check_run("verify_report.json.gz")).unwrap();
    let d = GameData::read(&format!("{ROOT}/data/pyanodon.json")).unwrap();
    let ms = waits::machines(&plan, &rep, &d).unwrap();
    assert_eq!(ms.len(), 50);
    // the check's meter switches machines off by circuit condition: they count as off
    assert_eq!(ms.iter().filter(|m| m.state == "off").count(), 44);
    assert_eq!(ms.iter().filter(|m| m.state == "short").count(), 6);
    let mut out = Vec::new();
    waits::waits(&plan, &rep, &d, "py-science-pack-1", &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("machines usually short: 6, lacking 6 ingredients in all"), "{text}");
    assert!(text.contains("following every wait from py-science-pack-1: "), "{text}");
}
