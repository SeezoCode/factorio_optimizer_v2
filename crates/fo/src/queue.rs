//! The job queue: phases waiting to run, each a child process (`fo phase <run> <phase> ...`) so a phase that hangs or
//! crashes takes nothing else with it. Phases start in order while their threads fit the core budget (one always may,
//! so a big job is never stuck behind the budget); each has a hard time limit: past it the phase is told "stop now",
//! and a minute later its process is killed. No run goes on for hours unnoticed (the Kotlin UI's runs could).
//!
//! The queue is kept in <runs>/queue.json, so a restarted server shows what ran; phases still running then are
//! watched by their process id.

use anyhow::{bail, Result};
use fo_run::events::now_s;
use fo_run::{Phase, PhaseOptions, RunDir};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    /// The run folder's name (under the runs folder).
    pub run: String,
    pub phase: Phase,
    pub limit_s: Option<f64>,
    pub until_stopped: bool,
    pub threads: i32,
    pub fresh: bool,
    /// sim and check: the help level and the check's flags.
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub check_flags: Vec<String>,
    /// queued, running, done, stopped, failed, cancelled, killed.
    pub state: String,
    pub pid: Option<u32>,
    pub queued: f64,
    pub started: Option<f64>,
    pub finished: Option<f64>,
    /// Seconds after its start when it is told to stop now, and a minute later killed.
    pub hard_s: f64,
    pub message: String,
    /// "stop now" was sent for the time limit.
    #[serde(default)]
    pub stop_sent: bool,
}

pub struct Queue {
    pub runs: PathBuf,
    pub cores: i32,
    pub items: Vec<Item>,
    children: HashMap<u64, Child>,
    next_id: u64,
}

pub type Shared = Arc<Mutex<Queue>>;

/// The hard time limit of a phase: its own limit (or the job's share of the budget) and room to finish.
fn hard_limit(run: &RunDir, phase: Phase, opts: &PhaseOptions) -> f64 {
    if opts.until_stopped {
        return 12.0 * 3600.0;
    }
    let config = run.config().ok();
    let budget = config.as_ref().map_or(600.0, |c| c.search.time_budget_s);
    let blocks = config.as_ref().and_then(|c| c.blocks.clone());
    let base = match phase {
        Phase::Plan => 3600.0,
        Phase::Split => 1800.0,
        Phase::Blocks => opts.limit_s.unwrap_or(budget * blocks.as_ref().map_or(0.7, |b| b.block_time_share)) + 300.0,
        // (Finishing a factory after compaction, poles and validation of 50,000 entities, takes minutes.)
        Phase::Stitch => {
            opts.limit_s.or(blocks.as_ref().and_then(|b| b.compact_s)).unwrap_or(f64::max(30.0, budget * 0.3)) + 1200.0
        }
        Phase::Reshape => opts.limit_s.unwrap_or(budget * blocks.as_ref().map_or(0.1, |b| b.repack_share)) + 300.0,
        // (The merged factory's full compaction comes after the merges.)
        Phase::Merge => opts.limit_s.unwrap_or(budget * blocks.as_ref().map_or(0.3, |b| b.merge_share)) + 1500.0,
        Phase::Search => opts.limit_s.unwrap_or(budget) + 300.0,
        Phase::Emit => 600.0,
        // (A Py science's flow model runs its 24 game hours in minutes; the game takes hours.)
        Phase::Sim => opts.limit_s.unwrap_or(3600.0) + 300.0,
        Phase::Check => opts.limit_s.unwrap_or(12.0 * 3600.0) + 600.0,
    };
    base.max(60.0)
}

