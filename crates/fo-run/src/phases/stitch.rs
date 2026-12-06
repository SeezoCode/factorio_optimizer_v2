//! The stitch phase, on command only (the user's fix: the Kotlin version stitched previews by itself while blocks
//! were searched, and those stitches were where its bugs were): the blocks' layouts as saved now are floorplanned and
//! routed together (blocks::assemble_factory), compacted until the phase's time is up, and the smallest valid factory
//! is kept in stitch/result. It may run while the blocks phase runs; it then tells the block search which blocks set
//! the factory's size, so those get more search time.
//!
//! A factory that routed but is not valid goes to stitch/last (with its errors, for the UI); with no valid factory yet
//! it floorplans afresh up to three times (Factory.kt). Each new start begins from the last valid factory's floorplan.
//! Reshaped layouts (the reshape phase) are shapes the floorplan may pick, next to the block search's own.

use super::{Ctx, Outcome, PhaseOptions};
use crate::results::{write_result, ResultInput};
use crate::rundir::{hash_file, Phase, RunDir};
use anyhow::{bail, Context, Result};
use fo_core::blocks::{assemble_factory, factory_manifest, unstitchable, AssembleContext, BlockPlan, Factory, FpState};
use fo_core::config::RunConfiguration;
use fo_core::search::TrialResult;
use fo_core::util::fmt::fixed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long the stitch compacts, and why: the phase's own limit, or until stopped (and while it finds smaller
/// factories), or blocks.compact_s; by default the budget's share for stitching (1 - blocks.block_time_share) and what
/// the block search left of its own share (it ended early: done, stopped, or its limit lowered from the page), so that
/// the two together take search.time_budget_s; at least half a minute. While the block search runs, only the share.
/// The queue's hard limit for the stitch is reckoned from this too.
pub fn compact_time(run: &RunDir, config: &RunConfiguration, opts: &PhaseOptions) -> (f64, String) {
    if opts.until_stopped {
        return (1e7, "until stopped, or until it stops finding smaller factories".into());
    }
    if let Some(s) = opts.limit_s {
        return (s, "its time limit".into());
    }
    let Some(cfg) = config.blocks.as_ref() else { return (30.0, "no blocks section".into()) };
    if let Some(s) = cfg.compact_s {
        return (s, "blocks.compact_s".into());
    }
    let budget = config.search.time_budget_s;
    let share = budget * (1.0 - cfg.block_time_share);
    let later = (if cfg.repack { cfg.repack_share } else { 0.0 }) + (if cfg.merge { cfg.merge_share } else { 0.0 });
    let planned = budget * cfg.block_time_share * (1.0 - later);
    let spent = if run.running(Phase::Blocks).is_some() {
        None
    } else {
        run.manifest(Phase::Blocks).map(|m| (m.finished - m.started).max(0.0))
    };
    let unused = spent.map_or(0.0, |s| (planned - s).max(0.0));
    let secs = f64::max(30.0, share + unused);
    let why = if unused >= 1.0 {
        format!(
            "{} s of the {} s budget for stitching and the {} s the block search left of its {} s",
            fixed(share, 0),
            fixed(budget, 0),
            fixed(unused, 0),
            fixed(planned, 0)
        )
    } else {
        format!("the {} s budget's share for stitching", fixed(budget, 0))
    };
    (secs, why)
}

/// The best factory so far: its size, and the floorplan it came from (where the next stitch starts).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Best {
    pub w: i32,
    pub h: i32,
    pub state: FpState,
}

