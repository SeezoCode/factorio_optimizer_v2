//! The plan phase (Main.kt's stage 1): the production plan from the job, the tuning and the game data.

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use anyhow::Result;
use fo_core::plan::{build_plan, sushi};
use std::sync::atomic::AtomicBool;

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    let done = AtomicBool::new(false);
    let plan = std::thread::scope(|s| {
        // The planner cannot be interrupted midway: a stop is answered, and the plan ends as it would.
        s.spawn(|| {
            ctx.serve_stop_only(&done, &|| {}, "the planner finishes its current program first (minutes for Pyanodon)")
        });
        let p = build_plan(&data, &config, &tuning).map(|p| sushi::for_job(p, &config));
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        p
    })?;
    let dir = ctx.run.dir(Phase::Plan);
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
        return Ok(Outcome::done(summary + " (the stop came too late to matter)"));
    }
    Ok(Outcome::done(summary))
}