impl Queue {
    pub fn load(runs: &Path, cores: i32) -> Queue {
        let items: Vec<Item> = std::fs::read_to_string(runs.join("queue.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        let next_id = items.iter().map(|i| i.id).max().unwrap_or(0) + 1;
        Queue { runs: runs.to_path_buf(), cores, items, children: HashMap::new(), next_id }
    }

    fn save(&self) {
        // The last 500 items are enough to show.
        let keep: Vec<&Item> = self.items.iter().rev().take(500).collect::<Vec<_>>().into_iter().rev().collect();
        let _ = std::fs::write(self.runs.join("queue.json"), serde_json::to_string_pretty(&keep).unwrap_or_default());
    }

    pub fn add(&mut self, run: &str, phase: Phase, opts: PhaseOptions) -> Result<u64> {
        let dir = RunDir::open(&self.runs.join(run))?;
        if !dir.phases()?.contains(&phase) {
            bail!("this run has no {phase} phase");
        }
        if dir.running(phase).is_some() {
            bail!("{phase} is already running");
        }
        if self.items.iter().any(|i| i.run == run && i.phase == phase && (i.state == "queued" || i.state == "running"))
        {
            bail!("{phase} of this run is already in the queue");
        }
        let threads = opts.threads.unwrap_or_else(|| dir.config().map_or(1, |c| c.search.threads)).max(1);
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Item {
            id,
            run: run.to_string(),
            phase,
            limit_s: opts.limit_s,
            until_stopped: opts.until_stopped,
            threads: match phase {
                // The planner's integer program runs its searches side by side: no more threads than searches.
                Phase::Plan => threads.min(dir.tuning().map_or(1, |t| t.planner.fixed_charge_searches.max(1) as i32)),
                Phase::Emit => 1,
                _ => threads,
            },
            fresh: opts.fresh,
            level: opts.level.clone(),
            check_flags: opts.check_flags.clone(),
            state: "queued".into(),
            pid: None,
            queued: now_s(),
            started: None,
            finished: None,
            hard_s: hard_limit(&dir, phase, &opts),
            message: String::new(),
            stop_sent: false,
        });
        self.save();
        Ok(id)
    }

    /// Cancels a queued item, or stops a running one (stop now; killed a minute later if still alive).
    pub fn cancel(&mut self, id: u64) -> Result<String> {
        let runs = self.runs.clone();
        let Some(it) = self.items.iter_mut().find(|i| i.id == id) else { bail!("no queue item {id}") };
        match it.state.as_str() {
            "queued" => {
                it.state = "cancelled".into();
                it.finished = Some(now_s());
                self.save();
                Ok("cancelled".into())
            }
            "running" => {
                fo_run::commands::send(&runs.join(&it.run), it.phase.name(), "stop now")?;
                it.stop_sent = true;
                // Killed a minute from now unless it ends first.
                let started = it.started.unwrap_or_else(now_s);
                it.hard_s = it.hard_s.min(now_s() - started);
                it.message = "stop now sent".into();
                self.save();
                Ok("stop now sent; killed in a minute if still running".into())
            }
            s => bail!("item {id} is {s}"),
        }
    }

    /// After an emit: the checks the job's checks section asks for, at its level (the phases read its history_s). The
    /// game check only where the game is found. What was queued or left out, in a few words.
    pub fn add_checks(&mut self, run: &str) -> Vec<String> {
        let dir = RunDir { root: self.runs.join(run) };
        let Some(checks) = dir.config().ok().and_then(|c| c.checks) else { return vec![] };
        let opts = PhaseOptions { level: Some(checks.level.clone()), ..Default::default() };
        let mut said = vec![];
        let mut queue = |q: &mut Queue, phase: Phase| match q.add(run, phase, opts.clone()) {
            Ok(_) => said.push(format!("{phase} at {} queued", checks.level)),
            Err(e) => said.push(format!("{phase} not queued: {e:#}")),
        };
        if checks.sim {
            queue(self, Phase::Sim);
        }
        if checks.game {
            if fo_check::GameEnv::from_env().binary.is_file() {
                queue(self, Phase::Check);
            } else {
                said.push("no game here for the game check (FACTORIO)".into());
            }
        }
        said
    }

    /// One look at everything: finished children, time limits, phases to start.
    pub fn tick(&mut self) {
        let now = now_s();
        let mut changed = false;
        let mut emitted: Vec<usize> = vec![];
        // Children that ended.
        for (k, it) in self.items.iter_mut().enumerate().filter(|(_, i)| i.state == "running") {
            let exited = match self.children.get_mut(&it.id) {
                Some(c) => match c.try_wait() {
                    Ok(Some(st)) => Some(st.code()),
                    Ok(None) => None,
                    Err(_) => Some(None),
                },
                // (Started by an earlier server: watched by its process id.)
                None => (!it.pid.is_some_and(fo_run::rundir::alive)).then_some(None),
            };
            if let Some(code) = exited {
                self.children.remove(&it.id);
                it.finished = Some(now);
                let run = RunDir { root: self.runs.join(&it.run) };
                let m = run.manifest(it.phase).filter(|m| m.finished >= it.started.unwrap_or(0.0) - 1.0);
                if it.state == "running" {
                    it.state = match (&m, code) {
                        (Some(m), _) => m.state.clone(),
                        (None, _) if it.message.starts_with("killed") => "killed".into(),
                        (None, Some(0)) => "done".into(),
                        _ => "failed".into(),
                    };
                }
                if let Some(m) = m {
                    it.message = m.summary.clone();
                } else if it.message.is_empty() {
                    it.message =
                        format!("the process ended (exit code {})", code.map_or("none".into(), |c| c.to_string()));
                }
                run.release(it.phase);
                if it.phase == Phase::Emit && it.state == "done" {
                    emitted.push(k);
                }
                changed = true;
            }
        }
        for k in emitted {
            let said = self.add_checks(&self.items[k].run.clone());
            if !said.is_empty() {
                let it = &mut self.items[k];
                it.message = format!("{}; then {}", it.message, said.join(", "));
            }
        }
        // Time limits: stop now, then kill.
        for it in self.items.iter_mut().filter(|i| i.state == "running") {
            let Some(started) = it.started else { continue };
            let age = now - started;
            if age > it.hard_s && !it.stop_sent {
                let _ = fo_run::commands::send(&self.runs.join(&it.run), it.phase.name(), "stop now");
                it.stop_sent = true;
                it.message = format!("over its time limit ({:.0} s): stop now sent", it.hard_s);
                changed = true;
            } else if age > it.hard_s + 60.0 {
                if let Some(c) = self.children.get_mut(&it.id) {
                    let _ = c.kill();
                } else if let Some(pid) = it.pid {
                    let _ = Command::new("kill").arg("-9").arg(pid.to_string()).status();
                }
                it.message = format!("killed: still running a minute after its time limit ({:.0} s)", it.hard_s);
                it.hard_s = f64::INFINITY;
                changed = true;
            }
        }
        // Start what fits, in order. A phase waits for the earlier phases of its run still queued or running (the plan
        // before the split, the split before the blocks), but a stitch may run beside the block search it steers. The
        // first phase that may start but does not fit the core budget holds the ones after it.
        loop {
            let busy: i32 = self.items.iter().filter(|i| i.state == "running").map(|i| i.threads).sum();
            let waits = |k: usize| {
                let it = &self.items[k];
                self.items[..k].iter().any(|e| {
                    e.run == it.run
                        && (e.state == "queued" || e.state == "running")
                        && !(it.phase == Phase::Stitch && e.phase == Phase::Blocks && e.state == "running")
                })
            };
            let Some(idx) = (0..self.items.len()).find(|&k| self.items[k].state == "queued" && !waits(k)) else {
                break;
            };
            let need = self.items[idx].threads;
            if busy > 0 && busy + need > self.cores {
                break;
            }
            let it = &mut self.items[idx];
            match spawn(&self.runs, it) {
                Ok(child) => {
                    it.state = "running".into();
                    it.pid = Some(child.id());
                    it.started = Some(now);
                    self.children.insert(it.id, child);
                }
                Err(e) => {
                    it.state = "failed".into();
                    it.finished = Some(now);
                    it.message = format!("could not start: {e:#}");
                }
            }
            changed = true;
        }
        if changed {
            self.save();
        }
    }
}

/// This program, to start phases with. On Linux a binary replaced while the server runs (a rebuild) reads as
/// "<path> (deleted)": the one now at <path> starts the phases then.
fn this_program() -> Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    if exe.exists() {
        return Ok(exe);
    }
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")).map(std::path::PathBuf::from) {
        Some(p) if p.exists() => Ok(p),
        _ => Ok(exe),
    }
}

fn spawn(runs: &Path, it: &Item) -> Result<Child> {
    let exe = this_program()?;
    let run = runs.join(&it.run);
    let dir = run.join(it.phase.name());
    std::fs::create_dir_all(&dir)?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("process.log"))?;
    let mut c = Command::new(exe);
    c.arg("phase").arg(&run).arg(it.phase.name()).arg("--threads").arg(it.threads.to_string());
    if let Some(l) = it.limit_s {
        c.arg("--limit").arg(l.to_string());
    }
    if it.until_stopped {
        c.arg("--until-stopped");
    }
    if it.fresh {
        c.arg("--fresh");
    }
    if let Some(l) = &it.level {
        c.arg("--level").arg(l);
    }
    if !it.check_flags.is_empty() {
        c.arg(format!("--check-flags={}", it.check_flags.join(" ")));
    }
    Ok(c.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn()?)
}

/// Ticks the queue twice a second, for as long as the server runs.
pub fn start(q: Shared) {
    std::thread::spawn(move || loop {
        q.lock().unwrap().tick();
        std::thread::sleep(Duration::from_millis(500));
    });
}
