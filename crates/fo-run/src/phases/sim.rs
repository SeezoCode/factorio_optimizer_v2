//! The sim phase: the emitted test copy run in the flow model (crates/flow-sim) instead of the game, under a help
//! level's params (L0 unless told otherwise): the in-game check's verdict in minutes, with no game install.
//!
//! The params are the ones the game check would send (fo_check::build_params, the same level presets and flags), the
//! model is built from the blueprint the check would build (flow_sim::model), and the run covers the level's warm-up
//! and measured window. Writes sim/report.json (the flow model's report: packs by hour, each port's and recipe's rate
//! against its plan, the verdict), sim/verdict.json (the verdict in brief, for the page) and sim/model.json.gz (the model document, to run again with the `flow-sim`
//! binary); each verdict is also kept by level (sim/levels/<level>.json, sim/history.jsonl: see [crate::verdicts]).
//! Commands: stop (the report then covers the part that ran).
//!
//! The model builds the parts of the built levels as the check builds them (L1c's flow combinators; L1 and L1s's
//! pull, exit and relief deciders and reserve gates; real voids and helper poles); what it does not build (the
//! script rules and virtual robots of levels 2 to 5, belt_hold) is left out, and the phase says so ("model: params.X
//! is not built from the layout"), as it says where the check's own build leaves a machine's flow combinator out
//! (no room for it, a rocket silo's left without a program).

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use crate::series;
use crate::verdicts::{self, LevelVerdict};
use anyhow::{anyhow, Context, Result};
use flow_sim::model::{mods_of, model_from_blueprint, raw_root_data, Protos};
use flow_sim::run::{find_programs, run_model, Progress, Report};
use fo_check::{build_params, CheckInputs, GameEnv, Level};
use fo_core::util::fmt::fixed;
use serde_json::{json, Value};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// The level a sim or check phase runs at when none is given.
pub const DEFAULT_LEVEL: &str = "L0";

/// The check's options the flow model builds or runs; it runs without the others (the script rules, meters, robots
/// and feeding of levels 2 to 5, the game run's own settings), and the start form marks them so. Its verdict is the
/// game check's at the default --tolerance (95% of plan) whatever --tolerance says.
///
/// Measured 2026-12-06 (a scratch probe): each option added to, and each of a level's own taken from, no level at
/// all, L0, L1 and L1c, on five layouts (Py logistic science, a base-game factory from ore, a sushi belt and two of
/// tests/golden/check/runs), changed the model built or the params the simulator reads as it runs (warm-up and
/// measured time, starters, sinks, relief); and with them the options the model reads that none of the five had a
/// use for (--exit-catalyst and --exit-catalyst-all: catalysts; --self-exit-built, --reserve-self and
/// --seed-own-wait: machines that give back what they take; --relief-main: machines with several products).
/// --flow-mod is not one: the model carries the machines' flow tags it adds but runs no mod.
/// crates/fo-run/tests/model_options.rs keeps the list honest on two golden runs.
pub const MODEL_OPTIONS: &[&str] = &[
    "--warmup",
    "--measure",
    "--history-s",
    "--uncapped",
    "--prime-all",
    "--prime-full",
    "--carrier-kit",
    "--kit-after",
    "--seed-stop",
    "--seed-through",
    "--seed-add",
    "--seed-kit",
    "--seed-own-wait",
    "--real-voids",
    "--relief",
    "--relief-exits",
    "--relief-gate",
    "--relief-built",
    "--relief-demand",
    "--relief-main",
    "--exit-catalyst",
    "--exit-catalyst-all",
    "--dead-end",
    "--overflow-keep",
    "--fluid-gates",
    "--pull-built",
    "--self-exit-built",
    "--reserve-built",
    "--reserve-self",
    "--reserve-items",
    "--reserve-all",
    "--circuit",
    "--circuit-set",
];

