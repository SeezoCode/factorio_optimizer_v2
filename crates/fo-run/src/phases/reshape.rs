//! The reshape phase (blocks.repack; step 3 of Factory.kt runFactory): a floorplan of the blocks' real areas, every
//! block free to take any shape, says which shape each block should have; the blocks far from theirs (more than 1.3
//! times off in aspect) are searched again at it, one after another, each for its share of the phase's time. The
//! layouts found go to reshape/block_<n>.json, and the stitch then picks among every shape a block has.
//!
//! It runs after the block search (not beside it: the shapes come from the blocks' final layouts, and both want
//! every core). Run again, it refines what it found before unless started fresh. Commands: stop.

use super::block_search::{search_block, BlockSearch, Current};
use super::{Ctx, Outcome};
use crate::rundir::{hash_file, Phase};
use anyhow::{bail, Result};
use fo_core::blocks::partition::machine_weights;
use fo_core::blocks::{block_config, block_json, reshape_targets, unstitchable};
use fo_core::data::game_constants::game;
use fo_core::search::TrialResult;
use fo_core::util::fmt::fixed;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (mut config, tuning, data, _) = ctx.setting()?;
    let Some(cfg) = config.blocks.clone() else { bail!("the job has no blocks section") };
    if ctx.run.running(Phase::Blocks).is_some() {
        bail!("the blocks phase is running: reshape after it (the shapes come from the blocks' final layouts)");
    }
    config.search.threads = ctx.threads(&config);
    let (split, bps) = super::blocks::split_and_plans(ctx, &data, &config, &tuning)?;
    let plan = &split.plan;
    let n = bps.len();
    let blocks_dir = ctx.run.dir(Phase::Blocks);
    let dir = ctx.run.dir(Phase::Reshape);
    std::fs::create_dir_all(&dir)?;
    let mut variants: Vec<Vec<Arc<TrialResult>>> = vec![];
    for b in 0..n {
        let ls = super::blocks::load_block(&blocks_dir, b)?;
        if ls.is_empty() {
            bail!("block {} has no layout yet: the blocks phase has to find one first", b + 1);
        }
        variants.push(ls.into_iter().map(Arc::new).collect());
    }
    // What was reshaped before, for this split (refined unless fresh); anything else goes.
    let split_hash = hash_file(&ctx.run.dir(Phase::Split).join("split.json")).unwrap_or_default();
    let same_split = std::fs::read_to_string(dir.join("split.sha")).ok().as_deref() == Some(split_hash.as_str());
    if ctx.opts.fresh || !same_split {
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("block_") && name.ends_with(".json") {
                std::fs::remove_file(e.path())?;
            }
        }
    }
    std::fs::write(dir.join("split.sha"), &split_hash)?;

    let wanted = reshape_targets(plan, &split, &variants, &cfg, &config);
    let aspect = |r: &TrialResult| r.w as f64 / r.h as f64;
    let todo: Vec<usize> =
        (0..n).filter(|&b| (wanted[b] / aspect(&variants[b][0])).ln().abs() > 1.3f64.ln()).collect();
    if todo.is_empty() {
        return Ok(Outcome::done("every block is near the shape the floorplan asks for"));
    }
    ctx.say(&format!(
        "reshape: blocks {} to aspects {}",
        todo.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join(", "),
        todo.iter().map(|&b| fixed(wanted[b], 2)).collect::<Vec<_>>().join(", ")
    ));
    let tier = game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
    let weights = machine_weights(plan, &cfg, tier.throughput);
    // Effort: the block's weight and half a unit per link it has (as the block search shares its time).
    let effort = |b: usize| {
        fo_core::util::ksum(split.blocks[b].iter().map(|&m| weights[m]))
            + 0.5 * split.links.iter().filter(|l| l.from == b as i32 || l.to == b as i32).count() as f64
    };
    let effort_todo = todo.iter().map(|&b| effort(b)).sum::<f64>().max(1.0);
    let budget = ctx.opts.limit_s.unwrap_or(config.search.time_budget_s * cfg.repack_share);
    let deadline = Instant::now() + Duration::from_secs_f64(budget.max(0.0));
    let left = || deadline.saturating_duration_since(Instant::now()).as_secs_f64();
    ctx.say(&format!("{} s for {} block(s), {} threads", fixed(budget, 0), todo.len(), config.search.threads));

    let current = Current::default();
    let done = AtomicBool::new(false);
    let found: Mutex<Vec<String>> = Mutex::new(vec![]);
    let mut missed: Vec<usize> = vec![];
    let now = Mutex::new(String::new());
    let t0 = Instant::now();
    let status = || {
        let f = found.lock().unwrap();
        json!({
            "elapsed": t0.elapsed().as_secs_f64(),
            "left": left(),
            "what": *now.lock().unwrap(),
            "rows": [
                ["blocks", format!("{} to reshape: {}", todo.len(),
                    todo.iter().map(|&b| format!("{} to {}", b + 1, fixed(wanted[b], 2))).collect::<Vec<_>>().join(", "))],
                ["found", if f.is_empty() { "none yet".to_string() } else { f.join(", ") }],
            ],
        })
    };
    std::thread::scope(|s| {
        s.spawn(|| {
            ctx.serve_stop_with_status(
                &done,
                &|| current.stop(),
                "the block searched now ends; what was found is kept",
                Some(&status),
            )
        });
        for &b in &todo {
            // (Too little left for a search to find anything: half a minute, less on a short phase.)
            if ctx.stopped() || left() < f64::min(30.0, 0.2 * budget) {
                break;
            }
            let r0 = &variants[b][0];
            let secs = left().min(budget * effort(b) / effort_todo);
            let start = (r0.area() as f64 * 1.15).sqrt().ceil() as i32;
            // What this block was reshaped to before, refined (when it is still a layout of this block).
            let initial = super::blocks::load_block(&dir, b)
                .ok()
                .and_then(|v| v.into_iter().next())
                .filter(|r| unstitchable(&bps[b], r).is_none());
            ctx.say(&format!(
                "reshape block {}: {} x {} to aspect {}, {} s{}",
                b + 1,
                r0.w,
                r0.h,
                fixed(wanted[b], 2),
                fixed(secs, 0),
                initial.as_ref().map_or(String::new(), |r| format!(", from {} x {} found before", r.w, r.h))
            ));
            *now.lock().unwrap() = format!("block {}: {} x {} to aspect {}", b + 1, r0.w, r0.h, fixed(wanted[b], 2));
            let bconfig = block_config(&config, secs, wanted[b], Some(start));
            let what = format!("block {} reshaped", b + 1);
            let r = search_block(
                ctx,
                &data,
                &tuning,
                &current,
                BlockSearch {
                    config: &bconfig,
                    plan: &bps[b].plan,
                    dir: &dir.join(format!("block_{}", b + 1)),
                    label: &format!("r{}", b + 1),
                    what: &what,
                    start_from: None,
                    initial,
                },
            );
            match r {
                Some(r) => {
                    match block_json(std::slice::from_ref(&r)) {
                        Ok(t) => std::fs::write(super::blocks::block_file(&dir, b), t)?,
                        Err(e) => ctx.say(&format!("reshape block {}: saving failed: {e:#}", b + 1)),
                    }
                    ctx.say(&format!("reshape block {}: {} x {} (was {} x {})", b + 1, r.w, r.h, r0.w, r0.h));
                    found.lock().unwrap().push(format!("{}: {} x {}", b + 1, r.w, r.h));
                }
                None => {
                    ctx.say(&format!("reshape block {}: nothing at aspect {}", b + 1, fixed(wanted[b], 2)));
                    missed.push(b);
                }
            }
        }
        done.store(true, Ordering::Relaxed);
        anyhow::Ok(())
    })?;
    let found = found.into_inner().unwrap();
    let mut summary = if found.is_empty() {
        "no block reshaped".to_string()
    } else {
        format!("reshaped {}", found.join(", "))
    };
    if !missed.is_empty() {
        summary += &format!(
            "; nothing for {}",
            missed.iter().map(|b| (b + 1).to_string()).collect::<Vec<_>>().join(", ")
        );
    }
    Ok(if ctx.stopped() { Outcome::stopped(summary) } else { Outcome::done(summary) })
}
