//! The stitch phase, on command only (the user's fix: the Kotlin version stitched previews by itself while blocks
//! were searched, and those stitches were where its bugs were): the blocks' layouts as saved now are floorplanned and
//! routed together (blocks::assemble_factory), compacted until the phase's time is up, and the smallest valid factory
//! is kept in stitch/result. It may run while the blocks phase runs; it then tells the block search which blocks set
//! the factory's size, so those get more search time.
//!
//! A factory that routed but is not valid goes to stitch/last (with its errors, for the UI); with no valid factory yet
//! it floorplans afresh up to three times (Factory.kt). Each new start begins from the last valid factory's floorplan.

use super::{Ctx, Outcome};
use crate::results::{write_result, ResultInput};
use crate::rundir::Phase;
use anyhow::{bail, Context, Result};
use fo_core::blocks::{assemble_factory, factory_manifest, AssembleContext, Factory, FpState};
use fo_core::search::TrialResult;
use fo_core::util::fmt::fixed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The best factory so far: its size, and the floorplan it came from (where the next stitch starts).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Best {
    w: i32,
    h: i32,
    state: FpState,
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (config, tuning, data, _) = ctx.setting()?;
    let Some(cfg) = config.blocks.clone() else { bail!("the job has no blocks section") };
    let (split, bps) = super::blocks::split_and_plans(ctx, &data, &config, &tuning)?;
    let blocks_dir = ctx.run.dir(Phase::Blocks);
    let mut variants: Vec<Vec<Arc<TrialResult>>> = vec![];
    for b in 0..bps.len() {
        let ls = super::blocks::load_block(&blocks_dir, b)?;
        if ls.is_empty() {
            bail!("block {} has no layout yet: the blocks phase has to find one first", b + 1);
        }
        let more = if ls.len() > 1 {
            format!("; shapes {}", ls[1..].iter().map(|r| format!("{} x {}", r.w, r.h)).collect::<Vec<_>>().join(", "))
        } else {
            String::new()
        };
        ctx.say(&format!("block {}: {} x {}{more}", b + 1, ls[0].w, ls[0].h));
        variants.push(ls.into_iter().map(Arc::new).collect());
    }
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
    let secs = ctx
        .opts
        .limit_s
        .or(cfg.compact_s)
        .unwrap_or_else(|| f64::max(30.0, config.search.time_budget_s * (1.0 - cfg.block_time_share)));
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    ctx.say(&format!(
        "stitching {} blocks, compacting for {} s{}",
        bps.len(),
        fixed(secs, 0),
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

fn write_factory(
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