/// The flags of [level] the flow model runs without ([MODEL_OPTIONS]).
pub fn not_in_model(level: &Level) -> Vec<String> {
    level.flags.iter().filter(|f| f.starts_with("--") && !MODEL_OPTIONS.contains(&f.as_str())).cloned().collect()
}

/// The level and its options from the phase options (`--level`, `--check-flags`), else from the job's checks section
/// (its level, its history_s as --history-s), else L0 and no history.
pub fn level_options(ctx: &Ctx) -> Result<(Level, fo_check::Options)> {
    let checks = ctx.run.config().ok().and_then(|c| c.checks);
    let name = ctx
        .opts
        .level
        .clone()
        .or_else(|| checks.as_ref().map(|c| c.level.clone()))
        .unwrap_or_else(|| DEFAULT_LEVEL.to_string());
    let level = Level::parse(&name)?;
    let mut options = level.options_with(&ctx.opts.check_flags)?;
    if let Some(h) = checks.map(|c| c.history_s).filter(|h| *h > 0.0) {
        if !ctx.opts.check_flags.iter().any(|f| f.starts_with("--history")) {
            options.history_s = h;
        }
    }
    Ok((level, options))
}

/// The run's targets (item, items/s) and plan, for a series document.
pub fn series_inputs(ctx: &Ctx) -> (Vec<(String, f64)>, Option<Value>) {
    let targets =
        ctx.run.config().map(|c| c.targets.iter().map(|t| (t.name.clone(), t.amount)).collect()).unwrap_or_default();
    let plan = std::fs::read_to_string(ctx.run.dir(Phase::Plan).join("plan.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    (targets, plan)
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (level, options) = level_options(ctx)?;
    // The level it runs at, for the results view while it runs.
    std::fs::write(ctx.run.dir(Phase::Sim).join("level.txt"), level.name)?;
    let inputs = CheckInputs::from_run_folder(&ctx.run.root)?;
    let env = GameEnv::from_env();
    let config = ctx.run.config()?;
    let data_path = config.data.clone().unwrap_or_else(|| "recipes.json".into());
    let data_text = fo_check::inputs::data_text(&data_path, &env.repo)
        .ok_or_else(|| anyhow!("no game data file {data_path} (on disk or built in)"))?;
    let prepared = build_params(&inputs, &options, &env)?;
    // (A series from an earlier run is not this one's.)
    let _ = std::fs::remove_file(ctx.run.dir(Phase::Sim).join("series.json"));
    let history_s = prepared.params.get("history_s").and_then(|h| h.as_f64()).filter(|h| *h > 0.0);
    for l in &prepared.lines {
        ctx.say(l);
    }
    let data = raw_root_data(&data_text)?;
    let protos = Protos::built_in(&mods_of(&data_text))?;
    let t_build = Instant::now();
    let built = model_from_blueprint(
        &Value::String(prepared.blueprint.clone()),
        &data,
        &protos,
        &prepared.params,
        &flow_sim::model::Options::default(),
    )
    .context("building the flow model")?;
    let entities = built.model["entities"].as_array().map_or(0, |a| a.len());
    ctx.say(&format!(
        "{} ({}): flow model of {entities} entities built in {} s",
        level.name,
        level.label,
        fixed(t_build.elapsed().as_secs_f64(), 1)
    ));
    for w in &built.warnings {
        ctx.say(&format!("model: {w}"));
    }
    let dir = ctx.run.dir(Phase::Sim);
    write_gz(&dir.join("model.json.gz"), &built.model)?;

    // The Lua flow programs (mods/flow-combinator/programs) for levels with flow combinators.
    let programs = find_programs(&env.repo).unwrap_or_default();
    let sim_opts = flow_sim::run::Options {
        seed: Some(7),
        series_every_s: history_s.map(|h| (h.round() as u64).max(1)),
        ..Default::default()
    };
    let warmup = prepared.params["warmup_s"].as_f64().unwrap_or(level.warmup_s as f64);
    let measure = prepared.params["measure_s"].as_f64().unwrap_or(level.measure_s as f64);
    ctx.say(&format!(
        "running {} h of game time ({} h warm-up, {} h measured)",
        fixed((warmup + measure) / 3600.0, 1),
        fixed(warmup / 3600.0, 1),
        fixed(measure / 3600.0, 1)
    ));

    let latest: Mutex<Option<Progress>> = Mutex::new(None);
    let done = AtomicBool::new(false);
    let t0 = Instant::now();
    let status = || {
        let p = latest.lock().unwrap().clone();
        let mut rows = vec![json!(["level", format!("{} ({})", level.name, level.label)])];
        let (what, left) = match &p {
            Some(p) => {
                rows.push(json!(["game time", format!("{} h of {} h", fixed(p.game_hour, 1), fixed((warmup + measure) / 3600.0, 1))]));
                rows.push(json!(["speed", format!("{}x the game", fixed(p.speed, 0))]));
                let last: Vec<String> = p.by_hour.iter().rev().take(6).rev().map(|n| n.to_string()).collect();
                rows.push(json!(["packs by hour", if last.is_empty() { "none yet".into() } else { last.join(", ") }]));
                let el = t0.elapsed().as_secs_f64();
                let left = if p.done > 0.01 { el * (1.0 - p.done) / p.done } else { -1.0 };
                (format!("game hour {} of {}", fixed(p.game_hour, 1), fixed((warmup + measure) / 3600.0, 1)), left)
            }
            None => ("starting".to_string(), -1.0),
        };
        json!({ "elapsed": t0.elapsed().as_secs_f64(), "left": left, "what": what, "rows": rows })
    };
    let mut report: Option<Report> = None;
    std::thread::scope(|s| {
        s.spawn(|| ctx.serve_stop_with_status(&done, &|| {}, "the run ends; the report covers what ran", Some(&status)));
        let mut last_said = Instant::now();
        let mut on_progress = |p: &Progress| {
            *latest.lock().unwrap() = Some(p.clone());
            if last_said.elapsed().as_secs_f64() >= 30.0 {
                last_said = Instant::now();
                ctx.say(&format!(
                    "game hour {}: {}% done, {}x the game",
                    fixed(p.game_hour, 1),
                    fixed(100.0 * p.done, 0),
                    fixed(p.speed, 0)
                ));
            }
        };
        let r = run_model(&built.model, &programs, &sim_opts, 1.0, &ctx.stop, &mut on_progress);
        report = Some(r);
        done.store(true, Ordering::Relaxed);
    });
    // The last status, where the run ended: a run shorter than the status interval (a second) would otherwise leave
    // the Live panel at "starting".
    if let Some(r) = &report {
        let span = warmup + measure;
        *latest.lock().unwrap() = Some(Progress {
            game_hour: r.game_seconds / 3600.0,
            by_hour: r.by_hour.clone(),
            speed: r.game_seconds / r.seconds.max(1e-9),
            done: if span > 0.0 { (r.game_seconds / span).min(1.0) } else { 1.0 },
        });
        ctx.log.emit("status", json!({ "status": status() }));
    }
    let report = report.expect("the run ended");
    let mut report_json = report.to_json();
    if let Some(every) = sim_opts.series_every_s {
        let (targets, plan) = series_inputs(ctx);
        let head = series::Head {
            kind: "model".into(),
            level: level.name.to_string(),
            label: level.label.to_string(),
            every_s: every as f64,
            warmup_s: warmup,
            measure_s: measure,
        };
        let doc = series::document(&head, &series::from_model(&report.series), plan.as_ref(), &targets);
        std::fs::write(dir.join("series.json"), serde_json::to_string(&doc)?)?;
        // (The samples are in series.json.)
        report_json["series"] = json!([]);
        ctx.say(&format!("history: {} samples, every {every} game s (sim/series.json)", report.series.len()));
    }
    std::fs::write(dir.join("report.json"), serde_json::to_string_pretty(&report_json)?)?;
    // The verdict in brief, for the page: level, pass, each port, the packs by hour, the recipes furthest short.
    let mut short: Vec<_> = report.recipes.iter().filter(|x| x.planned > 0.0 && x.pct < 95.0).collect();
    short.sort_by(|a, b| a.pct.total_cmp(&b.pct));
    let verdict = json!({
        "level": level.name,
        "label": level.label,
        "pass": report.pass,
        "stopped": ctx.stopped(),
        "ports": report.ports,
        "by_hour": report.by_hour,
        "short": short.iter().take(20).map(|x| json!({
            "recipe": x.recipe, "machines": x.machines, "pct": x.pct, "usual": x.usual,
        })).collect::<Vec<_>>(),
        "recipes": report.recipes.len(),
        "warnings": built.warnings,
        "game_seconds": report.game_seconds,
        "seconds": report.seconds,
    });
    std::fs::write(dir.join("verdict.json"), serde_json::to_string_pretty(&verdict)?)?;
    verdicts::record(
        &dir,
        &LevelVerdict {
            level: level.name.to_string(),
            label: level.label.to_string(),
            kind: "model".into(),
            pass: report.pass,
            stopped: ctx.stopped(),
            hours: report.game_seconds / 3600.0,
            warmup_hours: warmup / 3600.0,
            ports: report.ports.iter().map(|(item, p)| (item.clone(), p.pct)).collect(),
            fails: vec![],
            at: verdicts::now(),
        },
    )?;
    for l in report_lines(&report) {
        ctx.say(&l);
    }
    let summary = format!("{}: {}", level.name, verdict_line(&report));
    Ok(if ctx.stopped() { Outcome::stopped(format!("{summary} (stopped early)")) } else { Outcome::done(summary) })
}

/// PASS or FAIL and each target port's share of its plan.
fn verdict_line(r: &Report) -> String {
    let ports: Vec<String> = r.ports.iter().map(|(item, p)| format!("{item} {}%", fixed(p.pct, 0))).collect();
    format!("{}{}", if r.pass { "PASS" } else { "FAIL" }, if ports.is_empty() { String::new() } else { format!(", {}", ports.join(", ")) })
}

/// The report in a few lines: each target port, the recipes furthest below their plan.
fn report_lines(r: &Report) -> Vec<String> {
    let mut out = vec![];
    for (item, p) in &r.ports {
        out.push(format!("{item}: {} items, {}/s of {}/s planned ({}%)", p.items, fixed(p.rate, 4), fixed(p.planned, 4), fixed(p.pct, 1)));
    }
    let mut short: Vec<_> = r.recipes.iter().filter(|x| x.planned > 0.0 && x.pct < 95.0).collect();
    short.sort_by(|a, b| a.pct.total_cmp(&b.pct));
    for x in short.iter().take(8) {
        out.push(format!(
            "short: {} at {}% of plan ({} machines, mostly {})",
            x.recipe,
            fixed(x.pct, 0),
            x.machines,
            x.usual
        ));
    }
    if short.len() > 8 {
        out.push(format!("... and {} more recipes below 95%", short.len() - 8));
    }
    out.push(format!(
        "{} game h in {} s ({}x)",
        fixed(r.game_seconds / 3600.0, 1),
        fixed(r.seconds, 0),
        fixed(if r.seconds > 0.0 { r.game_seconds / r.seconds } else { 0.0 }, 0)
    ));
    out
}

fn write_gz(path: &std::path::Path, v: &Value) -> Result<()> {
    let f = std::fs::File::create(path)?;
    let mut z = flate2::write::GzEncoder::new(f, flate2::Compression::default());
    z.write_all(serde_json::to_string(v)?.as_bytes())?;
    z.finish()?;
    Ok(())
}
