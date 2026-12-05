//! The merge phase (blocks.merge; step 4 of Factory.kt runFactory): two neighbouring blocks of the stitched factory
//! become one, searched from their two placements as they lie side by side; belts between them disappear and the
//! search may pack them tighter than the corridor between two boxes. A full compaction takes minutes, so each merge is
//! judged after a short one (two minutes at most) against the factory as it stands after the same short one; merges
//! that win are kept and built on. Once no pair is left or the time for merging is up, the merged factory is compacted
//! fully. Any factory smaller than the stitched one goes to merge/result, and emit takes the smaller of the two.
//!
//! Most promising pairs first: links between the two (belts that disappear), recipes both have (two smelting columns
//! make one), and light merges (quicker to search, likelier to route). A merged block weighs at most
//! blocks.merge_max_machines machines (size_by machines; twice max_machines when unset) or 2.5 times the target
//! weight.
//!
//! Stopped, it keeps the merges made (merge/state.json, merge/blocks/) and the next start continues from them, unless
//! the stitch has a new best since or it is started fresh. Commands: stop.

use super::block_search::{search_block, BlockSearch, Current};
use super::stitch::{load_variants, write_factory, Best};
use super::{Ctx, Outcome};
use crate::rundir::{hash_file, Phase};
use anyhow::{bail, Context, Result};
use fo_core::blocks::partition::machine_weights;
use fo_core::blocks::{
    assemble_factory, block_config, block_from_json, block_json, block_plan_of, merge_blocks, neighbour_pairs,
    state_without, turned, AssembleContext, BlockPlan, BlockSize, Factory, FpState, Split,
};
use fo_core::data::game_constants::game;
use fo_core::place::placement::{PlacedMachine, Placement};
use fo_core::search::TrialResult;
use fo_core::util::fmt::fixed;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A short compaction's seconds: how each merge is judged.
const QUICK_S: f64 = 120.0;

/// What merging has done so far, to continue from.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Saved {
    /// The stitched factory merging started from (the hash of stitch/best.json); a new one starts merging afresh.
    stitch: String,
    /// The merges kept, in order: the two blocks (their indices then) and their turns in the factory then.
    steps: Vec<[i32; 4]>,
    /// Every pair tried, as the machines of both.
    tried: Vec<Vec<usize>>,
    /// The merged factory's floorplan after the last merge kept, and whether it was compacted fully since.
    cur: Option<FpState>,
    compacted: bool,
}

/// [split] with the link sides of blocks [l] and [r] turned as the blocks lie in the factory ([rl], [rr] quarter turns),
/// and the two made one.
fn merged_split(split: &Split, l: usize, r: usize, rl: i32, rr: i32) -> Split {
    let mut turned_split = split.clone();
    let turn = |side: Option<fo_core::geom::Dir>, b: i32| match side {
        Some(d) if b == l as i32 => Some(turned(d, rl)),
        Some(d) if b == r as i32 => Some(turned(d, rr)),
        s => s,
    };
    for lk in turned_split.links.iter_mut() {
        lk.from_side = turn(lk.from_side, lk.from);
        lk.to_side = turn(lk.to_side, lk.to);
    }
    merge_blocks(&turned_split, l, r)
}

