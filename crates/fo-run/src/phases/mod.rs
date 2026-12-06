//! Running one phase of a run: claim it (one process per phase), check its inputs are there, run it with the
//! commands sent to it answered, and record how it ended (manifest.json, the event log). A phase that panics or fails
//! is recorded as failed with the reason; a stopped one keeps what it had (blocks found, the best factory so far).

pub mod block_search;
pub mod blocks;
pub mod check;
pub mod emit;
pub mod merge;
pub mod plan;
pub mod reshape;
pub mod search;
pub mod sim;
pub mod split;
pub mod stitch;
pub mod templates;

use crate::commands::{answer, Command, Inbox};
use crate::events::{now_s, EventLog};
use crate::rundir::{Manifest, Phase, RunDir};
use anyhow::{anyhow, bail, Result};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::{load_root_data, RootData};
use fo_core::plan::{prepare, ProductionPlan};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How to run a phase.
#[derive(Clone, Debug, Default)]
pub struct PhaseOptions {
    /// Seconds the phase may run (the job's budget share when none); the queue also kills it a minute after this.
    pub limit_s: Option<f64>,
    /// The block search and a single box's search run until stopped (no time limit).
    pub until_stopped: bool,
    /// Threads (the job's search.threads when none).
    pub threads: Option<i32>,
    /// Start afresh: no saved block layouts or search best to continue from (a check: no checkpoint).
    pub fresh: bool,
    /// The sim and check phases: the help level (fo_check::Level: L5, L4, L3s, L2s, L3, L2, L1, L1c, L1s, L0; L0
    /// when none).
    pub level: Option<String>,
    /// The sim and check phases: the game check's flags on top of the level's (fo_check::Options, e.g. --measure
    /// 3600).
    pub check_flags: Vec<String>,
}

/// How a phase ended.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// done, stopped, failed.
    pub state: String,
    pub summary: String,
}

impl Outcome {
    pub fn done(summary: impl Into<String>) -> Outcome {
        Outcome { state: "done".into(), summary: summary.into() }
    }
    pub fn stopped(summary: impl Into<String>) -> Outcome {
        Outcome { state: "stopped".into(), summary: summary.into() }
    }
    pub fn failed(summary: impl Into<String>) -> Outcome {
        Outcome { state: "failed".into(), summary: summary.into() }
    }
}

/// What a running phase has at hand.
pub struct Ctx {
    pub run: RunDir,
    pub phase: Phase,
    pub log: EventLog,
    pub opts: PhaseOptions,
    pub t0: Instant,
    inbox: Mutex<Inbox>,
    text_log: Mutex<Option<std::fs::File>>,
    /// Set by "stop" (phases without commands of their own check it between steps).
    pub stop: AtomicBool,
}

impl Ctx {
    /// A progress line: the event log and <phase>/log.txt, with the seconds since the phase started.
    pub fn say(&self, text: &str) {
        self.log.say(text);
        if let Some(f) = self.text_log.lock().unwrap().as_mut() {
            let _ = writeln!(f, "[{:>7.1}s] {}", self.t0.elapsed().as_secs_f64(), text);
        }
    }

    /// New commands (answered "received").
    pub fn poll(&self) -> Vec<Command> {
        self.inbox.lock().unwrap().poll(&self.log)
    }

    pub fn answer(&self, id: &str, applied: bool, message: &str) {
        answer(&self.log, id, applied, message);
        self.say(&format!("command: {message}"));
    }

