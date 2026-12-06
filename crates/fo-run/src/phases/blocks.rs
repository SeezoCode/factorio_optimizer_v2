//! The blocks phase (the block search of Factory.kt runFactory, on the block engine): every block of the split
//! searched in turns until the time for blocks is up, the phase is stopped, or every search is done. Each better
//! layout is saved as it comes (blocks/block_<n>.json, the Kotlin resume format, and blocks/block_<n>/result), so a
//! stop loses nothing and the next start continues from them. Stitching is not part of it: the stitch phase runs on
//! command, beside this one if wanted, and tells it which blocks set the factory's size ("critical").
//!
//! Commands: stop, stop now, pause, resume, limit +600|-300|3600|none, focus 3|3:1|off, skip 3, unskip 3, lanes 2,
//! and (from the stitch phase) critical {"w", "h", "rects": [[x, y, w, h], ...]}.

use super::{Ctx, Outcome};
use crate::results::{write_result, ResultInput};
use crate::rundir::Phase;
use anyhow::{bail, Context, Result};
use fo_core::blocks::partition::machine_weights;
use fo_core::blocks::{
    block_config, block_from_json, block_json, block_plan_of, deadlock_of, run_engine, split_from_json, unstitchable,
    with_bot_links, with_local_sinks, with_sushi_loops, BlockPlan, EngineCommand, EngineEvent, EngineSetup, Job, Split,
};
use fo_core::config::RunConfiguration;
use fo_core::data::game_constants::game;
use fo_core::data::loader::fluid_void;
use fo_core::data::RootData;
use fo_core::geom::Rect;
use fo_core::power::harness::has_overflow_valve;
use fo_core::search::{port_manifest, SearchEvent, TrialResult, ATTEMPTS_HEADER};
use fo_core::util::fmt::fixed;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The split as the blocks are searched with it (local sinks and robot links added), and the block plans.
pub fn split_and_plans(
    ctx: &Ctx,
    data: &RootData,
    config: &RunConfiguration,
    tuning: &fo_core::config::Tuning,
) -> Result<(Split, Vec<BlockPlan>)> {
    split_and_plans_in(&ctx.run, data, config, tuning)
}

/// [split_and_plans] of a run, outside a phase (the diagnostic tools).
pub fn split_and_plans_in(
    run: &crate::RunDir,
    data: &RootData,
    config: &RunConfiguration,
    tuning: &fo_core::config::Tuning,
) -> Result<(Split, Vec<BlockPlan>)> {
    let cfg = config.blocks.as_ref().context("the job has no blocks section")?;
    let text = std::fs::read_to_string(run.dir(Phase::Split).join("split.json"))
        .context("no split yet: run the split phase first")?;
    let split0 = split_from_json(&text)?;
    let valves = has_overflow_valve(data);
    let targets: HashSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let split = with_local_sinks(&split0, cfg.local_sinks, &targets, &|f: &str| valves && fluid_void(f).is_some());
    let split = with_sushi_loops(&with_bot_links(&split, cfg.bot_links));
    let bps: Vec<BlockPlan> =
        (0..split.blocks.len()).map(|b| block_plan_of(&split.plan, &split, b, tuning, cfg.shared_outputs)).collect();
    Ok((split, bps))
}

/// A block's templates, or why working them out failed.
type Templates = Result<Vec<TrialResult>, String>;

pub fn block_file(run_blocks: &Path, b: usize) -> PathBuf {
    run_blocks.join(format!("block_{}.json", b + 1))
}

/// Every layout block [b] has saved (none: not searched yet).
pub fn load_block(run_blocks: &Path, b: usize) -> Result<Vec<TrialResult>> {
    match std::fs::read_to_string(block_file(run_blocks, b)) {
        Ok(t) => block_from_json(&t).with_context(|| format!("block_{}.json", b + 1)),
        Err(_) => Ok(vec![]),
    }
}

fn job_label(j: &Job) -> String {
    if j.variant == 0 {
        format!("b{}", j.block + 1)
    } else {
        format!("b{}x{}", j.block + 1, fixed(j.factor, 2))
    }
}

