//! The check phase: the emitted test copy built and run in a headless Factorio (crates/fo-check, verify.py's port) at
//! a help level (L0 unless told otherwise, see fo_check::Level), judged against the plan. Its out folder is check/:
//! verify_report.json (the game's report), verdict.json (the verdict as data), the game's log, and check/checkpoint
//! (the game saved every --checkpoint-min real minutes, and when stopped). Each verdict is also kept by level
//! (check/levels/<level>.json, check/history.jsonl: see [crate::verdicts]).
//!
//! Started again after a stop, it goes on from check/checkpoint (--resume) unless started fresh. Commands: stop (the
//! game is saved to the checkpoint first). The game is found through FACTORIO (the binary) and FACTORIO_USER_DIR (its
//! mods and settings), as fo-check finds it.

use super::sim::{level_options, series_inputs};
use super::{Ctx, Outcome};
use crate::rundir::Phase;
use crate::series;
use crate::verdicts::{self, LevelVerdict};
use anyhow::{bail, Result};
use fo_check::{check, CheckEnd, CheckInputs, Control, GameEnv};
use fo_core::util::fmt::fixed;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let out = ctx.run.dir(Phase::Check);
    let checkpoint = out.join("checkpoint/checkpoint.json");
    let resuming = !ctx.opts.fresh && checkpoint.is_file() && !ctx.opts.check_flags.iter().any(|f| f == "--resume");
    if ctx.opts.fresh && out.join("checkpoint").exists() {
        std::fs::remove_dir_all(out.join("checkpoint"))?;
        ctx.say("started fresh: the old checkpoint is gone");
    }
    let (level, mut options) = level_options(ctx)?;
    // The level it runs at, for the results view while it runs.
    std::fs::write(out.join("level.txt"), level.name)?;
    if resuming {
        options.apply(&["--resume"])?;
        ctx.say("going on from check/checkpoint (start fresh to build anew)");
    }
    let env = GameEnv::from_env();
    if !env.binary.is_file() {
        bail!(
            "no Factorio binary at {} (set FACTORIO to the game's binary, FACTORIO_USER_DIR to its user folder)",
            env.binary.display()
        );
    }
    let inputs = CheckInputs::from_run_folder(&ctx.run.root)?;
    ctx.say(&format!("{} ({}): the game check", level.name, level.label));
    // (A series from an earlier run is not this one's.)
    let _ = std::fs::remove_file(out.join("series.json"));

    let last: Mutex<String> = Mutex::new(String::new());
    let lines = std::sync::atomic::AtomicUsize::new(0);
    let done = AtomicBool::new(false);
    let t0 = Instant::now();
    let status = || {
        json!({
            "elapsed": t0.elapsed().as_secs_f64(),
            "left": -1.0,
            "what": *last.lock().unwrap(),
            "rows": [
                ["level", format!("{} ({})", level.name, level.label)],
                ["lines from the check", lines.load(Ordering::Relaxed).to_string()],
            ],
        })
    };
    let on_line = |l: &str| {
        if l.trim().is_empty() {
            return;
        }
        ctx.say(l);
        lines.fetch_add(1, Ordering::Relaxed);
        *last.lock().unwrap() = l.chars().take(200).collect();
    };
    let mut end: Option<Result<CheckEnd>> = None;
    std::thread::scope(|s| {
        s.spawn(|| {
            ctx.serve_stop_with_status(
                &done,
                &|| {},
                "the game is saved to check/checkpoint, then closed; start the phase again to go on",
                Some(&status),
            )
        });
        end = Some(check(&inputs, &options, &env, &Control { on_line: &on_line, stop: &ctx.stop }));
        done.store(true, Ordering::Relaxed);
    });
    let minutes = fixed(t0.elapsed().as_secs_f64() / 60.0, 1);
    match end.expect("the check ended")? {
        CheckEnd::Done(r) => {
            let v = &r.verdict;
            let mut j = serde_json::to_value(v)?;
            j["level"] = json!(level.name);
            j["label"] = json!(level.label);
            std::fs::write(out.join("verdict.json"), serde_json::to_string_pretty(&j)?)?;
            let pct = |t: &fo_check::judge::Total| if t.planned > 0.0 { 100.0 * t.got / t.planned } else { 0.0 };
            let (warmup, measure) = (options.warmup.f(), options.measure.f());
            let samples = series::from_game(&r.report);
            if !samples.is_empty() {
                let (targets, plan) = series_inputs(ctx);
                let head = series::Head {
                    kind: "game".into(),
                    level: level.name.to_string(),
                    label: level.label.to_string(),
                    every_s: options.history_s,
                    warmup_s: warmup,
                    measure_s: measure,
                };
                let doc = series::document(&head, &samples, plan.as_ref(), &targets);
                std::fs::write(out.join("series.json"), serde_json::to_string(&doc)?)?;
                ctx.say(&format!("history: {} samples (check/series.json)", samples.len()));
            }
            verdicts::record(
                &out,
                &LevelVerdict {
                    level: level.name.to_string(),
                    label: level.label.to_string(),
                    kind: "game".into(),
                    pass: v.passed,
                    stopped: false,
                    hours: (warmup + measure) / 3600.0,
                    warmup_hours: warmup / 3600.0,
                    ports: v.output_totals.iter().map(|t| (t.item.clone(), pct(t))).collect(),
                    fails: v.fails.clone(),
                    at: verdicts::now(),
                },
            )?;
            let ports: Vec<String> = v
                .output_totals
                .iter()
                .map(|t| format!("{} {}%", t.item, fixed(if t.planned > 0.0 { 100.0 * t.got / t.planned } else { 0.0 }, 0)))
                .collect();
            let mut summary = format!("{}: {}", level.name, if v.passed { "PASS" } else { "FAIL" });
            if !ports.is_empty() {
                summary += &format!(", {}", ports.join(", "));
            }
            if !v.passed {
                if let Some(f) = v.fails.first() {
                    summary += &format!(" ({}{})", f, if v.fails.len() > 1 { format!(" and {} more", v.fails.len() - 1) } else { String::new() });
                }
            }
            Ok(Outcome::done(format!("{summary}; {minutes} min")))
        }
        CheckEnd::Stopped => Ok(Outcome::stopped(format!(
            "{}: stopped after {minutes} min{}",
            level.name,
            if out.join("checkpoint/checkpoint.json").is_file() { "; checkpoint saved, start again to go on" } else { "" }
        ))),
        CheckEnd::ExportOnly => Ok(Outcome::done(format!("{}: the flow model exported, nothing run", level.name))),
    }
}
