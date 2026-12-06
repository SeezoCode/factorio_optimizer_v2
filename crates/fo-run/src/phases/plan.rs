//! The plan phase (Main.kt's stage 1): the production plan from the job, the tuning and the game data. The planner's
//! integer program runs its searches on the phase's threads (the job's search.threads); the plan is the same however
//! many (fo_core::plan::lp::PlanRun). Its steps go to plan/trace.jsonl as they come, one JSON a line: a
//! fo_core::plan::PlanStep with "t" (seconds since the phase started), for the browser UI's plan view.

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use anyhow::Result;
use fo_core::plan::{build_plan_run, sushi, PlanRun, PlanStep, StepSink};
use fo_core::util::fmt::fixed;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// The trace's file name in the plan folder.
pub const TRACE: &str = "trace.jsonl";

/// What the Live panel shows while the planner works.
#[derive(Default)]
struct Board {
    /// The relaxed program's objective: no plan costs less.
    bound: Option<f64>,
    /// The cheapest whole-machine cost so far, and whose.
    best: Option<(f64, String)>,
    /// The integer program's round under way: its label, and each search's (primal, dual, nodes, ended).
    round: Option<(usize, String)>,
    searches: std::collections::BTreeMap<usize, (f64, f64, usize, bool)>,
    /// The last step's kind.
    last: String,
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    let dir = ctx.run.dir(Phase::Plan);
    std::fs::create_dir_all(&dir)?;
    let trace = Arc::new(Mutex::new(std::fs::File::create(dir.join(TRACE))?));
    let board = Arc::new(Mutex::new(Board::default()));
    let threads = ctx.threads(&config) as usize;
    let t0 = ctx.t0;
    let status = || {
        let b = board.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = vec![json!(["threads", threads.to_string()])];
        if let Some(v) = b.bound {
            rows.push(json!(["lower bound", format!("{} (fractional machines)", fixed(v, 1))]));
        }
        if let Some((c, who)) = &b.best {
            rows.push(json!(["best so far", format!("{} ({who})", fixed(*c, 1))]));
        }
        let what = match (&b.round, b.last.as_str()) {
            (Some((r, label)), "search") => {
                let ended = b.searches.values().filter(|s| s.3).count();
                let primal = b.searches.values().map(|s| s.0).fold(f64::INFINITY, f64::min);
                let dual = b.searches.values().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
                let nodes: usize = b.searches.values().map(|s| s.2).sum();
                rows.push(json!([format!("round {r}"), label]));
                rows.push(json!([
                    "searches",
                    format!("{} running, {ended} done, {nodes} nodes", b.searches.len() - ended)
                ]));
                if primal.is_finite() {
                    rows.push(json!(["integer program", format!("best {}", fixed(primal, 1))]));
                }
                if dual.is_finite() {
                    rows.push(json!(["its bound", fixed(dual, 1)]));
                }
                "the integer program (whole machines)".to_string()
            }
            (_, "") => "the plain program".to_string(),
            (None, "relaxed" | "round") => "rounds of whole-machine costs".to_string(),
            // (After the integer program, or the rounds without one: each plan's rates made exact.)
            _ => "balancing the plans exactly".to_string(),
        };
        // (No "left": the planner runs to its end.)
        json!({ "elapsed": t0.elapsed().as_secs_f64(), "what": what, "rows": rows })
    };
    let done = AtomicBool::new(false);
    let stop = Arc::new(AtomicBool::new(false));
    let plan = std::thread::scope(|s| {
        let (trace, board_in) = (trace.clone(), board.clone());
        let sink = move |step: PlanStep| {
            let mut v = serde_json::to_value(&step).unwrap_or(Value::Null);
            v["t"] = json!((t0.elapsed().as_secs_f64() * 1000.0).round() / 1000.0);
            if let Ok(mut f) = trace.lock() {
                let _ = writeln!(f, "{v}");
            }
            let mut b = board_in.lock().unwrap_or_else(|e| e.into_inner());
            match step.kind {
                "relaxed" => b.bound = Some(step.cost),
                "search" => {
                    if b.round.as_ref().map(|r| r.0) != Some(step.round) {
                        b.round = Some((step.round, step.label.clone()));
                        b.searches.clear();
                    }
                    if let Some(p) = step.point {
                        b.searches.insert(p.search, (p.primal, p.dual, p.nodes, p.end));
                    }
                }
                "round" | "balanced" | "chosen" => {
                    if b.best.as_ref().is_none_or(|(c, _)| step.cost < *c) {
                        b.best = Some((step.cost, step.label.clone()));
                    }
                }
                _ => {}
            }
            b.last = step.kind.to_string();
        };
        let run = PlanRun { threads, on_step: Some(StepSink(Arc::new(sink))), stop: Some(stop.clone()) };
        // A stop ends the integer program's searches at their next LP or node with their best so far, and the plan is
        // balanced from the best found by then (seconds; a plain-program round under way is waited for, two minutes
        // at most). Kill (the page) ends the process at once.
        s.spawn(|| {
            ctx.serve_stop_with_status(
                &done,
                &|| stop.store(true, std::sync::atomic::Ordering::Relaxed),
                "the integer program ends its searches with their best so far, then the plan is balanced from it",
                Some(&status),
            )
        });
        let p = build_plan_run(&data, &config, &tuning, &run, &mut |_| {}).map(|p| sushi::for_job(p, &config));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        p
    })?;
    plan.write(&dir.join("plan.json"))?;
    for w in &plan.warnings {
        ctx.say(w);
    }
    if !plan.sushi.is_empty() {
        ctx.say(&format!("on the sushi loop: {}", plan.sushi.keys().cloned().collect::<Vec<_>>().join(", ")));
    }
    let blocks = config.blocks.as_ref().is_some_and(|b| plan.machines.len() > b.max_machines as usize);
    let summary = format!(
        "{} machines, {} nets, {} ports; {}",
        plan.machines.len(),
        plan.nets.len(),
        plan.ports.len(),
        if blocks { "a factory of blocks: split next" } else { "one box: search next" }
    );
    if ctx.stopped() {
        return Ok(Outcome::done(summary + " (stopped early: the best plan found by then)"));
    }
    Ok(Outcome::done(summary))
}
