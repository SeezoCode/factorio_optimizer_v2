//! Parity with the Kotlin version's planner. The golden files come from tests/golden/src/PlanDump.java
//! (tests/golden/make.sh): for every job in the repository and the planner's own cases (tests/golden/jobs_plan),
//! the recipes quality production, raw by-products and launch products add or change, and the plan.
//!
//! What is compared:
//! - the prepared data and job: exactly;
//! - the plan: exactly (numbers to 1e-7) where both solvers pick the same optimum; else the plan must be at least as
//!   good by its whole-machine cost (machines, inputs and leftovers as the planner weighs them) and balance every item.
//!   The Kotlin version solved with OR-Tools (GLOP, SCIP), this one with HiGHS: where a program has several optimal
//!   solutions they may pick different ones.
//!
//! Base game and Krastorio jobs run in `plans_match_kotlin`; Pyanodon's (minutes each) in `py_plans_match_kotlin`
//! (`cargo test --release -p fo-core --test plan_parity -- --ignored`). FO_PLAN_FILTER=<text> runs only the cases
//! whose file name contains it. Game data loads set process-wide tables, so cases run one after another.

mod common;
use common::root;
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::data_model::{Recipe, RootData};
use fo_core::data::load_root_data;
use fo_core::plan::{build_plan, lp::effective_machines, prepare, ProductionPlan};
use fo_core::util::jsoncmp::diff;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Read;
use std::time::Instant;