fn save_json<T: Serialize>(p: &Path, v: &T) -> Result<()> {
    std::fs::write(p, serde_json::to_string_pretty(v)?)?;
    Ok(())
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (mut config, tuning, data, _) = ctx.setting()?;
    let Some(cfg) = config.blocks.clone() else { bail!("the job has no blocks section") };
    config.search.threads = ctx.threads(&config);
    let (split0, bps0) = super::blocks::split_and_plans(ctx, &data, &config, &tuning)?;
    let plan = split0.plan.clone();
    let variants0 = load_variants(ctx, &bps0)?;
    let stitch_file = ctx.run.dir(Phase::Stitch).join("best.json");
    let stitch_best: Best = serde_json::from_str(
        &std::fs::read_to_string(&stitch_file).context("no stitched factory yet: run the stitch phase first")?,
    )?;
    let stitch_hash = hash_file(&stitch_file).unwrap_or_default();
    let stitch_area = stitch_best.w * stitch_best.h;
    let dir = ctx.run.dir(Phase::Merge);
    std::fs::create_dir_all(&dir)?;
    let state_file = dir.join("state.json");
    let blocks_dir = dir.join("blocks");

    // Continue from the merges made before (same stitched factory, not fresh), else start afresh.
    let saved: Option<Saved> = std::fs::read_to_string(&state_file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .filter(|s| !ctx.opts.fresh && s.stitch == stitch_hash);
    let mut split = split0.clone();
    let mut bps = bps0.clone();
    let mut variants = variants0.clone();
    let mut st = Saved { stitch: stitch_hash.clone(), ..Saved::default() };
    let mut start_state = stitch_best.state.clone();
    let mut resumed = false;
    if let Some(s) = saved.clone() {
        let mut sp = split0.clone();
        for &[l, r, rl, rr] in &s.steps {
            sp = merged_split(&sp, l as usize, r as usize, rl, rr);
        }
        let vs: Option<Vec<Vec<Arc<TrialResult>>>> = if s.steps.is_empty() {
            Some(variants0.clone())
        } else {
            (0..sp.blocks.len())
                .map(|b| {
                    let t = std::fs::read_to_string(blocks_dir.join(format!("block_{}.json", b + 1))).ok()?;
                    let ls = block_from_json(&t).ok()?;
                    (!ls.is_empty()).then(|| ls.into_iter().map(Arc::new).collect())
                })
                .collect()
        };
        match (vs, &s.cur) {
            (Some(vs), Some(cur)) if cur.plus.len() == sp.blocks.len() => {
                bps = (0..sp.blocks.len())
                    .map(|b| block_plan_of(&plan, &sp, b, &tuning, cfg.shared_outputs))
                    .collect();
                split = sp;
                variants = vs;
                start_state = cur.clone();
                st = s;
                resumed = true;
            }
            (_, None) if s.steps.is_empty() => {
                // Pairs tried and dropped before, nothing kept: those pairs are not tried again.
                st.tried = s.tried;
                resumed = true;
            }
            _ => ctx.say("merge: what was merged before cannot be read back; starting afresh"),
        }
    }
    if !resumed {
        // (Files of an earlier stitched factory's merging.)
        for e in std::fs::read_dir(&dir)?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name != "log.txt" && name != "running.json" {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
    }
    std::fs::create_dir_all(&blocks_dir)?;
    if resumed && !st.steps.is_empty() {
        ctx.say(&format!(
            "merge: continuing with {} merge(s) kept, {} pair(s) tried",
            st.steps.len(),
            st.tried.len()
        ));
    } else if resumed {
        ctx.say(&format!("merge: continuing; {} pair(s) tried before were dropped", st.tried.len()));
    }

    let tier = game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
    let weights = machine_weights(&plan, &cfg, tier.throughput);
    let weight_of = |ms: &[usize]| fo_core::util::ksum(ms.iter().map(|&m| weights[m]));
    let block_size = BlockSize::of(&plan, &weights, &cfg);
    let effort = |sp: &Split, b: usize| {
        weight_of(&sp.blocks[b]) + 0.5 * sp.links.iter().filter(|l| l.from == b as i32 || l.to == b as i32).count() as f64
    };
    let max_w = if cfg.size_by == "machines" {
        cfg.merge_max_machines.unwrap_or(2 * cfg.max_machines) as f64
    } else {
        2.5 * block_size.target
    };
    // Seconds per unit of effort the blocks got, so a merged block gets about what its two halves had, and more.
    let later = (if cfg.repack { cfg.repack_share } else { 0.0 }) + (if cfg.merge { cfg.merge_share } else { 0.0 });
    let per_effort = config.search.time_budget_s * cfg.block_time_share * (1.0 - later)
        / (0..split0.blocks.len()).map(|b| effort(&split0, b)).sum::<f64>().max(1.0);
    let budget = if ctx.opts.until_stopped {
        1e7
    } else {
        ctx.opts.limit_s.unwrap_or(config.search.time_budget_s * cfg.merge_share)
    };
    let deadline = Instant::now() + Duration::from_secs_f64(budget.max(0.0));
    let left = || deadline.saturating_duration_since(Instant::now()).as_secs_f64();
    // Time kept for the final full compaction (at most a third of the phase's).
    let reserve = (cfg.compact_s.unwrap_or(300.0) + 60.0).min(0.35 * budget);
    let squeeze = || {
        cfg.compact_s
            .unwrap_or_else(|| f64::max(30.0, left().min(config.search.time_budget_s * (1.0 - cfg.block_time_share))))
    };
    ctx.say(&format!(
        "merge: {} blocks, the stitched factory {} x {}; {}, {} s kept for the final compaction",
        split.blocks.len(),
        stitch_best.w,
        stitch_best.h,
        if ctx.opts.until_stopped { "merging until stopped".to_string() } else { format!("{} s", fixed(budget, 0)) },
        fixed(reserve, 0)
    ));

    // The smallest valid factory merging made, if smaller than the stitched one: merge/result and merge/best.json.
    let best_area: Mutex<i32> = Mutex::new(stitch_area);
    if let Some(b) = std::fs::read_to_string(dir.join("best.json"))
        .ok()
        .filter(|_| resumed)
        .and_then(|t| serde_json::from_str::<Best>(&t).ok())
    {
        *best_area.lock().unwrap() = (b.w * b.h).min(stitch_area);
    }
    let consider = |f: &Factory, state: &FpState, what: &str| {
        if !f.success() {
            return;
        }
        let mut b = best_area.lock().unwrap();
        let area = f.layout.w * f.layout.h;
        if area >= *b {
            return;
        }
        if let Err(e) = write_factory(ctx, &dir.join("result"), &data, &config, &plan, f, what) {
            ctx.say(&format!("{what}: writing the factory failed: {e:#}"));
            return;
        }
        let _ = save_json(&dir.join("best.json"), &Best { w: f.layout.w, h: f.layout.h, state: state.clone() });
        *b = area;
        ctx.say(&format!(
            "{what}: {} x {} ({area} tiles), smaller than the stitched {} x {}; saved",
            f.layout.w, f.layout.h, stitch_best.w, stitch_best.h
        ));
    };
    let say = |l: &str| ctx.say(l);
    let assemble = |sp: &Split,
                    bpl: &[BlockPlan],
                    vs: &[Vec<Arc<TrialResult>>],
                    start: &FpState,
                    what: &str,
                    secs: f64|
     -> Option<(Factory, FpState)> {
        let actx = AssembleContext {
            data: &data,
            config: &config,
            tuning: &tuning,
            plan: &plan,
            split: sp,
            bps: bpl,
            say: &say,
            debug: None,
            stop: Some(&ctx.stop),
            untimed_endgame: false,
            trace: None,
        };
        let on_better = |f: &Factory, s: &FpState| consider(f, s, &format!("{what} (compacting)"));
        let r = assemble_factory(
            &actx,
            vs,
            Some(start),
            what,
            Instant::now() + Duration::from_secs_f64(secs),
            &on_better,
            None,
        );
        if let Some((f, s)) = &r {
            consider(f, s, what);
        }
        r.filter(|(f, _)| f.success())
    };
    let save_state = |st: &Saved, vs: &[Vec<Arc<TrialResult>>]| -> Result<()> {
        if !st.steps.is_empty() {
            for (b, ls) in vs.iter().enumerate() {
                let ls: Vec<TrialResult> = ls.iter().map(|r| (**r).clone()).collect();
                std::fs::write(blocks_dir.join(format!("block_{}.json", b + 1)), block_json(&ls)?)?;
            }
        }
        save_json(&state_file, st)
    };

    let current = Current::default();
    let done = AtomicBool::new(false);
    let mut merges = 0usize;
    // What the page's Live panel shows: the step under way, the factory as it stands, the merges.
    let now = Mutex::new(String::from("the stitched factory, after a short compaction"));
    let standing: Mutex<(i32, i32, usize, usize)> = Mutex::new((stitch_best.w, stitch_best.h, st.steps.len(), st.tried.len()));
    let t0 = Instant::now();
    let status = || {
        let (w, h, kept, tried) = *standing.lock().unwrap();
        let best = *best_area.lock().unwrap();
        json!({
            "elapsed": t0.elapsed().as_secs_f64(),
            "left": if ctx.opts.until_stopped { -1.0 } else { left() },
            "what": *now.lock().unwrap(),
            "rows": [
                ["factory", format!("{w} x {h} at the short compaction (stitched {} x {})", stitch_best.w, stitch_best.h)],
                ["merges", format!("{kept} kept, {tried} pair(s) tried")],
                ["smallest", if best < stitch_area { format!("{best} tiles, in merge/result") } else { "the stitched factory".to_string() }],
            ],
        })
    };
    // (Empty, or why merging could not start.)
    let outcome = std::thread::scope(|s| -> Result<String> {
        s.spawn(|| {
            ctx.serve_stop_with_status(
                &done,
                &|| current.stop(),
                "the search or compaction under way ends; merges kept so far are saved",
                Some(&status),
            )
        });
        let r = (|| -> Result<String> {
            let mut cur = assemble(&split, &bps, &variants, &start_state, "merge reference", QUICK_S.min(squeeze()));
            match &cur {
                Some((f, _)) => {
                    standing.lock().unwrap().0 = f.layout.w;
                    standing.lock().unwrap().1 = f.layout.h;
                    ctx.say(&format!(
                    "merge: the factory is {} x {} after a short compaction; a merge must beat that at the same stage",
                    f.layout.w, f.layout.h
                ))
                }
                None => return Ok("no valid factory from the stitched floorplan to merge in".into()),
            }
            let mut tried: BTreeSet<Vec<usize>> = st.tried.iter().cloned().collect();
            while let Some((f, fs)) = cur.clone() {
                if ctx.stopped() || left() <= reserve + 180.0 {
                    break;
                }
                let boxes = &f.block_rects;
                let both = |a: usize, b: usize| {
                    let mut v: Vec<usize> = split.blocks[a].iter().chain(&split.blocks[b]).copied().collect();
                    v.sort();
                    v
                };
                let pairs: Vec<(usize, usize)> = neighbour_pairs(boxes, cfg.corridor * 3)
                    .into_iter()
                    .filter(|&(a, b)| weight_of(&both(a, b)) <= max_w + 1e-9 && !tried.contains(&both(a, b)))
                    .collect();
                if pairs.is_empty() {
                    ctx.say("merge: no more pairs to try");
                    break;
                }
                let recipes = |b: usize| -> BTreeSet<&str> {
                    split.blocks[b].iter().map(|&m| plan.machines[m].recipe.as_str()).collect()
                };
                let promise = |a: usize, b: usize| {
                    let between = split
                        .links
                        .iter()
                        .filter(|l| {
                            l.inner()
                                && ((l.from == a as i32 && l.to == b as i32) || (l.from == b as i32 && l.to == a as i32))
                        })
                        .count() as f64;
                    let shared = recipes(a).intersection(&recipes(b)).count() as f64;
                    2.0 * between + 3.0 * shared - weight_of(&both(a, b)) / block_size.target
                };
                // (The first of equally promising pairs.)
                let mut pick = pairs[0];
                for &p in &pairs[1..] {
                    if promise(p.0, p.1) > promise(pick.0, pick.1) {
                        pick = p;
                    }
                }
                let (l, r) = pick;
                tried.insert(both(l, r));
                st.tried = tried.iter().cloned().collect();
                standing.lock().unwrap().3 = st.tried.len();
                let (rl, rr) = (f.block_rot[l], f.block_rot[r]);
                let merged = merged_split(&split, l, r, rl, rr);
                let m = l.min(r);
                let bp = block_plan_of(&plan, &merged, m, &tuning, cfg.shared_outputs);
                // The two placements as they lie in the factory, in the box around both.
                let (ul, ur) = (boxes[l], boxes[r]);
                let (ux, uy) = (ul.x.min(ur.x), ul.y.min(ur.y));
                let uw = ul.x2().max(ur.x2()) - ux + 1;
                let uh = ul.y2().max(ur.y2()) - uy + 1;
                let local: HashMap<usize, i32> = bp.global_ids.iter().enumerate().map(|(i, &g)| (g, i as i32)).collect();
                let mut warm: Vec<PlacedMachine> = vec![];
                for b in [l, r] {
                    let Some(pl) = &f.block_layouts[b].placement else { continue };
                    for pm in &pl.machines {
                        let g = bps[b].global_ids[pm.id as usize];
                        warm.push(PlacedMachine {
                            id: local[&g],
                            x: pm.x + boxes[b].x - ux,
                            y: pm.y + boxes[b].y - uy,
                            ..*pm
                        });
                    }
                }
                warm.sort_by_key(|pm| pm.id);
                let secs = (1.5 * per_effort * (effort(&split, l) + effort(&split, r)))
                    .clamp(60.0, 3600.0)
                    .min(left() - reserve - 150.0);
                ctx.say(&format!(
                    "merge blocks {} and {} ({} machines) from {uw} x {uh}, {} s",
                    l + 1,
                    r + 1,
                    bp.global_ids.len(),
                    fixed(secs, 0)
                ));
                let mdir = dir.join(format!("{}_blocks_{}_{}", tried.len(), l + 1, r + 1));
                let bconfig = block_config(&config, secs, uw as f64 / uh as f64, Some((uw as f64 * uh as f64).sqrt().ceil() as i32));
                let what = format!("blocks {} and {} merged", l + 1, r + 1);
                *now.lock().unwrap() =
                    format!("blocks {} and {} ({} machines): searching from {uw} x {uh}", l + 1, r + 1, bp.global_ids.len());
                let res = search_block(
                    ctx,
                    &data,
                    &tuning,
                    &current,
                    BlockSearch {
                        config: &bconfig,
                        plan: &bp.plan,
                        dir: &mdir,
                        label: &format!("m{}+{}", l + 1, r + 1),
                        what: &what,
                        start_from: Some(Placement { w: uw, h: uh, machines: warm }),
                        initial: None,
                    },
                );
                let Some(res) = res else {
                    ctx.say(&format!("merge blocks {} and {}: no layout", l + 1, r + 1));
                    save_state(&st, &variants)?;
                    continue;
                };
                ctx.say(&format!("merge blocks {} and {}: {} x {} instead of {uw} x {uh}", l + 1, r + 1, res.w, res.h));
                if let Some(why) = fo_core::blocks::unstitchable(&bp, &res) {
                    ctx.say(&format!("merge blocks {} and {}: the layout cannot be stitched: {why}", l + 1, r + 1));
                    save_state(&st, &variants)?;
                    continue;
                }
                if ctx.stopped() {
                    save_state(&st, &variants)?;
                    break;
                }
                let gone = l.max(r);
                let mut new_variants: Vec<Vec<Arc<TrialResult>>> =
                    variants.iter().enumerate().filter(|(i, _)| *i != gone).map(|(_, v)| v.clone()).collect();
                new_variants[m] = vec![Arc::new(res)];
                let new_bps: Vec<BlockPlan> = (0..merged.blocks.len())
                    .map(|i| if i == m { bp.clone() } else { block_plan_of(&plan, &merged, i, &tuning, cfg.shared_outputs) })
                    .collect();
                *now.lock().unwrap() =
                    format!("blocks {} and {} merged to {} x {}: stitching, short compaction", l + 1, r + 1, new_variants[m][0].w, new_variants[m][0].h);
                let cand = assemble(
                    &merged,
                    &new_bps,
                    &new_variants,
                    &state_without(&fs, gone),
                    &format!("merged {}+{}", l + 1, r + 1),
                    QUICK_S.min(squeeze()),
                );
                let area = |f: &Factory| f.layout.w * f.layout.h;
                match cand {
                    Some(c) if area(&c.0) < area(&f) => {
                        ctx.say(&format!(
                            "merge blocks {} and {}: kept, {} x {} against {} x {} at the same stage",
                            l + 1,
                            r + 1,
                            c.0.layout.w,
                            c.0.layout.h,
                            f.layout.w,
                            f.layout.h
                        ));
                        split = merged;
                        bps = new_bps;
                        variants = new_variants;
                        st.steps.push([l as i32, r as i32, rl, rr]);
                        st.cur = Some(c.1.clone());
                        st.compacted = false;
                        *standing.lock().unwrap() = (c.0.layout.w, c.0.layout.h, st.steps.len(), st.tried.len());
                        cur = Some(c);
                        merges += 1;
                    }
                    Some(c) => ctx.say(&format!(
                        "merge blocks {} and {}: dropped, {} x {} against {} x {}",
                        l + 1,
                        r + 1,
                        c.0.layout.w,
                        c.0.layout.h,
                        f.layout.w,
                        f.layout.h
                    )),
                    None => ctx.say(&format!("merge blocks {} and {}: dropped, no valid factory", l + 1, r + 1)),
                }
                save_state(&st, &variants)?;
            }
            // The merged factory compacted fully (unless stopped).
            if let (Some((_, fs)), false, false) = (&cur, st.steps.is_empty() || st.compacted, ctx.stopped()) {
                let what = format!("merged factory ({} merge(s)), compacted", st.steps.len());
                let secs = squeeze().min(left().max(30.0));
                ctx.say(&format!("{what}: compacting for {} s", fixed(secs, 0)));
                *now.lock().unwrap() = format!("{what}: compacting for {} s", fixed(secs, 0));
                if let Some((_, s2)) = assemble(&split, &bps, &variants, fs, &what, secs) {
                    st.cur = Some(s2);
                }
                st.compacted = !ctx.stopped();
                save_state(&st, &variants)?;
            }
            Ok(String::new())
        })();
        done.store(true, Ordering::Relaxed);
        r
    })?;
    let best = *best_area.lock().unwrap();
    let failed = !outcome.is_empty();
    let summary = if failed {
        outcome
    } else if best < stitch_area {
        let b: Option<Best> =
            std::fs::read_to_string(dir.join("best.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        format!(
            "{} merge(s) kept{}; factory {} against the stitched {} x {}",
            st.steps.len(),
            if merges < st.steps.len() { format!(" ({merges} this time)") } else { String::new() },
            b.map_or(format!("{best} tiles"), |b| format!("{} x {} ({} tiles)", b.w, b.h, b.w * b.h)),
            stitch_best.w,
            stitch_best.h
        )
    } else {
        format!(
            "{} merge(s) kept, {} pair(s) tried; nothing smaller than the stitched {} x {}",
            st.steps.len(),
            st.tried.len(),
            stitch_best.w,
            stitch_best.h
        )
    };
    Ok(if failed {
        Outcome::failed(summary)
    } else if ctx.stopped() {
        Outcome::stopped(summary)
    } else {
        Outcome::done(summary)
    })
}
