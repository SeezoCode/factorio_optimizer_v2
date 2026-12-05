//! The two simulators (sim, sim2) on small plans made by hand to have a starved or a blocked machine, and on a plan
//! of the repository with every option: they finish, every item is accounted for, no pool goes below empty or holds
//! more than it can, and the machines the small plans are built to starve or block are the ones flagged.

use plan_sim::plan::Plan;
use plan_sim::sim::{self, Ledger, SimResult};
use plan_sim::sim2::{self, RunResult};
use serde_json::{json, Value};

fn args(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

fn plan(v: Value) -> Plan {
    Plan::from_value(&v).unwrap()
}

/// ore -> plate (1 craft/s) -> gear (0.5 crafts/s, 2 plates each); gear is the target and leaves. The smelter runs at
/// most at its plan, the gear maker could run twice as fast.
fn chain() -> Plan {
    plan(json!({
        "machines": [
            {"recipe": "plate", "crafts": 1.0, "maxCrafts": 1.0},
            {"recipe": "gear", "crafts": 0.5, "maxCrafts": 1.0}
        ],
        "terminals": [
            {"role": "SOURCE", "item": "ore", "rate": 1.0},
            {"role": "CONSUMER", "item": "ore", "rate": 1.0, "machine": 0},
            {"role": "PRODUCER", "item": "plate", "rate": 1.0, "machine": 0},
            {"role": "CONSUMER", "item": "plate", "rate": 1.0, "machine": 1},
            {"role": "PRODUCER", "item": "gear", "rate": 0.5, "machine": 1},
            {"role": "OUTPUT", "item": "gear", "rate": 0.5}
        ],
        "outputs": {"gear": 0.5},
        "rawRates": {"ore": 1.0}
    }))
}

/// As chain, but smelting also makes slag, which nobody uses and the plan forgot to let out: once its pool is full
/// the smelter stands.
fn byproduct() -> Plan {
    plan(json!({
        "machines": [
            {"recipe": "smelt", "crafts": 1.0, "maxCrafts": 1.0},
            {"recipe": "gear", "crafts": 0.5, "maxCrafts": 1.0}
        ],
        "terminals": [
            {"role": "SOURCE", "item": "ore", "rate": 1.0},
            {"role": "CONSUMER", "item": "ore", "rate": 1.0, "machine": 0},
            {"role": "PRODUCER", "item": "plate", "rate": 1.0, "machine": 0},
            {"role": "PRODUCER", "item": "slag", "rate": 0.5, "machine": 0},
            {"role": "CONSUMER", "item": "plate", "rate": 1.0, "machine": 1},
            {"role": "PRODUCER", "item": "gear", "rate": 0.5, "machine": 1},
            {"role": "OUTPUT", "item": "gear", "rate": 0.5}
        ],
        "outputs": {"gear": 0.5},
        "rawRates": {"ore": 1.0}
    }))
}

/// A loop: a catalyst (seed) goes round between two machines, the target is made on the way, and a second, faster
/// user of plates (a planned output) competes with the loop for them.
fn ring() -> Plan {
    plan(json!({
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
        "rawRates": {"ore": 1.5},
        "seeds": ["barrel"],
        "rings": ["barrel"]
    }))
}

fn repo_plan() -> Plan {
    let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/golden/plan_sim/py1_c1/plan_rebalanced.json.gz");
    Plan::read(p).unwrap()
}

fn run_sim(p: &Plan, target: &str, opts: &str) -> (SimResult, String) {
    let mut out = Vec::new();
    let r = sim::simulate(p, target, &args(opts), &mut out).unwrap_or_else(|e| panic!("sim {opts}: {e:#}"));
    (r, String::from_utf8(out).unwrap())
}

fn run_sim2(p: &Plan, target: &str, opts: &str) -> (Vec<RunResult>, String) {
    let mut out = Vec::new();
    let r = sim2::simulate(p, target, &args(opts), &mut out).unwrap_or_else(|e| panic!("sim2 {opts}: {e:#}"));
    (r, String::from_utf8(out).unwrap())
}

/// Every item accounted for, and nothing put back from nowhere but where items come from outside (raw inputs,
/// sources, seeds).
fn check_books(what: &str, items: &[String], b: &Ledger, outside: &[&str]) {
    for (i, name) in items.iter().enumerate() {
        let off = b.imbalance(i);
        assert!(off.abs() <= 1e-9 * b.scale(i), "{what}: {name} off by {off} ({b:?})");
        if !outside.contains(&name.as_str()) {
            assert!(b.added[i] <= 1e-9 * b.scale(i), "{what}: {name} put in from outside: {}", b.added[i]);
        }
    }
}

fn check_pools(what: &str, lowest: f64, highest: f64) {
    assert!(lowest >= -1e-9, "{what}: a pool went to {lowest} of its size");
    assert!(highest <= 1.0 + 1e-9, "{what}: a pool held {highest} of its size");
}

fn close(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn sim_chain_runs_at_plan() {
    for opts in ["", "rule=stock", "rule=kanban", "order=fair seed=3", "cap=1", "outlets=check", "sink=1"] {
        let (r, out) = run_sim(&chain(), "gear", opts);
        assert!(close(r.target, 1.0, 0.01), "{opts}: target {} ({out})", r.target);
        assert!(r.rel.iter().all(|&x| close(x, 1.0, 0.01)), "{opts}: {:?}", r.rel);
        check_books(opts, &r.items, &r.ledger, &["ore"]);
        check_pools(opts, r.lowest, r.highest);
        let name = if opts.is_empty() { "rule=free (as built)" } else { opts };
        assert!(out.lines().any(|l| l.starts_with(name) && l.contains(" target 100% |")), "{out}");
    }
}

#[test]
fn sim_flags_the_starved_machine() {
    // raw input at half its plan: the smelter is short of ore, and everything runs at half
    let (r, out) = run_sim(&chain(), "gear", "raw=0.5 trace=1");
    assert!(close(r.target, 0.5, 0.01), "target {}", r.target);
    assert!(close(r.rel[0], 0.5, 0.01) && close(r.rel[1], 0.5, 0.01), "{:?}", r.rel);
    assert_eq!(r.state[0].kind, "short");
    assert_eq!(r.state[0].items, ["ore"]);
    assert!(out.contains("waits from the target:"), "{out}");
    assert!(out.contains("plate [short ore] 50%"), "{out}");
    check_books("raw=0.5", &r.items, &r.ledger, &["ore"]);
    // every machine out for the whole run: nothing is made
    let (r, _) = run_sim(&ring(), "gear", "outage=1:0:8");
    assert!(r.target < 0.01, "target {}", r.target);
}

#[test]
fn sim_flags_the_blocked_machine() {
    let (r, out) = run_sim(&byproduct(), "gear", "trace=1");
    assert!(r.target < 0.01, "target {} ({out})", r.target);
    assert_eq!(r.state[0].kind, "blocked");
    assert_eq!(r.state[0].items, ["slag"]);
    assert_eq!(r.state[1].kind, "short");
    assert_eq!(r.state[1].items, ["plate"]);
    assert!(out.contains("smelt [blocked slag]"), "{out}");
    check_books("blocked", &r.items, &r.ledger, &["ore"]);
    // the same plan with every pool let out when full: slag leaves, and the target is made at plan
    let (r, _) = run_sim(&byproduct(), "gear", "outlets=all");
    assert!(close(r.target, 1.0, 0.01), "target {}", r.target);
    assert_eq!(r.state[0].kind, "running");
    let slag = r.items.iter().position(|i| i == "slag").unwrap();
    assert!(close(r.ledger.removed[slag], r.ledger.made[slag], 30.0 + 1e-6), "{:?}", r.ledger);
}

#[test]
fn sim_loop_and_rules() {
    for opts in [
        "",
        "rule=stock",
        "rule=kanban",
        "reserve=0.2",
        "seedkeep=1",
        "seedkeep=warm",
        "cap=1.1 noise=0.05 seed=2",
        "cap=1 meter=multi noise1=0.1",
        "head=1.5",
        "outage=0.3:1:2",
        "order=fair",
        "outlets=surplus",
        "outlets=none",
        "buf=10 dt=2 hours=3",
    ] {
        let (r, out) = run_sim(&ring(), "gear", opts);
        check_books(opts, &r.items, &r.ledger, &["ore", "barrel"]);
        check_pools(opts, r.lowest, r.highest);
        assert!(r.target.is_finite() && r.target >= 0.0, "{opts}: {out}");
    }
    // the rod maker runs four times faster than its plan in rule=free and takes the loop's plates; pull (stock) keeps
    // it to what leaves
    let (free, _) = run_sim(&ring(), "gear", "outlets=check");
    let (stock, _) = run_sim(&ring(), "gear", "outlets=check rule=stock");
    assert!(stock.target >= free.target - 1e-9, "stock {} free {}", stock.target, free.target);
}

#[test]
fn sim_is_deterministic_and_seeded() {
    let (a, ao) = run_sim(&ring(), "gear", "order=fair noise=0.1 cap=1.2 seed=5");
    let (b, bo) = run_sim(&ring(), "gear", "order=fair noise=0.1 cap=1.2 seed=5");
    assert_eq!(ao, bo);
    assert_eq!(a.rel, b.rel);
    let (c, _) = run_sim(&ring(), "gear", "order=fair noise=0.1 cap=1.2 seed=6");
    assert_ne!(a.rel, c.rel);
}

#[test]
fn sim_dump_and_tight() {
    let dir = std::env::temp_dir().join(format!("plan-sim-dump-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("rel.json");
    let (r, _) = run_sim(&ring(), "gear", &format!("dump={}", f.display()));
    let dumped: Vec<f64> = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
    assert_eq!(dumped, r.rel);
    let (_, out) = run_sim(&ring(), "gear", &format!("tight={}:0.5 cap=2", f.display()));
    assert!(out.contains("tightly metered machines:"), "{out}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn sim_bad_options() {
    let mut out = Vec::new();
    assert!(sim::simulate(&chain(), "gear", &args("rule"), &mut out).is_err());
    assert!(sim::simulate(&chain(), "gear", &args("colour=red"), &mut out).is_err());
    assert!(sim::simulate(&chain(), "nothing", &[], &mut out).is_err());
    assert!(sim::simulate(&chain(), "gear", &args("outlets=some"), &mut out).is_err());
    assert!(sim::simulate(&chain(), "gear", &args("outage=0.5"), &mut out).is_err());
    assert!(sim::simulate(&chain(), "gear", &args("outage=2:0:1"), &mut out).is_err());
    assert!(sim::simulate(&chain(), "gear", &args("dt=0"), &mut out).is_err());
    assert!(sim2::simulate(&chain(), "gear", &args("dt=-5"), &mut out).is_err());
    assert!(sim2::simulate(&chain(), "gear", &args("runs=0"), &mut out).is_err());
    assert!(sim2::simulate(&chain(), "gear", &args("outlets=surplus"), &mut out).is_err());
}

#[test]
fn sim_hours_at_any_step() {
    // the target by hour has one figure an hour whatever the step (sim.py binned every 720 steps)
    for dt in ["5", "2", "10"] {
        let (_, out) = run_sim(&chain(), "gear", &format!("dt={dt} hours=3"));
        let line = out.lines().find(|l| l.starts_with("   target by hour, % of plan: ")).unwrap();
        let figures: Vec<&str> = line.rsplit(": ").next().unwrap().split(' ').collect();
        assert_eq!(figures.len(), 3, "{line}");
        assert!(figures[1..].iter().all(|f| *f == "100"), "{line}");
    }
}

fn check_run(what: &str, r: &RunResult, items: &[String], outside: &[&str]) {
    check_books(what, items, &r.ledger, outside);
    check_pools(what, r.lowest, r.highest);
    assert!(r.target.is_finite() && r.target >= 0.0, "{what}: target {}", r.target);
}

fn items_of(p: &Plan) -> Vec<String> {
    let mut v: Vec<String> = p.terminals.iter().map(|t| t.item.clone()).collect();
    v.sort();
    v.dedup();
    v
}

#[test]
fn sim2_chain_runs_at_plan() {
    let items = items_of(&chain());
    for opts in ["", "rule=stock", "share=prop", "share=small", "tank=2", "units=1", "lag=20", "built=1", "cap=1"] {
        let (r, out) = run_sim2(&chain(), "gear", opts);
        let r = &r[0];
        assert!(close(r.target, 1.0, 0.02), "{opts}: target {} ({out})", r.target);
        check_run(opts, r, &items, &["ore"]);
    }
}

#[test]
fn sim2_flags_the_starved_and_the_blocked() {
    let (r, out) = run_sim2(&chain(), "gear", "raw=0.5 trace=1");
    assert!(close(r[0].target, 0.5, 0.02), "target {}", r[0].target);
    assert_eq!(r[0].lacking[0], ["ore"]);
    assert!(out.contains("furthest behind:"), "{out}");
    let items = items_of(&byproduct());
    let (r, out) = run_sim2(&byproduct(), "gear", "outlets=plan trace=1");
    assert!(r[0].target < 0.01, "target {} ({out})", r[0].target);
    assert_eq!(r[0].blocked[0], ["slag"]);
    assert_eq!(r[0].lacking[1], ["plate"]);
    assert!(out.contains("machines blocked by a full one: 1 smelt"), "{out}");
    check_run("blocked", &r[0], &items, &["ore"]);
    let (r, _) = run_sim2(&byproduct(), "gear", "outlets=all");
    assert!(close(r[0].target, 1.0, 0.02), "target {}", r[0].target);
    assert!(r[0].blocked[0].is_empty());
}

#[test]
fn sim2_loop_and_options() {
    let items = items_of(&ring());
    for opts in [
        "",
        "rule=stock",
        "outlets=check",
        "outlets=plan",
        "share=large",
        "share=prop noise=0.1 lo=0.1",
        "tank=2",
        "tank=2 needfirst=1 reqmin=10",
        "units=1 bucket=3 bsecs=5",
        "units=1 boost=2",
        "lag=30",
        "seedkeep=1 seedbuf=120",
        "seedkeep=warm",
        "cap=1.1 meter=outlet",
        "fill=3:1",
        "prog0=auto",
        "prog0=users prog0f=2",
        "fluidk=2 ringroom=3 ringseed=0.5",
        "bigk=8 buf=20",
        "outage=0.5:1:3",
        "sink=1 raw=1.2",
        "trace=2",
        "trace=3",
    ] {
        let (r, _) = run_sim2(&ring(), "gear", opts);
        check_run(opts, &r[0], &items, &["ore", "barrel"]);
    }
    let (r, out) = run_sim2(&ring(), "gear", "runs=4 noise=0.1 share=order");
    assert_eq!(r.len(), 4);
    assert!(out.contains("target over 4 runs"), "{out}");
}

#[test]
fn sim2_is_deterministic_and_seeded() {
    let (a, ao) = run_sim2(&ring(), "gear", "noise=0.2 seed=5");
    let (b, bo) = run_sim2(&ring(), "gear", "noise=0.2 seed=5");
    assert_eq!(ao, bo);
    assert_eq!(a[0].rel, b[0].rel);
    let (c, _) = run_sim2(&ring(), "gear", "noise=0.2 seed=6");
    assert_ne!(a[0].rel, c[0].rel);
}

/// The repository's plan of a py-science-pack-1 factory, with every option of each simulator (two hours each).
#[test]
fn repo_plan_with_every_option() {
    let p = repo_plan();
    let items = items_of(&p);
    // items that come from outside: raw inputs (no maker), sources, and the loops' seeds and catalysts
    let mut made: Vec<&str> = p.terminals.iter().filter(|t| t.role == "PRODUCER").map(|t| t.item.as_str()).collect();
    made.sort();
    let mut outside: Vec<&str> = items.iter().map(String::as_str).filter(|i| made.binary_search(i).is_err()).collect();
    outside.extend(p.terminals.iter().filter(|t| t.role == "SOURCE").map(|t| t.item.as_str()));
    outside.extend(p.seeds.iter().map(String::as_str));
    outside.extend(p.ports.iter().filter(|q| q.priming).map(|q| q.item.as_str()));
    let t = "py-science-pack-1";
    // (as built, every machine flat out, the plan makes no science at all; metered or pulled, it does: the finding of
    // docs/WHY_NO_SCIENCE.md)
    for (opts, least) in [
        ("", 0.0),
        ("rule=stock trace=1", 0.9),
        ("rule=kanban cap=1.1", 0.0),
        ("reserve=0.2", 0.0),
        ("cap=1.02 noise=0.05 outlets=check seedkeep=warm", 0.9),
        ("order=fair outage=0.1:0.5:1", 0.0),
    ] {
        let (r, out) = run_sim(&p, t, &format!("hours=2 {opts}"));
        check_books(opts, &r.items, &r.ledger, &outside);
        check_pools(opts, r.lowest, r.highest);
        assert_eq!(r.rel.len(), p.machines.len());
        assert!(r.target >= least, "{opts}: {out}");
    }
    for (opts, least) in [
        ("", 0.0),
        ("tank=2 needfirst=1 prog0=users", 0.0),
        ("units=1 lag=10 share=small", 0.0),
        ("rule=stock outlets=check fill=3:1", 0.0),
        ("fluidk=2 ringroom=2 cap=1.02", 0.9),
    ] {
        let (r, out) = run_sim2(&p, t, &format!("hours=2 {opts}"));
        check_run(opts, &r[0], &items, &outside);
        assert!(r[0].target >= least, "{opts}: {out}");
    }
}