fn read_gz(path: &std::path::Path) -> Value {
    let f = std::fs::File::open(path).expect("golden file");
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

fn num(v: f64) -> Value {
    json!(v)
}
fn opt(v: Option<f64>) -> Value {
    v.map(num).unwrap_or(Value::Null)
}

fn recipe_dump(r: &Recipe) -> Value {
    json!({
        "ingredients": r.ingredients.iter().map(|g| json!([g.name, g.type_, num(g.amount)])).collect::<Vec<_>>(),
        "products": r.products.iter().map(|p| json!([p.name, p.type_, num(p.amount), opt(p.probability),
            opt(p.extra_count_fraction), num(p.expected_amount())])).collect::<Vec<_>>(),
        "main": r.main_product.as_ref().map(|m| m.name.clone()),
        "hidden": r.hidden,
    })
}

fn prepared_dump(base: &RootData, data: &RootData, config: &RunConfiguration) -> Value {
    let mut recipes = serde_json::Map::new();
    for (name, r) in &data.recipes {
        let d = recipe_dump(r);
        if base.recipes.get(name).is_some_and(|was| recipe_dump(was) == d && was.name == r.name) {
            continue;
        }
        recipes.insert(name.clone(), d);
    }
    json!({
        "recipes": recipes,
        "mixed_outputs": config.mixed_outputs.iter().map(|m| json!({"edge": m.edge, "items": m.items})).collect::<Vec<_>>(),
        "machines": config.machines,
        "effective_machines": effective_machines(config, Some(data)),
    })
}

/// The plan's whole-machine cost as the planner weighs it: machines by area (an assembler 1), what comes in, and
/// what leaves that is not a target.
fn plan_cost(plan: &ProductionPlan, data: &RootData, config: &RunConfiguration, tuning: &Tuning) -> f64 {
    let t = &tuning.planner;
    let fluid = |i: &str| data.fluids.contains_key(i);
    let targets: HashSet<&str> = config.targets.iter().map(|t| t.name.as_str()).collect();
    let may_leave: HashSet<&str> =
        config.mixed_outputs.iter().flat_map(|m| m.items.iter().map(|s| s.as_str())).collect();
    let machines: f64 = plan.machines.iter().map(|m| (m.w * m.h) as f64 / 9.0).sum();
    let supply: f64 =
        plan.raw_rates.iter().map(|(i, v)| v * if fluid(i) { t.supply_cost_fluid } else { t.supply_cost_item }).sum();
    let surplus: f64 = plan
        .outputs
        .iter()
        .filter(|(i, _)| !targets.contains(i.as_str()))
        .map(|(i, v)| {
            v * (if fluid(i) { t.surplus_cost_fluid } else { t.surplus_cost_item })
                * if may_leave.contains(i.as_str()) { 0.01 } else { 1.0 }
        })
        .sum();
    machines + supply + surplus
}

/// Items made, supplied, used and leaving do not add up (beyond rounding), as "item: made + in - used - out".
fn imbalances(plan: &ProductionPlan) -> Vec<String> {
    let mut all: indexmap::IndexSet<String> = indexmap::IndexSet::new();
    for m in &plan.machines {
        all.extend(m.products.keys().cloned());
        all.extend(m.demand.keys().cloned());
        all.extend(m.fluid_demand.keys().cloned());
    }
    all.extend(plan.raw_rates.keys().cloned());
    all.extend(plan.outputs.keys().cloned());
    let mut out = Vec::new();
    for i in &all {
        let made: f64 = plan.machines.iter().map(|m| m.products.get(i).copied().unwrap_or(0.0)).sum();
        let used: f64 =
            plan.machines.iter().map(|m| m.demand.get(i).or(m.fluid_demand.get(i)).copied().unwrap_or(0.0)).sum();
        let supply = plan.raw_rates.get(i).copied().unwrap_or(0.0);
        let leaves = plan.outputs.get(i).copied().unwrap_or(0.0);
        let off = made + supply - used - leaves;
        let scale = made.max(used).max(supply).max(leaves);
        if off.abs() > 1e-6 * scale + 1e-9 && !plan.launched.contains_key(i) {
            out.push(format!("{}: {} + {} - {} - {} = {}", i, made, supply, used, leaves, off));
        }
    }
    out
}

struct Outcome {
    name: String,
    line: String,
    failures: Vec<String>,
}

fn run_case(path: &std::path::Path) -> Outcome {
    let g = read_gz(path);
    let name = path.file_name().unwrap().to_string_lossy().trim_end_matches(".json.gz").to_string();
    let file = g["file"].as_str().unwrap().to_string();
    let mut failures = Vec::new();
    let text = std::fs::read_to_string(common::job_file(&file)).expect("job file");
    let config0 = match RunConfiguration::parse(&text) {
        Ok(c) => c,
        Err(e) => {
            if g.get("job_error").is_none() {
                failures.push(format!("{}: the job does not read: {:#}", name, e));
            }
            return Outcome { name, line: "job refused (as in Kotlin)".into(), failures };
        }
    };
    if let Some(e) = g.get("job_error") {
        failures.push(format!("{}: Kotlin refused the job ({}), Rust read it", name, e));
        return Outcome { name, line: String::new(), failures };
    }
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    let base = load_root_data(config0.data.as_deref().unwrap_or("recipes.json")).expect("game data");
    let (data, config) = prepare(&base, &config0);
    let prepared = prepared_dump(&base, &data, &config);
    for d in diff(&g["prepared"], &prepared, 1e-12, 8) {
        failures.push(format!("{} prepared: {}", name, d));
    }
    let t0 = Instant::now();
    let plan = build_plan(&data, &config, &tuning);
    let secs = t0.elapsed().as_secs_f64();
    let kotlin_secs = g["seconds"].as_f64().unwrap_or(f64::NAN);
    let plan = match (plan, g.get("plan")) {
        (Err(e), None) => {
            let theirs = g["error"].as_str().unwrap_or("");
            let ours = format!("{:#}", e);
            // The solver's status name may differ; the rest of the message should not.
            let strip = |s: &str| s.split("; ").skip(1).collect::<Vec<_>>().join("; ");
            if strip(theirs) != strip(&ours) {
                failures.push(format!("{}: errors differ:\n  kotlin: {}\n  rust:   {}", name, theirs, ours));
            }
            return Outcome { name, line: format!("no plan, as in Kotlin ({:.1}s)", secs), failures };
        }
        (Err(e), Some(_)) => {
            failures.push(format!("{}: no plan: {:#}", name, e));
            return Outcome { name, line: String::new(), failures };
        }
        (Ok(_), None) => {
            failures.push(format!("{}: Kotlin found no plan ({}), Rust did", name, g["error"]));
            return Outcome { name, line: String::new(), failures };
        }
        (Ok(p), Some(_)) => p,
    };
    let theirs: ProductionPlan = ProductionPlan::parse(&g["plan"].to_string()).expect("Kotlin plan reads as a plan");
    let ours: Value = serde_json::from_str(&plan.to_json()).unwrap();
    let mut kotlin = g["plan"].clone();
    let mut ours_cmp = ours.clone();
    kotlin.as_object_mut().unwrap().remove("warnings");
    ours_cmp.as_object_mut().unwrap().remove("warnings");
    let diffs = diff(&kotlin, &ours_cmp, 1e-7, 6);
    let (ck, cr) = (plan_cost(&theirs, &data, &config, &tuning), plan_cost(&plan, &data, &config, &tuning));
    for d in imbalances(&plan) {
        failures.push(format!("{} imbalance: {}", name, d));
    }
    let verdict = if diffs.is_empty() {
        if theirs.warnings != plan.warnings {
            failures.push(format!(
                "{} warnings differ:\n  kotlin: {:?}\n  rust:   {:?}",
                name, theirs.warnings, plan.warnings
            ));
        }
        "identical".to_string()
    } else if cr <= ck * (1.0 + 1e-6) + 1e-9 {
        format!("equivalent or better (first difference {})", diffs[0])
    } else {
        failures.push(format!("{}: worse plan, cost {:.4} vs Kotlin's {:.4}; {}", name, cr, ck, diffs.join("; ")));
        "WORSE".to_string()
    };
    let line = format!(
        "{} machines {} vs {}, cost {:.3} vs {:.3}, {:.1}s vs {:.1}s",
        verdict,
        plan.machines.len(),
        theirs.machines.len(),
        cr,
        ck,
        secs,
        kotlin_secs
    );
    Outcome { name, line, failures }
}

fn cases(py: bool) -> Vec<std::path::PathBuf> {
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_PLAN_FILTER").unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir("tests/golden/plans")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| p.to_string_lossy().ends_with(".json.gz") && p.to_string_lossy().contains(&filter));
    files.sort();
    files
        .into_iter()
        .filter(|p| {
            let g = read_gz(p);
            (g["data"].as_str() == Some("data/pyanodon.json")) == py
        })
        .collect()
}

fn run(py: bool) {
    let files = cases(py);
    assert!(py || files.len() >= 20, "golden plans missing from tests/golden/plans");
    let mut failures = Vec::new();
    let mut identical = 0;
    for f in &files {
        let o = run_case(f);
        eprintln!("{}: {}", o.name, o.line);
        if o.line.starts_with("identical") {
            identical += 1;
        }
        failures.extend(o.failures);
    }
    eprintln!("{} of {} plans identical", identical, files.len());
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn plans_match_kotlin() {
    run(false);
}

#[test]
#[ignore]
fn py_plans_match_kotlin() {
    run(true);
}