/// Every layout each block has: the block search's (blocks/block_<n>.json) and then the reshape phase's
/// (reshape/block_<n>.json, when they were made from the current split). Each block needs one.
pub(super) fn load_variants(ctx: &Ctx, bps: &[BlockPlan]) -> Result<Vec<Vec<Arc<TrialResult>>>> {
    let blocks_dir = ctx.run.dir(Phase::Blocks);
    let reshape_dir = ctx.run.dir(Phase::Reshape);
    let split_hash = hash_file(&ctx.run.dir(Phase::Split).join("split.json"));
    let reshaped_here =
        split_hash.is_some() && std::fs::read_to_string(reshape_dir.join("split.sha")).ok() == split_hash;
    let mut variants: Vec<Vec<Arc<TrialResult>>> = vec![];
    for (b, bp) in bps.iter().enumerate() {
        let mut ls = super::blocks::load_block(&blocks_dir, b)?;
        if ls.is_empty() {
            bail!("block {} has no layout yet: the blocks phase has to find one first", b + 1);
        }
        let n0 = ls.len();
        if reshaped_here {
            for r in super::blocks::load_block(&reshape_dir, b)? {
                match unstitchable(bp, &r) {
                    None => ls.push(r),
                    Some(why) => ctx.say(&format!("block {}: reshaped layout {} x {} left out: {why}", b + 1, r.w, r.h)),
                }
            }
        }
        let shapes = |rs: &[TrialResult]| rs.iter().map(|r| format!("{} x {}", r.w, r.h)).collect::<Vec<_>>().join(", ");
        let mut line = format!("block {}: {} x {}", b + 1, ls[0].w, ls[0].h);
        if n0 > 1 {
            line += &format!("; shapes {}", shapes(&ls[1..n0]));
        }
        if ls.len() > n0 {
            line += &format!("; reshaped {}", shapes(&ls[n0..]));
        }
        ctx.say(&line);
        variants.push(ls.into_iter().map(Arc::new).collect());
    }
    Ok(variants)
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    if config.blocks.is_none() {
        bail!("the job has no blocks section")
    }
    let (split, bps) = super::blocks::split_and_plans(ctx, &data, &config, &tuning)?;
    let variants = load_variants(ctx, &bps)?;
    let dir = ctx.run.dir(Phase::Stitch);
    std::fs::create_dir_all(&dir)?;
    let best_file = dir.join("best.json");
    // (fresh: from the split's floorplan, and any size counts as the first.)
    let saved: Option<Best> = if ctx.opts.fresh {
        None
    } else {
        std::fs::read_to_string(&best_file).ok().and_then(|t| serde_json::from_str(&t).ok())
    };
    let start = saved
        .as_ref()
        .map(|b| b.state.clone())
        .filter(|s| s.plus.len() == bps.len())
        .or_else(|| split.geometry.state.clone());
    let (secs, why) = compact_time(&ctx.run, &config, &ctx.opts);
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    ctx.say(&format!(
        "stitching {} blocks, compacting {}{}",
        bps.len(),
        if ctx.opts.until_stopped { why } else { format!("for {} s ({why})", fixed(secs, 0)) },
        saved.as_ref().map_or(String::new(), |b| format!("; the best so far is {} x {}", b.w, b.h))
    ));

    let best: Mutex<Option<Best>> = Mutex::new(saved);
    let kept = Mutex::new(0usize);
    // The smallest valid factory is kept: written to stitch/result, its floorplan saved, the block search told.
    let consider = |f: &Factory, st: &FpState, what: &str| -> bool {
        let mut b = best.lock().unwrap();
        if !f.success() {
            ctx.say(&format!("{what}: {} x {}, not valid ({} errors)", f.layout.w, f.layout.h, f.errors.len()));
            let _ = write_factory(ctx, &dir.join("last"), &data, &config, &split.plan, f, what);
            return false;
        }
        if let Some(cur) = b.as_ref() {
            if f.layout.w * f.layout.h >= cur.w * cur.h {
                ctx.say(&format!("{what}: {} x {} is not smaller than {} x {}", f.layout.w, f.layout.h, cur.w, cur.h));
                return false;
            }
        }
        if let Err(e) = write_factory(ctx, &dir.join("result"), &data, &config, &split.plan, f, what) {
            ctx.say(&format!("{what}: writing the factory failed: {e:#}"));
            return false;
        }
        let nb = Best { w: f.layout.w, h: f.layout.h, state: st.clone() };
        let _ = std::fs::write(&best_file, serde_json::to_string(&nb).unwrap_or_default());
        *b = Some(nb);
        *kept.lock().unwrap() += 1;
        ctx.say(&format!("{what}: {} x {} ({} tiles), saved", f.layout.w, f.layout.h, f.layout.w * f.layout.h));
        // The block search, if it runs, gives the blocks that set this size more time.
        if ctx.run.running(Phase::Blocks).is_some() {
            let rects: Vec<[i32; 4]> = f.block_rects.iter().map(|r| [r.x, r.y, r.w, r.h]).collect();
            let text = format!("critical {}", json!({ "w": f.layout.w, "h": f.layout.h, "rects": rects }));
            let _ = crate::commands::send(&ctx.run.root, Phase::Blocks.name(), &text);
        }
        true
    };

    let done = AtomicBool::new(false);
    let say = |l: &str| ctx.say(l);
    let first = std::thread::scope(|s| {
        s.spawn(|| {
            ctx.serve_stop_only(&done, &|| {}, "compaction ends after the routing under way; the best factory is kept")
        });
        let assemble = |cfg_seed: &fo_core::config::RunConfiguration, start: Option<&FpState>| {
            let actx = AssembleContext {
                data: &data,
                config: cfg_seed,
                tuning: &tuning,
                plan: &split.plan,
                split: &split,
                bps: &bps,
                say: &say,
                debug: None,
                stop: Some(&ctx.stop),
                untimed_endgame: false,
                trace: None,
            };
            let on_better = |f: &Factory, st: &FpState| {
                consider(f, st, "factory (compacting)");
            };
            assemble_factory(&actx, &variants, start, "factory", deadline, &on_better, None)
        };
        let mut first = assemble(&config, start.as_ref());
        // Routed but not valid, and nothing valid yet: floorplan afresh, at most three times.
        let mut retry = 0i64;
        while first.as_ref().is_none_or(|(f, _)| !f.success())
            && best.lock().unwrap().is_none()
            && retry < 3
            && !ctx.stopped()
        {
            if let Some((f, st)) = &first {
                consider(f, st, "factory");
            }
            retry += 1;
            ctx.say(&format!("factory: no valid factory from that floorplan; floorplanning afresh ({retry} of 3)"));
            let mut c = config.clone();
            c.search.seed += 7919 * retry;
            first = assemble(&c, None);
        }
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        first
    });
    match &first {
        Some((f, st)) => {
            consider(f, st, "factory");
        }
        None => ctx.say("factory: no factory routed"),
    }
    let b = best.lock().unwrap().clone();
    let summary = match (&b, *kept.lock().unwrap()) {
        (Some(b), 0) => format!("no smaller factory than {} x {}", b.w, b.h),
        (Some(b), _) => format!("factory {} x {} ({} tiles)", b.w, b.h, b.w * b.h),
        (None, _) => match &first {
            Some((f, _)) => format!(
                "no valid factory: {} x {} with {} errors (stitch/last)",
                f.layout.w,
                f.layout.h,
                f.errors.len()
            ),
            None => "no factory routed".to_string(),
        },
    };
    Ok(if b.is_none() {
        Outcome::failed(summary)
    } else if ctx.stopped() {
        Outcome::stopped(summary)
    } else {
        Outcome::done(summary)
    })
}