    pub fn threads(&self, config: &RunConfiguration) -> i32 {
        self.opts.threads.unwrap_or(config.search.threads).max(1)
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Answers commands until [done] is set: "stop" sets [Ctx::stop] (and calls [on_stop]); anything else is
    /// refused, with what this phase understands. For phases whose own loop does not read commands.
    pub fn serve_stop_only(&self, done: &AtomicBool, on_stop: &(dyn Fn() + Sync), what: &str) {
        self.serve_stop_with_status(done, on_stop, what, None)
    }

    /// [serve_stop_only], and every second a status event from [status] (for the page's Live panel: "elapsed",
    /// "left" (-1: no limit; left out: it runs to its end), "what" (the step under way) and "rows" ([label, value]
    /// pairs)).
    pub fn serve_stop_with_status(
        &self,
        done: &AtomicBool,
        on_stop: &(dyn Fn() + Sync),
        what: &str,
        status: Option<&(dyn Fn() -> serde_json::Value + Sync)>,
    ) {
        let mut last = Instant::now() - Duration::from_secs(10);
        while !done.load(Ordering::Relaxed) {
            if let Some(st) = status {
                if last.elapsed() >= Duration::from_secs(1) {
                    last = Instant::now();
                    self.log.emit("status", serde_json::json!({ "status": st() }));
                }
            }
            for c in self.poll() {
                let w = c.text.trim().to_lowercase();
                if w == "stop" || w == "stop now" || w == "quit" {
                    self.stop.store(true, Ordering::Relaxed);
                    on_stop();
                    self.answer(&c.id, true, &format!("stopping: {what}"));
                } else {
                    self.answer(&c.id, false, &format!("{} takes only \"stop\" (got \"{}\")", self.phase, c.text));
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The job, the tuning and the game data as the planner prepared them (quality variants, by-products renamed,
    /// launch products).
    pub fn setting(&self) -> Result<(RunConfiguration, Tuning, Arc<RootData>, RunConfiguration)> {
        setting_of(&self.run)
    }

    pub fn plan(&self) -> Result<ProductionPlan> {
        let p = self.run.dir(Phase::Plan).join("plan.json");
        ProductionPlan::parse(
            &std::fs::read_to_string(&p).map_err(|_| anyhow!("no plan yet: run the plan phase first"))?,
        )
    }
}

/// A run's job, tuning and game data as the planner prepares them (quality variants, by-products renamed, launch
/// products), and the job as written.
pub fn setting_of(run: &RunDir) -> Result<(RunConfiguration, Tuning, Arc<RootData>, RunConfiguration)> {
    let config0 = run.config()?;
    let tuning = run.tuning()?;
    let base = load_root_data(config0.data.as_deref().unwrap_or("recipes.json"))?;
    let (data, config) = prepare(&base, &config0);
    Ok((config, tuning, Arc::new(data), config0))
}

/// Runs [phase] of [run] in this process and records how it ended.
pub fn run_phase(run: &RunDir, phase: Phase, opts: PhaseOptions) -> Result<Outcome> {
    let phases = run.phases()?;
    if !phases.contains(&phase) {
        bail!(
            "this run has no {phase} phase (its phases: {})",
            phases.iter().map(|p| p.name()).collect::<Vec<_>>().join(", ")
        );
    }
    run.claim(phase)?;
    let log = EventLog::open(&run.root, phase.name())?;
    let inputs = match run.require_inputs(phase) {
        Ok(i) => i,
        Err(e) => {
            log.phase_state("failed", &format!("{e:#}"));
            run.release(phase);
            return Err(e);
        }
    };
    let dir = run.dir(phase);
    std::fs::create_dir_all(&dir)?;
    let text_log = OpenOptions::new().create(true).append(true).open(dir.join("log.txt")).ok();
    let ctx = Ctx {
        run: run.clone(),
        phase,
        log,
        opts,
        t0: Instant::now(),
        inbox: Mutex::new(Inbox::open(&run.root)),
        text_log: Mutex::new(text_log),
        stop: AtomicBool::new(false),
    };
    let started = now_s();
    ctx.log.phase_state("started", "");
    ctx.say(&format!("{phase}: started"));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match phase {
        Phase::Plan => plan::run(&ctx),
        Phase::Split => split::run(&ctx),
        Phase::Blocks => blocks::run(&ctx),
        Phase::Reshape => reshape::run(&ctx),
        Phase::Stitch => stitch::run(&ctx),
        Phase::Merge => merge::run(&ctx),
        Phase::Search => search::run(&ctx),
        Phase::Emit => emit::run(&ctx),
        Phase::Sim => sim::run(&ctx),
        Phase::Check => check::run(&ctx),
    }));
    let outcome = match result {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => Outcome::failed(format!("{e:#}")),
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "a panic".into());
            Outcome::failed(format!("crashed: {msg}"))
        }
    };
    ctx.say(&format!("{phase}: {} ({})", outcome.state, outcome.summary));
    run.write_manifest(&Manifest {
        phase,
        state: outcome.state.clone(),
        started,
        finished: now_s(),
        inputs,
        summary: outcome.summary.clone(),
    })?;
    ctx.log.phase_state(&outcome.state, &outcome.summary);
    run.release(phase);
    Ok(outcome)
}

/// A time limit in seconds: "+600", "-300" (moved from [current]), "3600" (from now), "none".
pub fn parse_limit(arg: &str, current: Option<Instant>) -> Option<Option<Instant>> {
    let now = Instant::now();
    if arg == "none" || arg == "off" {
        return Some(None);
    }
    let v: f64 = arg.parse().ok()?;
    if arg.starts_with('+') || arg.starts_with('-') {
        let base = current.unwrap_or(now);
        Some(Some(if v >= 0.0 {
            base + Duration::from_secs_f64(v)
        } else {
            base.checked_sub(Duration::from_secs_f64(-v)).unwrap_or(now).max(now)
        }))
    } else {
        Some(Some(now + Duration::from_secs_f64(v.max(0.0))))
    }
}
