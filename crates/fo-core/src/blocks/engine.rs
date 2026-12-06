//! Port of src/main/kotlin/blocks/Engine.kt: the block search in turns. Every block gets one layout first, then the
//! blocks take turns trying smaller boxes, each turn one box size from its best layout, on a few lanes side by side
//! that share the threads. Search time is shared fairly by weight: twice for blocks that set the factory's width or
//! height (on its critical rows and columns) and their shape variants, a fifth for parked ones. It runs until the time
//! limit or a stop; the limit, pausing, focus on one block and skipping blocks can be changed while it runs.
//!
//! Changed from the Kotlin version (the user's fixes, docs/RUST_PORT.md):
//! - No preview stitches. Stitching is a phase of its own, started on command; it can run beside the engine on the
//!   layouts saved so far, and tell the engine which blocks set the factory's size ([EngineCommand::Critical]).
//! - Commands come with an id and are answered (applied, with what changed, or refused, with why) through the
//!   observer; there is no control file.
//! - Status goes to the observer (the run's event log) instead of status.json; nothing here writes files.
//! - With search.stop_after (the first valid factory wanted) the engine ends after the refining time instead of pausing
//!   for a stitch.

use crate::blocks::split::BlockPlan;
use crate::config::{RunConfiguration, Tuning};
use crate::data::RootData;
use crate::geom::Rect;
use crate::search::{Search, SearchEvent, TrialResult};
use crate::util::fmt::fixed;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One row of the rotation: a block (variant 0) or one of its shape variants (its aspect times [factor]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Job {
    pub block: usize,
    pub variant: usize,
    pub factor: f64,
}

/// Live controls.
#[derive(Clone, Debug, PartialEq)]
pub enum EngineCommand {
    /// Finish the turns under way, then end.
    Stop,
    /// End now (turns under way are cut short after their current trials).
    StopNow,
    Pause,
    Resume,
    /// Change the time limit: by [delta] seconds, to [absolute] seconds from the engine's start, or none at all.
    Limit {
        delta: Option<f64>,
        absolute: Option<f64>,
        none: bool,
    },
    /// Every thread on one block (or a shape variant of it); none: focus off.
    Focus {
        block: Option<usize>,
        variant: usize,
    },
    Skip {
        block: usize,
        variant: usize,
        on: bool,
    },
    Lanes(usize),
    /// The blocks that set the factory's size, as a stitch found them (its block boxes and size): they get twice the
    /// search time.
    Critical {
        rects: Vec<Rect>,
        w: i32,
        h: i32,
    },
}

impl EngineCommand {
    /// The Kotlin control file's words: "stop", "stop now", "pause", "resume", "limit +600|-300|3600|none",
    /// "focus 3|3:1|off", "skip 3", "unskip 3", "lanes 2" (blocks 1-based, ":1" a shape variant).
    pub fn parse(line: &str) -> Option<EngineCommand> {
        let w: Vec<String> = line.split_whitespace().map(|s| s.to_lowercase()).collect();
        let row = |s: &str| -> Option<(usize, usize)> {
            let mut parts = s.split(':');
            let b: usize = parts.next()?.parse().ok()?;
            let v: usize = parts.next().map_or(Some(0), |p| p.parse().ok())?;
            b.checked_sub(1).map(|b| (b, v))
        };
        let arg = w.get(1).map(|s| s.as_str());
        Some(match w.first()?.as_str() {
            "stop" => {
                if arg == Some("now") {
                    EngineCommand::StopNow
                } else {
                    EngineCommand::Stop
                }
            }
            "quit" => EngineCommand::StopNow,
            "pause" => EngineCommand::Pause,
            "resume" | "continue" => EngineCommand::Resume,
            "limit" => {
                let a = arg?;
                if a == "none" || a == "off" {
                    EngineCommand::Limit { delta: None, absolute: None, none: true }
                } else if a.starts_with('+') || a.starts_with('-') {
                    EngineCommand::Limit { delta: Some(a.parse().ok()?), absolute: None, none: false }
                } else {
                    EngineCommand::Limit { delta: None, absolute: Some(a.parse().ok()?), none: false }
                }
            }
            "focus" => {
                let a = arg?;
                if a == "off" || a == "none" {
                    EngineCommand::Focus { block: None, variant: 0 }
                } else {
                    let (b, v) = row(a)?;
                    EngineCommand::Focus { block: Some(b), variant: v }
                }
            }
            "skip" => {
                let (b, v) = row(arg?)?;
                EngineCommand::Skip { block: b, variant: v, on: true }
            }
            "unskip" => {
                let (b, v) = row(arg?)?;
                EngineCommand::Skip { block: b, variant: v, on: false }
            }
            "lanes" => EngineCommand::Lanes(arg?.parse().ok().filter(|&n: &usize| n >= 1)?),
            _ => return None,
        })
    }
}

/// One block (or shape variant) in a status.
#[derive(Clone, Debug, Serialize)]
pub struct BlockStatus {
    /// 1-based.
    pub block: usize,
    pub machines: usize,
    pub weight: f64,
    /// Threads working on it right now (0: waiting).
    pub threads: i32,
    pub w: i32,
    pub h: i32,
    pub first_w: i32,
    pub first_h: i32,
    pub turns: i32,
    pub stalls: i32,
    /// Seconds since its last smaller or better layout (-1: none yet).
    pub since_better: f64,
    /// Seconds of search it has had.
    pub spent: f64,
    pub critical: bool,
    /// "first", "template", "refining", "parked", "skipped", "focus", "done".
    pub state: String,
    /// 0 for the block itself, else its shape variant (aspect times [factor]).
    pub variant: usize,
    pub factor: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct EngineStatus {
    pub elapsed: f64,
    /// Seconds until the block search stops (-1: until stopped).
    pub left: f64,
    pub paused: bool,
    pub stopping: bool,
    /// "first layouts", "refining", "done".
    pub phase: String,
    pub lanes: usize,
    pub threads: i32,
    pub blocks: Vec<BlockStatus>,
}

/// What the engine reports as it goes.
pub enum EngineEvent<'e> {
    /// A progress line for the run's log.
    Say(&'e str),
    /// A command and what came of it: applied (with what changed) or refused (with why).
    Command { id: &'e str, applied: bool, message: &'e str },
    /// The state of every block, about once a second.
    Status(&'e EngineStatus),
    /// Block [block] has a better layout: every layout it has now (the best first), to be saved.
    Better { block: usize, layouts: &'e [Arc<TrialResult>] },
    /// A block search's own event (its log lines, trials, improvements), with the job it is of.
    Search { job: &'e Job, event: &'e SearchEvent<'e> },
}

/// Everything the engine runs on.
pub struct EngineSetup<'a> {
    pub data: &'a RootData,
    pub tuning: &'a Tuning,
    pub bps: &'a [BlockPlan],
    /// The rotation: every block, then its shape variants.
    pub jobs: Vec<Job>,
    /// Per job: the configuration its search runs with ([block_config]).
    pub configs: Vec<RunConfiguration>,
    /// Per job: a layout to start from (resumed), or none.
    pub initial: Vec<Option<Arc<TrialResult>>>,
    /// Per block: its weight (search time is shared by weight).
    pub weights: Vec<f64>,
    pub threads: i32,
    pub lanes: usize,
    /// Seeds per turn wanted (search.seeds_per_size); a turn runs at least one per thread and at most two per thread.
    pub seeds: i32,
    pub park_after: i32,
    /// Search time a shape variant gets before it is parked like a block that stopped improving (none: no cap).
    pub variant_cap_s: Option<f64>,
    /// When the block search stops (none: until stopped).
    pub limit: Option<Instant>,
    /// Per block: ready-made layouts (templates), offered next to what the search finds.
    pub extras: Vec<Vec<Arc<TrialResult>>>,
    /// Search share of a block that has a template (its template already counts as a layout).
    pub extra_share: f64,
    /// Once every block has a layout, refine them for [refine] and end (search.stop_after: the first valid factory is
    /// what is wanted).
    pub first_only: bool,
    pub refine: Duration,
    /// The router's endgame without a work budget (tests).
    pub untimed_endgame: bool,
}

/// What the engine ends with.
pub struct EngineOutcome {
    /// Per block: every layout it has (its best first, then each shape variant's, then the rest), as [EngineEvent::Better]
    /// gave them.
    pub layouts: Vec<Vec<Arc<TrialResult>>>,
    /// Blocks whose search gave up without a layout (no size worked).
    pub gave_up: Vec<usize>,
    /// Ended by a stop command (else by the limit or because every search is done).
    pub stopped: bool,
}

/// The job's configuration for searching one block of it: [budget] seconds, at [aspect], from [start_size] (port of
/// Kotlin blockConfigOf).
pub fn block_config(config: &RunConfiguration, budget: f64, aspect: f64, start_size: Option<i32>) -> RunConfiguration {
    let mut c = config.clone();
    c.blocks = None;
    c.test_mode = false;
    c.reserved = vec![];
    c.forbidden_tiles = vec![];
    // Cracking control is added once for the whole factory (its wires would not survive stitching).
    c.fluids.surplus_only = Default::default();
    c.box_.aspect = aspect;
    c.box_.start_size = start_size;
    c.box_.max_size = None;
    c.box_.fixed_height = None;
    c.box_.fixed_width = None;
    c.search.time_budget_s = budget;
    // Aquilo: a block takes heat from any side; the factory's heat network joins its pipes (see finish_factory).
    c.heat.edge = "any".into();
    c
}

/// Blocks whose box lies on a chain of blocks across the factory with no room to spare (within [slack] tiles), in
/// either direction: shrinking one of them can shrink the factory; shrinking any other cannot.
pub fn critical_blocks(rects: &[Rect], w: i32, h: i32, gap: i32, slack: i32) -> Vec<usize> {
    #[allow(clippy::too_many_arguments)]
    fn axis(
        rects: &[Rect],
        pos: fn(&Rect) -> i32,
        len: fn(&Rect) -> i32,
        opos: fn(&Rect) -> i32,
        olen: fn(&Rect) -> i32,
        total: i32,
        gap: i32,
        slack: i32,
    ) -> Vec<usize> {
        let n = rects.len();
        let overlap = |a: &Rect, b: &Rect| opos(a) < opos(b) + olen(b) && opos(b) < opos(a) + olen(a);
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by_key(|&i| pos(&rects[i]));
        // Earliest start with every block pushed against its predecessors (a gap between neighbours), and latest.
        let mut early = vec![0; n];
        for &i in &order {
            early[i] = (0..n)
                .filter(|&j| pos(&rects[j]) + len(&rects[j]) <= pos(&rects[i]) && overlap(&rects[i], &rects[j]))
                .map(|j| early[j] + len(&rects[j]) + gap)
                .max()
                .unwrap_or(0);
        }
        let mut late = vec![0; n];
        for &i in order.iter().rev() {
            late[i] = (0..n)
                .filter(|&j| pos(&rects[i]) + len(&rects[i]) <= pos(&rects[j]) && overlap(&rects[i], &rects[j]))
                .map(|j| late[j] - len(&rects[i]) - gap)
                .min()
                .unwrap_or(total - len(&rects[i]));
        }
        let longest = (0..n).map(|i| early[i] + len(&rects[i])).max().unwrap_or(0);
        let spare = total - longest;
        (0..n).filter(|&i| late[i] - early[i] - spare <= slack).collect()
    }
    let mut out = axis(rects, |r| r.x, |r| r.w, |r| r.y, |r| r.h, w, gap, slack);
    for b in axis(rects, |r| r.y, |r| r.h, |r| r.x, |r| r.w, h, gap, slack) {
        if !out.contains(&b) {
            out.push(b);
        }
    }
    out.sort();
    out
}

/// Per job, what the scheduler reads while turns run elsewhere.
struct JobState {
    /// The search's best (or the resumed layout), updated as improvements come in.
    best: Mutex<Option<Arc<TrialResult>>>,
    running: AtomicI32,
    spent_ms: AtomicU64,
    /// When its current turn started (none: not running).
    turn_start: Mutex<Option<Instant>>,
    first_size: Mutex<Option<(i32, i32)>>,
    better_at: Mutex<Option<Instant>>,
    skipped: AtomicBool,
    steps: AtomicI32,
    stalls: AtomicI32,
    done: AtomicBool,
}

impl JobState {
    fn spent(&self) -> Duration {
        let base = Duration::from_millis(self.spent_ms.load(Ordering::Relaxed));
        base + self.turn_start.lock().unwrap().map_or(Duration::ZERO, |t| t.elapsed())
    }
}

/// The engine: [EngineSetup] and the state commands change.
struct Engine<'a> {
    s: EngineSetup<'a>,
    t0: Instant,
    n: usize,
    jobs: Vec<JobState>,
    limit: Mutex<Option<Instant>>,
    focus: Mutex<Option<usize>>,
    paused: AtomicBool,
    stopping: AtomicBool,
    stop_now: AtomicBool,
    /// A stop command came (not the limit, a give-up or the end of the refining time).
    commanded: AtomicBool,
    lanes: Mutex<usize>,
    critical: Mutex<Vec<usize>>,
    phase: Mutex<String>,
    all_first_at: Mutex<Option<Instant>>,
    /// Each job's search control, once its search exists (to cut a turn short).
    controls: Mutex<HashMap<usize, Arc<crate::search::SearchControl>>>,
}

impl<'a> Engine<'a> {
    fn label(&self, j: usize) -> String {
        let job = &self.s.jobs[j];
        if job.variant == 0 {
            format!("block {}", job.block + 1)
        } else {
            format!("block {} x{}", job.block + 1, fixed(job.factor, 2))
        }
    }

    fn job_best(&self, j: usize) -> Option<Arc<TrialResult>> {
        self.jobs[j].best.lock().unwrap().clone()
    }

    fn extras_of(&self, b: usize) -> &[Arc<TrialResult>] {
        self.s.extras.get(b).map_or(&[], |v| v.as_slice())
    }

    fn job_of(&self, block: usize, variant: usize) -> Option<usize> {
        self.s.jobs.iter().position(|j| j.block == block && j.variant == variant)
    }

    /// Block [b]'s best layout: its search's, or a template of it when that is smaller (or the search has none yet).
    /// While it has neither, the smallest of its shape variants' layouts: a small block's variant can end its first
    /// turn before the block's own search does.
    fn best(&self, b: usize) -> Option<Arc<TrialResult>> {
        let smallest = |all: Vec<Arc<TrialResult>>| {
            // (The first of the smallest.)
            let mut best: Option<Arc<TrialResult>> = None;
            for r in all {
                if best.as_ref().is_none_or(|b| r.area() < b.area()) {
                    best = Some(r);
                }
            }
            best
        };
        let mut all: Vec<Arc<TrialResult>> = self.job_of(b, 0).and_then(|j| self.job_best(j)).into_iter().collect();
        all.extend(self.extras_of(b).iter().cloned());
        smallest(all).or_else(|| {
            smallest(
                (0..self.s.jobs.len())
                    .filter(|&j| self.s.jobs[j].block == b && self.s.jobs[j].variant > 0)
                    .filter_map(|j| self.job_best(j))
                    .collect(),
            )
        })
    }

    /// Block [b]'s best layout is a template.
    fn templated(&self, b: usize) -> bool {
        self.best(b).is_some_and(|r| self.extras_of(b).iter().any(|e| Arc::ptr_eq(e, &r)))
    }

    /// Every layout block [b] has: its best, then each shape variant's (the best standing in for a variant without
    /// one), then its search's own and its templates when they are not the best already.
    fn layouts(&self, b: usize) -> Vec<Arc<TrialResult>> {
        let Some(own) = self.best(b) else { return vec![] };
        let vs: Vec<Arc<TrialResult>> = (0..self.s.jobs.len())
            .filter(|&j| self.s.jobs[j].block == b && self.s.jobs[j].variant > 0)
            .map(|j| self.job_best(j).unwrap_or_else(|| own.clone()))
            .collect();
        let mut more: Vec<Arc<TrialResult>> = self.job_of(b, 0).and_then(|j| self.job_best(j)).into_iter().collect();
        more.extend(self.extras_of(b).iter().cloned());
        more.retain(|r| !Arc::ptr_eq(r, &own) && !vs.iter().any(|v| Arc::ptr_eq(v, r)));
        let mut out = vec![own];
        out.extend(vs);
        out.extend(more);
        out
    }

    fn time_up(&self) -> bool {
        self.stopping.load(Ordering::Relaxed) || self.limit.lock().unwrap().is_some_and(|l| Instant::now() >= l)
    }

    /// Stopped improving for park_after turns, or a shape variant past its shape_variant_s.
    fn parked(&self, j: usize) -> bool {
        self.jobs[j].stalls.load(Ordering::Relaxed) >= self.s.park_after
            || (self.s.jobs[j].variant > 0
                && self.s.variant_cap_s.is_some_and(|c| self.jobs[j].spent().as_secs_f64() >= c))
    }

    fn state_of(&self, j: usize) -> &'static str {
        let js = &self.jobs[j];
        if js.skipped.load(Ordering::Relaxed) {
            "skipped"
        } else if *self.focus.lock().unwrap() == Some(j) {
            "focus"
        } else if self.s.jobs[j].variant == 0 && self.job_best(j).is_none() && self.templated(self.s.jobs[j].block) {
            "template"
        } else if self.job_best(j).is_none() {
            "first"
        } else if js.done.load(Ordering::Relaxed) {
            "done"
        } else if self.parked(j) {
            "parked"
        } else {
            "refining"
        }
    }

    fn status(&self) -> EngineStatus {
        let critical = self.critical.lock().unwrap().clone();
        EngineStatus {
            elapsed: self.t0.elapsed().as_secs_f64(),
            left: self
                .limit
                .lock()
                .unwrap()
                .map_or(-1.0, |l| l.saturating_duration_since(Instant::now()).as_secs_f64()),
            paused: self.paused.load(Ordering::Relaxed),
            stopping: self.stopping.load(Ordering::Relaxed),
            phase: self.phase.lock().unwrap().clone(),
            lanes: *self.lanes.lock().unwrap(),
            threads: self.s.threads,
            blocks: (0..self.s.jobs.len())
                .map(|j| {
                    let job = &self.s.jobs[j];
                    let js = &self.jobs[j];
                    let r = if job.variant == 0 { self.best(job.block) } else { self.job_best(j) };
                    let first = *js.first_size.lock().unwrap();
                    BlockStatus {
                        block: job.block + 1,
                        machines: self.s.bps[job.block].global_ids.len(),
                        weight: self.s.weights[job.block],
                        threads: js.running.load(Ordering::Relaxed),
                        w: r.as_ref().map_or(0, |r| r.w),
                        h: r.as_ref().map_or(0, |r| r.h),
                        first_w: first.map_or(0, |f| f.0),
                        first_h: first.map_or(0, |f| f.1),
                        turns: js.steps.load(Ordering::Relaxed),
                        stalls: js.stalls.load(Ordering::Relaxed),
                        since_better: js.better_at.lock().unwrap().map_or(-1.0, |t| t.elapsed().as_secs_f64()),
                        spent: js.spent().as_secs_f64(),
                        critical: critical.contains(&job.block),
                        state: self.state_of(j).to_string(),
                        variant: job.variant,
                        factor: job.factor,
                    }
                })
                .collect(),
        }
    }

    /// Time is up but some blocks still have no layout: they run whatever focus, pause or skip say (the factory needs
    /// them).
    fn first_layouts_overdue(&self) -> bool {
        self.time_up() && !self.stopping.load(Ordering::Relaxed) && (0..self.n).any(|b| self.best(b).is_none())
    }

    /// Which job gets the next turn, or none: blocks without a layout in order, then shape variants without one, then
    /// fair shares: the job with the least search time for its weight goes next, weight 2 for what sets the factory's
    /// size (a block and its shape variants alike), 1 for the rest, a fifth of that once parked. Nothing starves; what
    /// matters more just gets more.
    fn next(&self) -> Option<usize> {
        let free = |j: usize| {
            let js = &self.jobs[j];
            js.running.load(Ordering::Relaxed) == 0
                && !js.skipped.load(Ordering::Relaxed)
                && !js.done.load(Ordering::Relaxed)
        };
        let focus = *self.focus.lock().unwrap();
        if let Some(f) = focus {
            if !self.first_layouts_overdue() {
                return free(f).then_some(f);
            }
        }
        let frees: Vec<usize> = (0..self.s.jobs.len()).filter(|&j| free(j)).collect();
        // A block with a template has a layout already: it goes after blocks that have none.
        if let Some(&j) =
            frees.iter().find(|&&j| self.s.jobs[j].variant == 0 && self.best(self.s.jobs[j].block).is_none())
        {
            return Some(j);
        }
        if let Some(&j) =
            frees.iter().find(|&&j| self.job_best(j).is_none() && self.extras_of(self.s.jobs[j].block).is_empty())
        {
            return Some(j);
        }
        let critical = self.critical.lock().unwrap().clone();
        let weight = |j: usize| {
            let b = self.s.jobs[j].block;
            (if critical.contains(&b) { 2.0 } else { 1.0 })
                * (if self.parked(j) { 0.2 } else { 1.0 })
                * (if self.extras_of(b).is_empty() { 1.0 } else { self.s.extra_share })
        };
        // (minWithOrNull: the first of the least.)
        let mut best: Option<(usize, f64, i32)> = None;
        for j in frees {
            let key = (self.jobs[j].spent().as_secs_f64() / weight(j), self.jobs[j].steps.load(Ordering::Relaxed));
            if best.is_none_or(|(_, s, t)| key.0 < s || (key.0 == s && key.1 < t)) {
                best = Some((j, key.0, key.1));
            }
        }
        best.map(|b| b.0)
    }

    fn stop_all(&self, now: bool, say: &dyn Fn(&str)) {
        self.stopping.store(true, Ordering::Relaxed);
        if now {
            self.stop_now.store(true, Ordering::Relaxed);
            say("stopping now");
        }
        for c in self.controls.lock().unwrap().values() {
            c.stop();
        }
    }

    /// Applies [c]: what changed, or why not.
    fn apply(&self, c: &EngineCommand, say: &dyn Fn(&str)) -> Result<String, String> {
        Ok(match c {
            EngineCommand::Stop | EngineCommand::StopNow => {
                self.commanded.store(true, Ordering::Relaxed);
                if *c == EngineCommand::StopNow || self.stopping.load(Ordering::Relaxed) {
                    self.stop_all(true, say);
                    "stopping now".into()
                } else {
                    self.stopping.store(true, Ordering::Relaxed);
                    "stop: finishing the current turns".into()
                }
            }
            EngineCommand::Pause => {
                self.paused.store(true, Ordering::Relaxed);
                "paused: no new turns".into()
            }
            EngineCommand::Resume => {
                self.paused.store(false, Ordering::Relaxed);
                "resumed".into()
            }
            EngineCommand::Limit { delta, absolute, none } => {
                let mut limit = self.limit.lock().unwrap();
                let now = Instant::now();
                *limit = if *none {
                    None
                } else if let Some(a) = absolute {
                    Some(self.t0 + Duration::from_secs_f64(a.max(0.0)))
                } else {
                    let d = delta.unwrap_or(0.0);
                    limit.map(|l| {
                        let moved = if d >= 0.0 {
                            l + Duration::from_secs_f64(d)
                        } else {
                            l.checked_sub(Duration::from_secs_f64(-d)).unwrap_or(now)
                        };
                        moved.max(now)
                    })
                };
                // Turns under way keep to the new limit (a block without a layout yet is let run past it, see turn).
                let to = limit.unwrap_or(now + Duration::from_secs(100 * 365 * 86400));
                for (&j, ctl) in self.controls.lock().unwrap().iter() {
                    if self.s.jobs[j].variant > 0 || self.best(self.s.jobs[j].block).is_some() {
                        ctl.extend_to(to);
                    }
                }
                match *limit {
                    None => "limit: until stopped".into(),
                    Some(l) => format!("limit: {} s left", fixed(l.saturating_duration_since(now).as_secs_f64(), 0)),
                }
            }
            EngineCommand::Focus { block, variant } => {
                let j = match block {
                    None => None,
                    Some(b) => Some(self.job_of(*b, *variant).ok_or_else(|| format!("no block {}:{variant}", b + 1))?),
                };
                *self.focus.lock().unwrap() = j;
                let Some(j) = j else { return Ok("focus off".into()) };
                // A turn it is in now runs on fewer threads: cut it short (after the trials under way) and start again on
                // every thread.
                let r = self.jobs[j].running.load(Ordering::Relaxed);
                let cut = r >= 1 && r < self.s.threads;
                if cut {
                    if let Some(ctl) = self.controls.lock().unwrap().get(&j) {
                        ctl.stop();
                    }
                }
                format!(
                    "focus on {}: every thread from its next turn{}",
                    self.label(j),
                    if cut { " (its current turn is cut short)" } else { "" }
                )
            }
            EngineCommand::Skip { block, variant, on } => {
                let j = self.job_of(*block, *variant).ok_or_else(|| format!("no block {}:{variant}", block + 1))?;
                self.jobs[j].skipped.store(*on, Ordering::Relaxed);
                format!("{} {}", self.label(j), if *on { "skipped" } else { "back in turn" })
            }
            EngineCommand::Lanes(n) => {
                let n = (*n).clamp(1, self.s.threads.max(1) as usize);
                *self.lanes.lock().unwrap() = n;
                format!("lanes: {n}")
            }
            EngineCommand::Critical { rects, w, h } => {
                let corridor = self.s.configs.first().and_then(|c| c.blocks.as_ref()).map_or(4, |b| b.corridor);
                let crit = critical_blocks(rects, *w, *h, corridor, 2);
                let names: Vec<String> = crit.iter().map(|b| (b + 1).to_string()).collect();
                *self.critical.lock().unwrap() = crit;
                format!("blocks setting the factory's size ({w} x {h}): [{}]", names.join(", "))
            }
        })
    }
}

/// Runs the block search until the limit, a stop, or every search is done; [commands] is asked for new commands
/// (id, command) about ten times a second. Every layout found goes to [observer] as it comes.
pub fn run_engine(
    setup: EngineSetup,
    commands: &(dyn Fn() -> Vec<(String, EngineCommand)> + Sync),
    observer: &(dyn Fn(EngineEvent<'_>) + Sync),
) -> EngineOutcome {
    let m = setup.jobs.len();
    let n = setup.bps.len();
    let lanes0 = setup.lanes.clamp(1, setup.threads.max(1) as usize);
    let limit0 = setup.limit;
    let jobs: Vec<JobState> = (0..m)
        .map(|j| JobState {
            best: Mutex::new(setup.initial.get(j).cloned().flatten()),
            running: AtomicI32::new(0),
            spent_ms: AtomicU64::new(0),
            turn_start: Mutex::new(None),
            first_size: Mutex::new(setup.initial.get(j).cloned().flatten().map(|r| (r.w, r.h))),
            better_at: Mutex::new(None),
            skipped: AtomicBool::new(false),
            steps: AtomicI32::new(0),
            stalls: AtomicI32::new(0),
            done: AtomicBool::new(false),
        })
        .collect();
    let e = Engine {
        s: setup,
        t0: Instant::now(),
        n,
        jobs,
        limit: Mutex::new(limit0),
        focus: Mutex::new(None),
        paused: AtomicBool::new(false),
        stopping: AtomicBool::new(false),
        stop_now: AtomicBool::new(false),
        commanded: AtomicBool::new(false),
        lanes: Mutex::new(lanes0),
        critical: Mutex::new(vec![]),
        phase: Mutex::new("first layouts".into()),
        all_first_at: Mutex::new(None),
        controls: Mutex::new(HashMap::new()),
    };
    let say = |msg: &str| observer(EngineEvent::Say(msg));
    // Each job's search observer: its events tagged with the job; improvements become the job's best at once.
    type JobObserver<'o> = Box<dyn Fn(SearchEvent<'_>) + Sync + 'o>;
    let job_observers: Vec<JobObserver<'_>> = (0..m)
        .map(|j| {
            let e = &e;
            Box::new(move |ev: SearchEvent<'_>| {
                if let SearchEvent::Improvement { result, .. } = &ev {
                    *e.jobs[j].best.lock().unwrap() = Some(Arc::new((*result).clone()));
                    *e.jobs[j].better_at.lock().unwrap() = Some(Instant::now());
                    e.jobs[j].first_size.lock().unwrap().get_or_insert((result.w, result.h));
                }
                observer(EngineEvent::Search { job: &e.s.jobs[j], event: &ev });
            }) as JobObserver<'_>
        })
        .collect();
    let searches: Vec<Mutex<Option<Search<'_>>>> = (0..m).map(|_| Mutex::new(None)).collect();
    let far = || Instant::now() + Duration::from_secs(100 * 365 * 86400);

    // One turn of job [j] on [t] threads: one box size, with one or two seeds per thread.
    let turn = |j: usize, t: i32| {
        let job = &e.s.jobs[j];
        let mut slot = searches[j].lock().unwrap();
        let s = slot.get_or_insert_with(|| {
            let init = e.s.initial.get(j).cloned().flatten().map(|r| (*r).clone());
            let mut s = Search::new(
                e.s.data,
                &e.s.configs[j],
                e.s.tuning,
                &e.s.bps[job.block].plan,
                &*job_observers[j],
                None,
                init,
                None,
            );
            s.untimed_endgame = e.s.untimed_endgame;
            e.controls.lock().unwrap().insert(j, s.control());
            s
        });
        // A block without a layout yet may run past the limit until it has one.
        let limit = *e.limit.lock().unwrap();
        let to = if job.variant == 0 && e.best(job.block).is_none() {
            limit.map_or_else(far, |l| l.max(Instant::now() + Duration::from_secs(120)))
        } else {
            limit.unwrap_or_else(far)
        };
        if !e.stopping.load(Ordering::Relaxed) {
            s.control().extend_to(to);
        }
        let before = e.job_best(j);
        let start = Instant::now();
        *e.jobs[j].turn_start.lock().unwrap() = Some(start);
        s.step(t, e.s.seeds.clamp(t, 2 * t));
        e.jobs[j].spent_ms.fetch_add(start.elapsed().as_millis() as u64, Ordering::Relaxed);
        *e.jobs[j].turn_start.lock().unwrap() = None;
        e.jobs[j].steps.store(s.steps, Ordering::Relaxed);
        e.jobs[j].stalls.store(s.stalls, Ordering::Relaxed);
        e.jobs[j].done.store(s.done(), Ordering::Relaxed);
        drop(slot);
        let now = e.job_best(j);
        if let Some(now) = &now {
            let layouts = e.layouts(job.block);
            if !before.as_ref().is_some_and(|b| Arc::ptr_eq(b, now)) && !layouts.is_empty() {
                observer(EngineEvent::Better { block: job.block, layouts: &layouts });
                say(&match &before {
                    None => format!("{}: first layout {} x {}", e.label(j), now.w, now.h),
                    Some(b) => format!("{}: {} x {} (was {} x {})", e.label(j), now.w, now.h, b.w, b.h),
                });
            }
        }
    };

    // What each block has from the start (layouts saved by an earlier run, templates), so its files are written before
    // any turn ends (and stay written if no search beats them).
    for b in 0..n {
        let layouts = e.layouts(b);
        if !layouts.is_empty() {
            observer(EngineEvent::Better { block: b, layouts: &layouts });
        }
    }
    let mut gave_up_all: Vec<usize> = vec![];
    std::thread::scope(|scope| {
        let mut active: HashMap<usize, std::thread::ScopedJoinHandle<'_, ()>> = HashMap::new();
        let mut last_status = Instant::now() - Duration::from_secs(10);
        loop {
            // Finished turns.
            let finished: Vec<usize> = active.iter().filter(|(_, h)| h.is_finished()).map(|(&j, _)| j).collect();
            for j in finished {
                let h = active.remove(&j).unwrap();
                e.jobs[j].running.store(0, Ordering::Relaxed);
                if let Err(p) = h.join() {
                    let why = p
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "no message".into());
                    say(&format!("{}: turn failed ({why}); its search ends", e.label(j)));
                    e.jobs[j].done.store(true, Ordering::Relaxed);
                }
            }
            // Commands.
            for (id, c) in commands() {
                match e.apply(&c, &say) {
                    Ok(msg) => observer(EngineEvent::Command { id: &id, applied: true, message: &msg }),
                    Err(why) => observer(EngineEvent::Command { id: &id, applied: false, message: &why }),
                }
            }
            if e.stop_now.load(Ordering::Relaxed) {
                break;
            }
            // A block whose search gave up without a layout (no size worked): no factory can be stitched, so the run
            // ends once the turns under way finish.
            let gave_up: Vec<usize> = (0..n)
                .filter(|&b| {
                    e.best(b).is_none() && e.job_of(b, 0).is_some_and(|j| e.jobs[j].done.load(Ordering::Relaxed))
                })
                .collect();
            if !gave_up.is_empty() && !e.stopping.load(Ordering::Relaxed) {
                let names: Vec<String> = gave_up.iter().map(|b| format!("block {}", b + 1)).collect();
                say(&format!("{}: no layout at any size; no factory can be stitched, stopping", names.join(", ")));
                gave_up_all = gave_up.clone();
                e.stop_all(false, &say);
            }
            // Every block gets its first layout, even past the limit (the factory needs one of each).
            let all_first = (0..n).all(|b| e.best(b).is_some());
            let all_done =
                (0..m).all(|j| e.jobs[j].done.load(Ordering::Relaxed) || e.jobs[j].skipped.load(Ordering::Relaxed));
            if (e.stopping.load(Ordering::Relaxed) || (e.time_up() && all_first) || (all_done && all_first))
                && active.is_empty()
            {
                break;
            }
            if all_first && *e.phase.lock().unwrap() == "first layouts" {
                *e.phase.lock().unwrap() = "refining".into();
                *e.all_first_at.lock().unwrap() = Some(Instant::now());
                if e.s.first_only {
                    say(&format!("every block has a layout; refining them for {} s", e.s.refine.as_secs()));
                } else {
                    say("every block has a layout; the factory can be stitched");
                }
            }
            // First factory wanted: after the refining time, the block search ends.
            if e.s.first_only && !e.stopping.load(Ordering::Relaxed) {
                if let Some(at) = *e.all_first_at.lock().unwrap() {
                    if at.elapsed() >= e.s.refine {
                        say("refining time over: the block search ends");
                        e.stop_all(false, &say);
                    }
                }
            }
            // New turns on free lanes; a focused job gets every thread.
            let overdue = e.first_layouts_overdue();
            if overdue && (e.focus.lock().unwrap().is_some() || e.paused.load(Ordering::Relaxed)) {
                *e.focus.lock().unwrap() = None;
                e.paused.store(false, Ordering::Relaxed);
                say("time is up: focus and pause end so every block gets its first layout");
            }
            if overdue {
                for b in 0..n {
                    if let Some(j) = e.job_of(b, 0) {
                        if e.jobs[j].skipped.load(Ordering::Relaxed) && e.best(b).is_none() {
                            e.jobs[j].skipped.store(false, Ordering::Relaxed);
                            say(&format!("{} has no layout yet; it runs after all", e.label(j)));
                        }
                    }
                }
            }
            if !e.paused.load(Ordering::Relaxed) && !e.stopping.load(Ordering::Relaxed) && (!e.time_up() || !all_first)
            {
                let focus = *e.focus.lock().unwrap();
                let lanes = if focus.is_some() { 1 } else { *e.lanes.lock().unwrap() };
                loop {
                    let focus_waiting = focus
                        .is_some_and(|f| !active.contains_key(&f) && e.jobs[f].running.load(Ordering::Relaxed) == 0);
                    if !(active.len() < lanes || focus_waiting) {
                        break;
                    }
                    let Some(j) = e
                        .next()
                        .filter(|&j| !e.time_up() || (e.s.jobs[j].variant == 0 && e.best(e.s.jobs[j].block).is_none()))
                    else {
                        break;
                    };
                    let threads = e.s.threads.max(1);
                    let t = if focus == Some(j) {
                        threads
                    } else {
                        (threads / lanes as i32 + if (active.len() as i32) < threads % lanes as i32 { 1 } else { 0 })
                            .max(1)
                    };
                    e.jobs[j].running.store(t, Ordering::Relaxed);
                    let turn = &turn;
                    active.insert(j, scope.spawn(move || turn(j, t)));
                    if focus == Some(j) {
                        break;
                    }
                }
            }
            if last_status.elapsed() >= Duration::from_secs(1) {
                last_status = Instant::now();
                observer(EngineEvent::Status(&e.status()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        for c in e.controls.lock().unwrap().values() {
            c.stop();
        }
        for (_, h) in active.drain() {
            let _ = h.join();
        }
    });
    *e.phase.lock().unwrap() = "done".into();
    observer(EngineEvent::Status(&e.status()));
    EngineOutcome {
        layouts: (0..n).map(|b| e.layouts(b)).collect(),
        gave_up: gave_up_all,
        stopped: e.commanded.load(Ordering::Relaxed),
    }
}