pub(super) fn write_factory(
    ctx: &Ctx,
    dir: &std::path::Path,
    data: &fo_core::data::RootData,
    config: &fo_core::config::RunConfiguration,
    plan: &fo_core::plan::ProductionPlan,
    f: &Factory,
    what: &str,
) -> Result<()> {
    let input = ResultInput {
        layout: &f.layout,
        sources: &f.sources,
        outputs: &f.outputs,
        ports: factory_manifest(f),
        blocks: Some((&f.block_rects, &f.block_rot)),
        notes: &f.notes,
        errors: &f.errors,
        title: format!(
            "factory {}x{} score {}{}",
            f.layout.w,
            f.layout.h,
            fixed(f.score, 1),
            if f.success() { String::new() } else { format!(", {} errors", f.errors.len()) }
        ),
        score: f.score,
    };
    write_result(dir, data, config, plan, &input).context("the factory's files")?;
    let rel = dir.strip_prefix(&ctx.run.root).unwrap_or(dir).join("layout.json");
    ctx.log.emit(
        "layout",
        json!({ "what": what, "file": rel.to_string_lossy(), "w": f.layout.w, "h": f.layout.h, "valid": f.success() }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rundir::Manifest;

    #[test]
    fn the_stitch_gets_what_the_block_search_left_of_the_budget() {
        let parent = std::env::temp_dir().join(format!("fo_stitch_time_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&parent);
        let job = serde_json::json!({
            "targets": [{ "name": "automation-science-pack", "amount": 1 }],
            "search": { "time_budget_s": 1800 },
            "blocks": { "max_machines": 20 },
        });
        let run = RunDir::create(&parent, "r", &job.to_string(), None).unwrap();
        let config = run.config().unwrap();
        let time = |o: &PhaseOptions| compact_time(&run, &config, o);
        let none = PhaseOptions::default();
        // No block search yet: its share only, a tenth of the budget.
        assert!((time(&none).0 - 180.0).abs() < 1e-6);
        // The block search ended after 592 of its 1620 s (its limit lowered from the page): the stitch gets the rest.
        let m = |secs: f64| Manifest {
            phase: Phase::Blocks,
            state: "done".into(),
            started: 1000.0,
            finished: 1000.0 + secs,
            inputs: Default::default(),
            summary: String::new(),
        };
        run.write_manifest(&m(592.0)).unwrap();
        let (secs, why) = time(&none);
        assert!((secs - (1800.0 - 592.0)).abs() < 1e-6, "{secs}");
        assert!(why.contains("1028 s the block search left"), "{why}");
        // A block search that took its whole share, or longer: the share.
        run.write_manifest(&m(2000.0)).unwrap();
        assert!((time(&none).0 - 180.0).abs() < 1e-6);
        // While the block search runs (this process claims it): the share, whatever an old manifest says.
        run.write_manifest(&m(10.0)).unwrap();
        run.claim(Phase::Blocks).unwrap();
        assert!((time(&none).0 - 180.0).abs() < 1e-6);
        run.release(Phase::Blocks);
        // The phase's own limit, or until stopped, comes first.
        assert_eq!(time(&PhaseOptions { limit_s: Some(42.0), ..Default::default() }).0, 42.0);
        assert!(time(&PhaseOptions { until_stopped: true, ..Default::default() }).0 > 1e6);
        let _ = std::fs::remove_dir_all(&parent);
    }
}