/// "critical {...}" from the stitch phase: the factory's size and every block's box in it.
fn parse_critical(text: &str) -> Option<EngineCommand> {
    let rest = text.trim().strip_prefix("critical")?.trim();
    let v: Value = serde_json::from_str(rest).ok()?;
    let rects = v["rects"]
        .as_array()?
        .iter()
        .map(|r| {
            let a = r.as_array()?;
            let n = |i: usize| a.get(i).and_then(|x| x.as_i64()).map(|x| x as i32);
            Some(Rect::new(n(0)?, n(1)?, n(2)?, n(3)?))
        })
        .collect::<Option<Vec<_>>>()?;
    Some(EngineCommand::Critical { rects, w: v["w"].as_i64()? as i32, h: v["h"].as_i64()? as i32 })
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    let Some(cfg) = config.blocks.clone() else { bail!("the job has no blocks section") };
    let (split, bps) = split_and_plans(ctx, &data, &config, &tuning)?;
    let plan = &split.plan;
    let n = bps.len();
    let dir = ctx.run.dir(Phase::Blocks);
    std::fs::create_dir_all(&dir)?;
    for bp in &bps {
        let d = dir.join(format!("block_{}", bp.index + 1));
        std::fs::create_dir_all(&d)?;
        bp.plan.write(&d.join("plan.json"))?;
    }

    // Saved layouts to continue from; one that cannot be stitched (an older version's) is left out, its slot empty
    // so the others keep their shape variants.
    let loaded: Vec<Vec<Option<TrialResult>>> = (0..n)
        .map(|b| -> Result<Vec<Option<TrialResult>>> {
            if ctx.opts.fresh {
                return Ok(vec![]);
            }
            Ok(load_block(&dir, b)?
                .into_iter()
                .enumerate()
                .map(|(i, r)| {
                    let why = unstitchable(&bps[b], &r).or_else(|| deadlock_of(&data, &config, &bps[b].plan, &r));
                    match why {
                        None => Some(r),
                        Some(why) => {
                            ctx.say(&format!(
                                "block {}: saved layout {} ({} x {}) dropped: {why}",
                                b + 1,
                                i + 1,
                                r.w,
                                r.h
                            ));
                            None
                        }
                    }
                })
                .collect())
        })
        .collect::<Result<_>>()?;
    for (b, l) in loaded.iter().enumerate() {
        if let Some(Some(first)) = l.first() {
            ctx.say(&format!(
                "block {}: {} x {}, saved ({} layout(s)); refining it",
                b + 1,
                first.w,
                first.h,
                l.iter().filter(|x| x.is_some()).count()
            ));
        }
    }
    let tier = game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
    let weights = machine_weights(plan, &cfg, tier.throughput);
    let weight_of = |ms: &[usize]| fo_core::util::ksum(ms.iter().map(|&m| weights[m]));
    let block_size = fo_core::blocks::partition::BlockSize::of(plan, &weights, &cfg);
    for bp in &bps {
        let b = bp.index;
        ctx.say(&format!(
            "block {}: {} machines (weight {} of {}), {} ports",
            b + 1,
            bp.global_ids.len(),
            fixed(weight_of(&split.blocks[b]), 1),
            fixed(block_size.target, 1),
            bp.plan.ports.len()
        ));
    }
    // The rotation: every block, then each block at its aspect times each of blocks.shape_variants (so the floorplan
    // can pick shapes that pack together).
    let mut jobs: Vec<Job> = bps.iter().map(|bp| Job { block: bp.index, variant: 0, factor: 1.0 }).collect();
    for bp in &bps {
        for (i, &f) in cfg.shape_variants.iter().enumerate() {
            jobs.push(Job { block: bp.index, variant: i + 1, factor: f });
        }
    }
    let base_aspect = |b: usize| match loaded[b].first() {
        Some(Some(r)) => r.w as f64 / r.h as f64,
        _ => {
            let bx = split.geometry.boxes[b];
            bx.w as f64 / bx.h as f64
        }
    };
    let initial: Vec<Option<Arc<TrialResult>>> =
        jobs.iter().map(|j| loaded[j.block].get(j.variant).cloned().flatten().map(Arc::new)).collect();
    let configs: Vec<RunConfiguration> = jobs
        .iter()
        .zip(&initial)
        .map(|(j, init)| {
            let aspect = init.as_ref().map_or(base_aspect(j.block) * j.factor, |r| r.w as f64 / r.h as f64);
            block_config(&config, 1e7, aspect, None)
        })
        .collect();
    // Ready-made layouts for simple blocks, offered next to whatever the search finds. (Blocks in parallel, as many
    // as there are threads: a wide column's header search takes a second or two, a large block's more.)
    let found: Vec<Mutex<Option<Templates>>> = bps.iter().map(|_| Mutex::new(None)).collect();
    if cfg.templates {
        let next = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..(ctx.threads(&config).max(1) as usize).min(bps.len()) {
                s.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(bp) = bps.get(i) else { break };
                    let bc = block_config(&config, 1e7, base_aspect(bp.index), None);
                    *found[i].lock().unwrap() = Some(super::templates::layouts(&data, &bc, &bp.plan));
                });
            }
        });
    }
    let extras: Vec<Vec<Arc<TrialResult>>> = bps
        .iter()
        .zip(found)
        .map(|(bp, f)| {
            let Some(r) = f.into_inner().unwrap() else { return vec![] };
            match r {
                Ok(ts) => {
                    if !ts.is_empty() {
                        let sizes: Vec<String> = ts.iter().map(|t| format!("{} x {}", t.w, t.h)).collect();
                        ctx.say(&format!(
                            "block {}: template {} ({})",
                            bp.index + 1,
                            sizes.join(", "),
                            ts[0].notes.first().cloned().unwrap_or_default()
                        ));
                    }
                    ts.into_iter().map(Arc::new).collect()
                }
                Err(e) => {
                    ctx.say(&format!("block {}: template failed with {e}", bp.index + 1));
                    vec![]
                }
            }
        })
        .collect();
    // Blocks get the budget's block_time_share (less reshape and merge time), unless the phase has a limit of its own.
    let later = (if cfg.repack { cfg.repack_share } else { 0.0 }) + (if cfg.merge { cfg.merge_share } else { 0.0 });
    let limit_s = ctx.opts.limit_s.unwrap_or(config.search.time_budget_s * cfg.block_time_share * (1.0 - later));
    let limit = (!ctx.opts.until_stopped).then(|| Instant::now() + Duration::from_secs_f64(limit_s.max(0.0)));
    let threads = ctx.threads(&config);
    // search.stop_after (the first factory wanted) ends the search a refining time after every block has a layout,
    // whatever the budget; a phase started with a time limit or until stopped runs that long instead.
    let first_only = config.search.stop_after > 0 && ctx.opts.limit_s.is_none() && !ctx.opts.until_stopped;
    let refine_s = cfg.refine_s.unwrap_or(60.0);
    if first_only {
        ctx.say(&format!(
            "search.stop_after {}: the block search ends {} s after every block has a layout (blocks.refine_s), \
             not at the end of its {} s; leave stop_after out of the job, or start the phase with a time limit, to \
             search them all",
            config.search.stop_after,
            fixed(refine_s, 0),
            fixed(limit_s, 0)
        ));
    }
    ctx.say(&format!(
        "{} blocks, {} shape variant(s) each, {} threads; {}",
        n,
        cfg.shape_variants.len(),
        threads,
        if limit.is_some() {
            format!("searching for {} s", fixed(limit_s, 0))
        } else {
            "searching until stopped".into()
        }
    ));

    // Each search's lines and trials to its folder (blocks/block_<n>[/shape_<v>]/log.txt, attempts.tsv).
    let job_dir = |j: &Job| {
        let d = dir.join(format!("block_{}", j.block + 1));
        if j.variant > 0 {
            d.join(format!("shape_{}", j.variant))
        } else {
            d
        }
    };
    let files: Vec<Mutex<(Option<std::fs::File>, Option<std::fs::File>)>> = jobs
        .iter()
        .map(|j| {
            let d = job_dir(j);
            let _ = std::fs::create_dir_all(&d);
            let open = |f: &str| OpenOptions::new().create(true).append(true).open(d.join(f)).ok();
            let attempts = d.join("attempts.tsv");
            if !attempts.exists() {
                let _ = std::fs::write(&attempts, format!("{ATTEMPTS_HEADER}\n"));
            }
            Mutex::new((open("log.txt"), open("attempts.tsv")))
        })
        .collect();
    let job_index = |job: &Job| jobs.iter().position(|j| j == job).unwrap_or(0);
    let save_lock = Mutex::new(());
    let observer = |ev: EngineEvent<'_>| match ev {
        EngineEvent::Say(line) => ctx.say(line),
        EngineEvent::Command { id, applied, message } => ctx.answer(id, applied, message),
        EngineEvent::Status(s) => ctx.log.emit("status", json!({ "status": s })),
        EngineEvent::Better { block, layouts } => {
            let Some(r) = layouts.first() else { return };
            // (A panic elsewhere while saving must not stop every later save.)
            let _g = save_lock.lock().unwrap_or_else(|p| p.into_inner());
            match block_json(layouts) {
                Ok(text) => {
                    if let Err(e) = std::fs::write(block_file(&dir, block), text) {
                        ctx.say(&format!("block {}: saving failed: {e}", block + 1));
                    }
                }
                Err(e) => ctx.say(&format!("block {}: saving failed: {e:#}", block + 1)),
            }
            if let Some(l) = &r.layout {
                let rdir = dir.join(format!("block_{}", block + 1)).join("result");
                let input = ResultInput {
                    layout: l,
                    sources: &r.sources,
                    outputs: &r.outputs,
                    ports: port_manifest(r),
                    blocks: None,
                    notes: &r.notes,
                    errors: &r.errors,
                    title: format!("block {}: {}x{} score {} seed {}", block + 1, r.w, r.h, fixed(r.score, 1), r.seed),
                    score: r.score,
                };
                match write_result(&rdir, &data, &config, &bps[block].plan, &input) {
                    Ok(_) => ctx.log.emit(
                        "layout",
                        json!({ "what": format!("block {}", block + 1), "block": block + 1,
                                "file": format!("blocks/block_{}/result/layout.json", block + 1), "w": r.w, "h": r.h }),
                    ),
                    Err(e) => ctx.say(&format!("block {}: writing its files failed: {e:#}", block + 1)),
                }
            }
        }
        EngineEvent::Search { job, event } => {
            let j = job_index(job);
            match event {
                SearchEvent::Say(line) => {
                    if let Some(f) = files[j].lock().unwrap_or_else(|p| p.into_inner()).0.as_mut() {
                        let _ = writeln!(f, "{line}");
                    }
                    ctx.log.emit("say", json!({ "text": line, "job": job_label(job) }));
                }
                SearchEvent::Trial { row, .. } => {
                    if let Some(f) = files[j].lock().unwrap_or_else(|p| p.into_inner()).1.as_mut() {
                        let _ = writeln!(f, "{row}");
                    }
                    let cells: Vec<&str> = row.split('\t').collect();
                    let fields: serde_json::Map<String, Value> =
                        ATTEMPTS_HEADER.split('\t').zip(cells).map(|(k, v)| (k.to_string(), json!(v))).collect();
                    ctx.log.emit("trial", json!({ "job": job_label(job), "row": fields }));
                }
                SearchEvent::Improvement { .. } | SearchEvent::Stage { .. } => {}
            }
        }
    };
    let commands = || {
        ctx.poll()
            .into_iter()
            .filter_map(|c| match EngineCommand::parse(&c.text).or_else(|| parse_critical(&c.text)) {
                Some(cmd) => Some((c.id, cmd)),
                None => {
                    ctx.answer(
                        &c.id,
                        false,
                        &format!(
                            "unknown command \"{}\" (stop, stop now, pause, resume, limit +600|-300|3600|none, focus 3|3:1|off, skip 3, unskip 3, lanes 2)",
                            c.text
                        ),
                    );
                    None
                }
            })
            .collect()
    };
    let outcome = run_engine(
        EngineSetup {
            data: &data,
            tuning: &tuning,
            bps: &bps,
            jobs: jobs.clone(),
            configs,
            initial,
            weights: split.blocks.iter().map(|ms| weight_of(ms)).collect(),
            threads,
            lanes: cfg.lanes.map_or((threads / 2).max(1) as usize, |l| l.max(1) as usize),
            seeds: config.search.seeds_per_size,
            park_after: cfg.park_after,
            variant_cap_s: cfg.shape_variant_s,
            limit,
            extras,
            extra_share: cfg.template_share,
            first_only,
            refine: Duration::from_secs_f64(refine_s),
            untimed_endgame: false,
        },
        &commands,
        &observer,
    );
    let sizes: Vec<String> = outcome
        .layouts
        .iter()
        .enumerate()
        .map(|(b, ls)| match ls.first() {
            Some(r) => format!("{}: {} x {}", b + 1, r.w, r.h),
            None => format!("{}: none", b + 1),
        })
        .collect();
    // Every block's size when there are a few; else how many have a layout and their tiles (blocks/block_N.json has
    // each one).
    let have: Vec<(i32, i32)> = outcome.layouts.iter().filter_map(|ls| ls.first().map(|r| (r.w, r.h))).collect();
    let summary = if sizes.len() <= 6 {
        format!("blocks {}", sizes.join(", "))
    } else {
        format!(
            "{} of {} blocks have a layout, {} tiles in all",
            have.len(),
            sizes.len(),
            have.iter().map(|(w, h)| (w * h) as i64).sum::<i64>()
        )
    };
    if !outcome.gave_up.is_empty() {
        let names: Vec<String> = outcome.gave_up.iter().map(|b| (b + 1).to_string()).collect();
        return Ok(Outcome::failed(format!("no layout at any size for block(s) {}; {summary}", names.join(", "))));
    }
    if outcome.layouts.iter().any(|l| l.is_empty()) {
        return Ok(Outcome::stopped(format!("stopped before every block had a layout; {summary}")));
    }
    Ok(if outcome.stopped { Outcome::stopped(summary) } else { Outcome::done(summary) })
}
