//! Port of src/main/kotlin/search/Search.kt: stage 5. Binary search on the box size, K seeds per size in parallel,
//! warm starts from the best placement so far, and every improvement reported as it comes. A longer run never gives a
//! worse result.
//!
//! The search writes no files: what the Kotlin version wrote (log lines, attempts.tsv rows, the best layout) goes to an
//! observer as [SearchEvent]s, and the run folder keeps them (see the phases). It runs as steps (one box size and its
//! seeds per step), so a caller can interleave several searches, stop one between steps, or move its deadline from
//! another thread ([SearchControl]).

use crate::config::{RunConfiguration, Tuning};
use crate::data::RootData;
use crate::geom::Kind;
use crate::place::{port_candidates, Placement};
use crate::plan::ProductionPlan;
use crate::search::trial::{run_trial, AttemptSummary, TrialEvent, TrialResult, TrialSetup};
use crate::util::fmt::{fixed, java_double};
use crate::util::{jround, kotlin_list};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A new best layout: when (ms into the search), its box, score and entity counts, and its seed.
#[derive(Clone, Debug, PartialEq)]
pub struct Improvement {
    pub elapsed_ms: i64,
    pub w: i32,
    pub h: i32,
    pub score: f64,
    pub belts: usize,
    pub undergrounds: usize,
    pub inserters: usize,
    pub seed: i64,
}

pub struct SearchResult {
    pub best: Option<TrialResult>,
    pub improvements: Vec<Improvement>,
    pub trials: usize,
    pub log: Vec<String>,
}

/// What a search reports as it goes.
pub enum SearchEvent<'e> {
    /// A progress line ("[   12.3s] size 20 (20x20): 3/4 seeds succeeded"), as written to log.txt.
    Say(&'e str),
    /// A stage of a running trial (its box and seed): placements, routing runs, the layout.
    Stage { w: i32, h: i32, seed: i64, event: &'e TrialEvent<'e> },
    /// A trial finished, its try number at its box, and its attempts.tsv row (tab-separated, no newline).
    Trial { result: &'e TrialResult, attempt: i32, row: &'e str },
    /// A new best layout (the [n]th improvement).
    Improvement { n: usize, result: &'e TrialResult, improvement: &'e Improvement },
}

/// The header of the attempts.tsv rows in [SearchEvent::Trial].
pub const ATTEMPTS_HEADER: &str =
    "elapsed_s\tw\th\tseed\tstage\tseconds\trouting_runs\tconflicts\tunrouted\tscore\twhere";

/// Steering a search from outside: its deadline, which [SearchControl::stop] or [SearchControl::extend_to] move.
pub struct SearchControl {
    deadline: Mutex<Instant>,
}

impl SearchControl {
    pub fn new(deadline: Instant) -> Arc<SearchControl> {
        Arc::new(SearchControl { deadline: Mutex::new(deadline) })
    }
    pub fn deadline(&self) -> Instant {
        *self.deadline.lock().unwrap()
    }
    /// A factory run whose limit changed.
    pub fn extend_to(&self, t: Instant) {
        *self.deadline.lock().unwrap() = t;
    }
    /// Stop: trials running now finish their current stage loop by their own deadline checks; no new ones start.
    pub fn stop(&self) {
        self.extend_to(Instant::now());
    }
    fn time_left(&self) -> bool {
        Instant::now() < self.deadline()
    }
}

/// Every box tried so far: tries, successes, best score and the closest failure.
struct SizeStats {
    w: i32,
    h: i32,
    tries: i32,
    ok: i32,
    best_score: f64,
    closest_weight: i32,
    closest: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Start,
    Grow,
    Binary,
    Extra,
    Done,
}

/// Ready-made layouts for the plan (see blocks templates); notes say why there are none.
pub type TemplateFn<'a> = Box<dyn Fn(&mut dyn FnMut(String)) -> Result<Vec<TrialResult>, String> + Send + Sync + 'a>;

pub struct Search<'a> {
    data: &'a RootData,
    config: &'a RunConfiguration,
    tuning: &'a Tuning,
    plan: &'a ProductionPlan,
    observer: &'a (dyn Fn(SearchEvent<'_>) + Sync),
    /// A placement to start from until the search has a success of its own (it is refined, not re-annealed).
    start_from: Option<Placement>,
    /// Start from a ready-made layout where one fits the plan (a single block's search).
    templates: Option<TemplateFn<'a>>,
    /// The router's endgame without a work budget, as the parity goldens were taken (tests only).
    pub untimed_endgame: bool,
    start: Instant,
    control: Arc<SearchControl>,
    log: Vec<String>,
    improvements: Vec<Improvement>,
    best: Option<TrialResult>,
    best_is_template: bool,
    trials: usize,
    /// Seeds used so far per size, so every retry at a size gets fresh ones.
    seeds_used: HashMap<i32, i32>,
    history: IndexMap<(i32, i32), SizeStats>,
    /// Set by [Search::try_size]: the last size was cut short (deadline) before all its seeds ran and none succeeded.
    inconclusive: bool,
    phase: Phase,
    hi: i32,
    lo: i32,
    s_lo: i32,
    grow_round: i32,
    extra_round: i32,
    end_reason: String,
    /// Steps in a row at the smallest size so far that found nothing smaller or better.
    pub stalls: i32,
    /// Steps taken.
    pub steps: i32,
}

impl<'a> Search<'a> {
    /// A search; [initial] is a finished layout to refine (a resumed block): the search starts from its size and tries
    /// smaller.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        data: &'a RootData,
        config: &'a RunConfiguration,
        tuning: &'a Tuning,
        plan: &'a ProductionPlan,
        observer: &'a (dyn Fn(SearchEvent<'_>) + Sync),
        start_from: Option<Placement>,
        initial: Option<TrialResult>,
        templates: Option<TemplateFn<'a>>,
    ) -> Self {
        let start = Instant::now();
        let deadline = start + Duration::from_secs_f64(config.search.time_budget_s.max(0.0));
        Search {
            data,
            config,
            tuning,
            plan,
            observer,
            start_from,
            templates,
            untimed_endgame: false,
            start,
            control: SearchControl::new(deadline),
            log: vec![],
            improvements: vec![],
            best: initial,
            best_is_template: false,
            trials: 0,
            seeds_used: HashMap::new(),
            history: IndexMap::new(),
            inconclusive: false,
            phase: Phase::Start,
            hi: 0,
            lo: 0,
            s_lo: 0,
            grow_round: 0,
            extra_round: 0,
            end_reason: String::new(),
            stalls: 0,
            steps: 0,
        }
    }

    /// The handle that stops the search or moves its deadline, from any thread.
    pub fn control(&self) -> Arc<SearchControl> {
        self.control.clone()
    }

    pub fn best(&self) -> Option<&TrialResult> {
        self.best.as_ref()
    }

    pub fn improvements(&self) -> &[Improvement] {
        &self.improvements
    }

    fn elapsed_s(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    fn item(&self, net: i32) -> String {
        if net >= 0 {
            if let Some(n) = self.plan.nets.get(net as usize) {
                return n.item.clone();
            }
        }
        format!("net {}", net)
    }

    /// "copper-plate x6 near (0,5)": conflict tiles grouped by the items that meet there, largest groups first.
    fn hotspots(&self, s: &AttemptSummary) -> String {
        let mut groups: IndexMap<String, Vec<crate::geom::Tile>> = IndexMap::new();
        for (t, nets) in &s.hotspots {
            let mut items: Vec<String> = Vec::new();
            for n in nets {
                let i = self.item(*n);
                if !items.contains(&i) {
                    items.push(i);
                }
            }
            items.sort();
            let key = if items.is_empty() { "?".to_string() } else { items.join("/") };
            groups.entry(key).or_default().push(*t);
        }
        let mut entries: Vec<(String, Vec<crate::geom::Tile>)> = groups.into_iter().collect();
        entries.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
        entries
            .iter()
            .take(3)
            .map(|(items, tiles)| format!("{} x{} near ({},{})", items, tiles.len(), tiles[0].x, tiles[0].y))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn weight(&self, s: &AttemptSummary) -> i32 {
        s.overuse + self.tuning.route.unrouted_penalty * s.failed_nets.len() as i32
    }

    fn distinct_items(&self, nets: &[i32]) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for n in nets {
            let i = self.item(*n);
            if !out.contains(&i) {
                out.push(i);
            }
        }
        out
    }

    /// One trial in a few words: how it ended, and for a failure how close it came and where.
    fn describe(&self, r: &TrialResult) -> String {
        let secs = format!("{}s", fixed(r.millis as f64 / 1000.0, 1));
        let runs = r
            .summary
            .as_ref()
            .map(|s| format!(", {} routing run{}", s.rounds, if s.rounds == 1 { "" } else { "s" }))
            .unwrap_or_default();
        match r.stage.as_str() {
            "ok" => format!("ok in {}{}, score {}", secs, runs, fixed(r.score, 1)),
            "route" => {
                let closest = r
                    .summary
                    .as_ref()
                    .map(|s| {
                        format!(
                            "; closest: {} conflicts{}{}",
                            s.overuse,
                            if s.failed_nets.is_empty() {
                                String::new()
                            } else {
                                format!(", unrouted {}", kotlin_list(self.distinct_items(&s.failed_nets)))
                            },
                            if s.hotspots.is_empty() { String::new() } else { format!(" ({})", self.hotspots(s)) }
                        )
                    })
                    .unwrap_or_default();
                format!("no route in {}{}{}", secs, runs, closest)
            }
            "placement" => "the machines do not fit".to_string(),
            "crash" => format!("crashed: {}", r.notes.first().map(|n| n.as_str()).unwrap_or("?")),
            _ => format!(
                "routed in {} but {} failed: {}",
                secs,
                r.stage,
                r.errors
                    .iter()
                    .take(2)
                    .map(|e| format!("{} at ({},{}) {}", e.type_, e.tile.x, e.tile.y, e.message))
                    .collect::<Vec<_>>()
                    .join("; ")
            ),
        }
    }

    /// Records a finished trial: a progress line, its attempts.tsv row, and the box's history.
    fn report(&mut self, r: &TrialResult, attempt: i32) {
        if self.config.search.verbose {
            self.say(&format!("  {}x{} try {}: {}", r.w, r.h, attempt, self.describe(r)));
        }
        let s = r.summary.as_ref();
        let row = [
            fixed(self.elapsed_s(), 1),
            r.w.to_string(),
            r.h.to_string(),
            r.seed.to_string(),
            r.stage.clone(),
            fixed(r.millis as f64 / 1000.0, 1),
            s.map(|s| s.rounds).unwrap_or(0).to_string(),
            s.map(|s| s.overuse.to_string()).unwrap_or_default(),
            s.map(|s| self.distinct_items(&s.failed_nets).join(",")).unwrap_or_default(),
            if r.success { fixed(r.score, 1) } else { String::new() },
            if r.success {
                String::new()
            } else if r.stage == "route" {
                s.map(|s| self.hotspots(s)).unwrap_or_default()
            } else {
                r.errors.iter().take(2).map(|e| format!("{} ({},{})", e.type_, e.tile.x, e.tile.y)).collect::<Vec<_>>().join("; ")
            },
        ]
        .join("\t");
        (self.observer)(SearchEvent::Trial { result: r, attempt, row: &row });
        let wgt = if r.stage == "route" { s.map(|s| self.weight(s)) } else { None };
        let described = if r.success { String::new() } else { self.describe(r) };
        let h = self.history.entry((r.w, r.h)).or_insert_with(|| SizeStats {
            w: r.w,
            h: r.h,
            tries: 0,
            ok: 0,
            best_score: f64::MAX,
            closest_weight: i32::MAX,
            closest: String::new(),
        });
        h.tries += 1;
        if r.success {
            h.ok += 1;
            h.best_score = h.best_score.min(r.score);
        } else {
            let wgt = wgt.unwrap_or(i32::MAX - 1);
            if wgt < h.closest_weight || h.closest.is_empty() {
                h.closest_weight = wgt;
                h.closest = match described.split_once("; closest: ") {
                    Some((_, after)) => after.to_string(),
                    None => described,
                };
            }
        }
    }

    /// The boxes tried so far, smallest first: tries, successes, and the best result or closest miss.
    fn say_history(&mut self) {
        let mut rows: Vec<String> = Vec::new();
        let mut hs: Vec<&SizeStats> = self.history.values().collect();
        hs.sort_by_key(|h| h.w * h.h);
        for h in hs {
            rows.push(format!(
                "  {}x{}: {} tries, {} ok, {}",
                h.w,
                h.h,
                h.tries,
                h.ok,
                if h.ok > 0 { format!("best score {}", fixed(h.best_score, 1)) } else { format!("closest {}", h.closest) }
            ));
        }
        self.say("history (box: tries, successes, best or closest):");
        for r in rows {
            self.say(&r);
        }
    }

    /// The plan in a few lines: machines per recipe, and per item its rate, inserters, belts and port.
    fn say_plan(&mut self, w: i32, h: i32) {
        let plan = self.plan;
        let mut counts: IndexMap<String, i32> = IndexMap::new();
        for m in &plan.machines {
            *counts.entry(format!("{} ({})", m.recipe, m.machine)).or_insert(0) += 1;
        }
        let mut cs: Vec<(String, i32)> = counts.into_iter().collect();
        cs.sort_by(|a, b| b.1.cmp(&a.1));
        self.say(&format!(
            "plan: {} machines: {}",
            plan.machines.len(),
            cs.iter().map(|(k, v)| format!("{}x {}", v, k)).collect::<Vec<_>>().join(", ")
        ));
        self.say(&format!("  {:<26} {:>8} {:>9} {:>5}  {}", "item", "rate/s", "inserters", "belts", "port"));
        let visits_of = |n: &crate::plan::Net| -> i32 { plan.net_terminals(n).filter(|t| t.machine.is_some()).map(|t| t.k).sum() };
        let mut nets: Vec<&crate::plan::Net> = plan.nets.iter().collect();
        nets.sort_by(|a, b| visits_of(b).cmp(&visits_of(a)));
        let max_visits = self.tuning.route.max_chain_visits;
        let mut lines = Vec::new();
        for n in nets {
            let visits = visits_of(n);
            let ports: Vec<&crate::plan::Port> =
                plan.net_terminals(n).filter_map(|t| t.port.map(|p| &plan.ports[p as usize])).collect();
            let port = ports
                .iter()
                .map(|p| {
                    let tiles = port_candidates(&p.specs, w, h, true).len() as i32;
                    let opt = |v: Option<i32>| v.map(|x| x.to_string()).unwrap_or_else(|| "null".to_string());
                    let wher = p
                        .specs
                        .iter()
                        .map(|s| match &s.edge {
                            Some(e) => format!(
                                "{}{}",
                                e,
                                if s.from.is_some() || s.to.is_some() {
                                    format!(
                                        " {}..{}",
                                        s.from.unwrap_or(0),
                                        s.to.map(|t| t.to_string()).unwrap_or_else(|| "end".to_string())
                                    )
                                } else {
                                    String::new()
                                }
                            ),
                            None => format!("({},{})", opt(s.x), opt(s.y)),
                        })
                        .collect::<Vec<_>>()
                        .join(",");
                    format!(
                        "{}{}, {} tile{}{}",
                        if p.output { "out " } else { "in " },
                        wher,
                        tiles,
                        if tiles == 1 { "" } else { "s" },
                        if !n.fluid && visits > max_visits * tiles {
                            format!(
                                " -> {} belt{} with splitter branches (more than {} inserters per belt)",
                                tiles,
                                if tiles == 1 { "" } else { "s" },
                                max_visits
                            )
                        } else {
                            String::new()
                        }
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            lines.push(format!(
                "  {:<26} {:>8} {:>9} {:>5}  {}",
                format!("{}{}", n.item, if n.fluid { " (fluid)" } else { "" }),
                fixed(n.flow, 2),
                if n.fluid { "-".to_string() } else { visits.to_string() },
                if n.fluid { "-".to_string() } else { n.belt_count.to_string() },
                port
            ));
        }
        for l in lines {
            self.say(&l);
        }
    }

    /// Box for size parameter [s]: aspect ratio, or a fixed width (height) with the other side carrying the area.
    pub fn box_of(&self, s: i32) -> (i32, i32) {
        let b = &self.config.box_;
        if let Some(w) = b.fixed_width {
            return (w, 3.max((s as f64 * s as f64 / w as f64).ceil() as i32));
        }
        if let Some(h) = b.fixed_height {
            return (3.max((s as f64 * s as f64 / h as f64).ceil() as i32), h);
        }
        let r = b.aspect.sqrt();
        (3.max(jround(s as f64 * r)), 3.max(jround(s as f64 / r)))
    }

    fn say(&mut self, msg: &str) {
        let line = format!("[{:>7}s] {}", fixed(self.elapsed_s(), 1), msg);
        (self.observer)(SearchEvent::Say(&line));
        self.log.push(line);
    }

    fn better(t: &TrialResult, than: Option<&TrialResult>) -> bool {
        match than {
            None => true,
            Some(b) => t.area() < b.area() || (t.area() == b.area() && t.score < b.score - 1e-9),
        }
    }

    /// Records a successful trial if it improves on the best (area first, then score) and reports it.
    fn offer(&mut self, t: TrialResult, template: bool) {
        if !t.success || !Self::better(&t, self.best.as_ref()) {
            return;
        }
        let l = t.layout.as_ref().expect("a layout");
        let imp = Improvement {
            elapsed_ms: self.start.elapsed().as_millis() as i64,
            w: t.w,
            h: t.h,
            score: t.score,
            belts: l.count(Kind::Belt),
            undergrounds: l.count(Kind::UgIn) + l.count(Kind::UgOut),
            inserters: l.count(Kind::Inserter),
            seed: t.seed,
        };
        self.improvements.push(imp.clone());
        let n = self.improvements.len();
        (self.observer)(SearchEvent::Improvement { n, result: &t, improvement: &imp });
        if self.config.search.stop_after > 0 && n >= self.config.search.stop_after as usize {
            self.control.stop();
        }
        self.say(&format!(
            "improvement #{}: {}x{} score {} (belts {}, undergrounds {}, inserters {}, seed {})",
            n,
            t.w,
            t.h,
            fixed(t.score, 1),
            imp.belts,
            imp.undergrounds,
            imp.inserters,
            t.seed
        ));
        self.best = Some(t);
        self.best_is_template = template;
    }

    /// Runs [seeds] fresh seeds at size [s] on [threads] threads; true if any succeeded.
    fn try_size(&mut self, s: i32, seeds: i32, threads: i32) -> bool {
        let (w, h) = self.box_of(s);
        let offset = *self.seeds_used.get(&s).unwrap_or(&0);
        self.seeds_used.insert(s, offset + seeds);
        // (Not a template's placement: its machines stand in a column of another shape.)
        let warm: Option<Placement> = if self.best.is_some() && !self.best_is_template {
            self.best.as_ref().and_then(|b| b.placement.clone())
        } else {
            self.start_from.clone()
        };
        let warm_t0 = self.best.as_ref().map(|b| b.anneal_t0);
        let base_seed = self.config.search.seed;
        let seed_of = |k: i32| base_seed.wrapping_mul(1_000_003).wrapping_add(s as i64 * 1009).wrapping_add((k + offset) as i64);
        let n = seeds.max(0) as usize;
        let mut results: Vec<Option<TrialResult>> = (0..n).map(|_| None).collect();
        let next = AtomicUsize::new(0);
        // Workers send each trial as it finishes; this thread reports it right away (the search's own state stays on
        // this thread) and keeps the results in seed order.
        let (tx, rx) = std::sync::mpsc::channel::<(usize, TrialResult)>();
        let (data, plan, config, tuning) = (self.data, self.plan, self.config, self.tuning);
        let observer = self.observer;
        let control = self.control.clone();
        let untimed = self.untimed_endgame;
        std::thread::scope(|sc| {
            for _ in 0..threads.clamp(1, (n as i32).max(1)) {
                let tx = tx.clone();
                let (next, control, warm) = (&next, &control, warm.as_ref());
                sc.spawn(move || loop {
                    let k = next.fetch_add(1, Ordering::SeqCst);
                    if k >= n {
                        break;
                    }
                    // Past the deadline: the remaining seeds are skipped (the size is then inconclusive).
                    if !control.time_left() {
                        continue;
                    }
                    let seed = seed_of(k as i32);
                    let mut setup = TrialSetup::new(data, plan, config, tuning, w, h, seed);
                    setup.warm = warm;
                    setup.warm_t0 = warm_t0;
                    setup.deadline = Some(control.deadline());
                    setup.untimed_endgame = untimed;
                    // A trial that panics (a bug) is a failed trial: the search goes on, and says why.
                    let started = Instant::now();
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run_trial(&setup, &mut |e| observer(SearchEvent::Stage { w, h, seed, event: &e }))
                    }))
                    .unwrap_or_else(|p| crashed(w, h, seed, started, &p));
                    if tx.send((k, r)).is_err() {
                        break;
                    }
                });
            }
            drop(tx);
            for (k, r) in rx.iter() {
                self.report(&r, offset + k as i32 + 1);
                results[k] = Some(r);
            }
        });
        let results: Vec<TrialResult> = results.into_iter().flatten().collect();
        self.inconclusive = results.len() < n && !results.iter().any(|r| r.success);
        self.trials += results.len();
        let ok = results.iter().filter(|r| r.success).count();
        let mut failures: IndexMap<String, i32> = IndexMap::new();
        for r in results.iter().filter(|r| !r.success) {
            *failures.entry(r.stage.clone()).or_insert(0) += 1;
        }
        let total = results.len();
        for r in results {
            self.offer(r, false);
        }
        let fails = if failures.is_empty() {
            String::new()
        } else {
            format!(", failures {{{}}}", failures.iter().map(|(k, v)| format!("{}={}", k, v)).collect::<Vec<_>>().join(", "))
        };
        self.say(&format!("size {} ({}x{}): {}/{} seeds succeeded{}", s, w, h, ok, total, fails));
        self.say_history();
        ok > 0
    }

    /// The size parameter whose box holds [t]'s layout at the configured aspect.
    fn size_of(&self, t: &TrialResult) -> i32 {
        let mut s = 3.max(jround((t.w as f64 * t.h as f64).sqrt()));
        loop {
            let (w, h) = self.box_of(s);
            if w * h >= t.w * t.h {
                return s;
            }
            s += 1;
        }
    }

    fn begin(&mut self) {
        let area = self.plan.total_machine_area() + self.config.reserved.iter().map(|r| r.w * r.h).sum::<i32>();
        let cap = self.config.box_.max_size;
        let estimate = 3.max((area as f64 * self.tuning.search.area_factor).sqrt().ceil() as i32);
        self.hi = cap.unwrap_or(i32::MAX).min(self.config.box_.start_size.or(cap).unwrap_or(2 * estimate));
        self.s_lo = estimate.min(self.hi);
        let k = self.config.search.seeds_per_size;
        let msg = format!(
            "machines {}, machine area {}, s_lo {}, start {}{}, budget {}s, {} seeds x {} threads",
            self.plan.machines.len(),
            area,
            self.s_lo,
            self.hi,
            cap.map(|c| format!(", max {}", c)).unwrap_or_default(),
            java_double(self.config.search.time_budget_s),
            k,
            self.config.search.threads
        );
        self.say(&msg);
        let (w, h) = self.box_of(self.hi);
        self.say_plan(w, h);
        let t = if self.best.is_none() && self.templates.is_some() { self.template() } else { None };
        if let Some(b) = &self.best {
            // Refining a finished layout: from its size, try smaller.
            let (bw, bh) = (b.w, b.h);
            self.hi = self.size_of(b);
            self.s_lo = self.s_lo.min(self.hi);
            let hi = self.hi;
            self.say(&format!("refining a {}x{} layout (size {})", bw, bh, hi));
            self.phase = Phase::Extra;
        } else if let Some(t) = t {
            // A ready-made layout: the best so far; the search looks below its size.
            let first = t.notes.first().cloned().unwrap_or_else(|| "template".to_string());
            self.say(&format!("{}: {}x{}; searching smaller boxes", first, t.w, t.h));
            self.hi = self.size_of(&t);
            // (Below the area estimate too, if the column beats it: the boxes just under it.)
            self.s_lo = self.s_lo.min(self.hi - 1);
            self.lo = self.s_lo;
            self.offer(t, true);
            self.phase = Phase::Binary;
        } else {
            self.phase = Phase::Grow;
        }
    }

    /// The smallest ready-made layout for the plan the box settings allow, or none.
    fn template(&mut self) -> Option<TrialResult> {
        let c = self.config;
        if c.test_mode
            || !c.reserved.is_empty()
            || !c.forbidden_tiles.is_empty()
            || c.box_.fixed_width.is_some()
            || c.box_.fixed_height.is_some()
        {
            return None;
        }
        let mut notes: Vec<String> = Vec::new();
        let ts = match (self.templates.as_ref().unwrap())(&mut |n| notes.push(n)) {
            Ok(ts) => ts,
            Err(e) => {
                self.say(&format!("template failed with {}", e));
                vec![]
            }
        };
        // Mixed jobs have none; say why only where the job has one recipe.
        let recipes: std::collections::HashSet<&String> = self.plan.machines.iter().map(|m| &m.recipe).collect();
        if ts.is_empty() && recipes.len() == 1 {
            for n in &notes {
                self.say(&format!("({})", n));
            }
        }
        let cap = c.box_.max_size.map(|m| self.box_of(m));
        let mut best: Option<TrialResult> = None;
        for t in ts {
            if cap.is_none_or(|(w, h)| t.w * t.h <= w * h) && best.as_ref().is_none_or(|b| t.area() < b.area()) {
                best = Some(t);
            }
        }
        best
    }

    pub fn done(&self) -> bool {
        self.phase == Phase::Done
    }

    /// The box size parameter of the smallest success so far (0 before the first).
    pub fn best_size(&self) -> i32 {
        if self.best.is_none() {
            0
        } else {
            self.hi
        }
    }

    /// One step: one box size with K seeds on [threads] threads. 1. Upper bound: grow gently until a size succeeds,
    /// with several seed rounds per size first (a failed size usually means routing dead ends other seeds avoid;
    /// doubling the box gives sparse layouts). 2. Binary search between s_lo and the smallest success. 3. Extra seeds
    /// at the smallest feasible size and the one below. False when there is nothing left to do.
    pub fn step(&mut self, threads: i32, seeds: i32) -> bool {
        // At least one seed per thread, so no thread waits while others work.
        let k = seeds.max(threads);
        let cap = self.config.box_.max_size;
        if self.phase == Phase::Start {
            self.begin();
        }
        if !self.control.time_left() {
            return false;
        }
        self.steps += 1;
        match self.phase {
            Phase::Grow => {
                let hi = self.hi;
                if self.try_size(hi, k, threads) {
                    self.lo = self.s_lo;
                    self.phase = Phase::Binary;
                    if self.lo >= self.hi {
                        self.close_interval();
                    }
                } else if self.inconclusive {
                    // Cut short: says nothing about this size.
                } else {
                    self.grow_round += 1;
                    if self.grow_round >= self.tuning.search.grow_rounds.max(1) {
                        self.grow_round = 0;
                        if cap.is_some_and(|c| self.hi >= c) {
                            // At the largest allowed size: keep trying new seeds.
                        } else if cap.is_none() && self.hi >= 8 * self.s_lo {
                            let hi = self.hi;
                            self.say(&format!("no success up to size {}", hi));
                            self.end("no feasible size found");
                        } else {
                            self.hi = cap
                                .unwrap_or(i32::MAX)
                                .min((self.hi + 1).max((self.hi as f64 * self.tuning.search.grow_factor).ceil() as i32));
                        }
                    }
                }
            }
            Phase::Binary => {
                let mid = (self.lo + self.hi) / 2;
                if self.try_size(mid, k, threads) {
                    self.hi = mid;
                } else if !self.inconclusive {
                    self.lo = mid + 1;
                }
                if self.lo >= self.hi {
                    self.close_interval();
                }
            }
            Phase::Extra => {
                let before = self.improvements.len();
                let hi = self.hi;
                if hi > self.s_lo && self.try_size(hi - 1, k, threads) {
                    self.hi -= 1;
                } else if self.control.time_left() && !self.pointless(hi) {
                    self.try_size(hi, k, threads);
                }
                self.stalls = if self.improvements.len() != before {
                    0
                } else if self.inconclusive {
                    self.stalls
                } else {
                    self.stalls + 1
                };
                self.extra_round += 1;
                if self.extra_round > self.tuning.search.extra_rounds {
                    self.end("extra seed rounds done");
                }
            }
            _ => {}
        }
        self.phase != Phase::Done
    }

    /// A box of size [s] is larger than the best layout (a template's): nothing found there could replace it.
    fn pointless(&self, s: i32) -> bool {
        self.best.as_ref().is_some_and(|b| {
            let (w, h) = self.box_of(s);
            w * h > b.area()
        })
    }

    fn close_interval(&mut self) {
        let hi = self.hi;
        self.say(&format!("search interval closed at size {}", hi));
        self.phase = Phase::Extra;
    }

    fn end(&mut self, reason: &str) {
        self.end_reason = reason.to_string();
        self.phase = Phase::Done;
    }

    /// Runs the search to its end (or its deadline).
    pub fn run(&mut self) -> SearchResult {
        let threads = self.config.search.threads;
        let seeds = self.config.search.seeds_per_size.max(threads);
        while self.step(threads, seeds) {}
        if self.phase == Phase::Start {
            self.begin();
        }
        let reason = if !self.end_reason.is_empty() {
            self.end_reason.clone()
        } else if self.best.is_none() && self.phase == Phase::Grow {
            "no feasible size found".to_string()
        } else {
            "time budget spent".to_string()
        };
        self.finish(&reason)
    }

    /// The result so far (a stepped search's caller finishes it this way).
    pub fn result(&mut self) -> SearchResult {
        let reason = if !self.end_reason.is_empty() {
            self.end_reason.clone()
        } else if self.control.time_left() {
            "stopped".to_string()
        } else {
            "time budget spent".to_string()
        };
        self.finish(&reason)
    }

    fn finish(&mut self, reason: &str) -> SearchResult {
        let best = self
            .best
            .as_ref()
            .map(|b| format!("{}x{} score {}", b.w, b.h, fixed(b.score, 1)))
            .unwrap_or_else(|| "none".to_string());
        let trials = self.trials;
        self.say(&format!("done: {} after {} trials; best {}", reason, trials, best));
        SearchResult { best: self.best.clone(), improvements: self.improvements.clone(), trials, log: self.log.clone() }
    }
}

/// A trial that panicked, as a failed one (stage "crash", the panic's message in its notes).
fn crashed(w: i32, h: i32, seed: i64, started: Instant, p: &Box<dyn std::any::Any + Send>) -> TrialResult {
    let msg = p
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_else(|| "a panic".to_string());
    TrialResult {
        success: false,
        w,
        h,
        seed,
        layout: None,
        placement: None,
        errors: vec![],
        route: None,
        score: f64::MAX,
        stage: "crash".to_string(),
        anneal_t0: 0.0,
        millis: started.elapsed().as_millis() as i64,
        notes: vec![format!("the trial panicked: {}", msg)],
        sources: vec![],
        outputs: vec![],
        summary: None,
        heat_ports: vec![],
    }
}


/// Where the block's inputs and outputs are, for connecting it (ports.json): box-relative tiles (the blueprint's own
/// coordinates; a tile's centre is x + 0.5), the box edge, the item and its rate, and for two items sharing an input
/// belt, the lane each arrives on.
pub fn port_manifest(t: &TrialResult) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    let edge = |x: i32, y: i32| -> &'static str {
        if x <= 0 {
            "west"
        } else if x >= t.w - 1 {
            "east"
        } else if y <= 0 {
            "north"
        } else if y >= t.h - 1 {
            "south"
        } else {
            "inside"
        }
    };
    let sources = if t.sources.is_empty() { t.route.as_ref().map(|r| r.sources.as_slice()).unwrap_or(&[]) } else { &t.sources };
    let outputs = if t.outputs.is_empty() { t.route.as_ref().map(|r| r.outputs.as_slice()).unwrap_or(&[]) } else { &t.outputs };
    let inputs: Vec<Value> = sources
        .iter()
        .map(|s| {
            let mut o = Map::new();
            o.insert("item".into(), json!(s.item));
            o.insert("rate".into(), json!(s.rate));
            o.insert("fluid".into(), json!(s.fluid));
            o.insert("x".into(), json!(s.tile.x));
            o.insert("y".into(), json!(s.tile.y));
            o.insert("edge".into(), json!(edge(s.tile.x, s.tile.y)));
            // A shared belt: which lane this item arrives on, looking along the belt into the block.
            if s.lane >= 0 {
                o.insert("lane".into(), json!(if s.lane == 0 { "left" } else { "right" }));
            }
            Value::Object(o)
        })
        .collect();
    let outs: Vec<Value> = outputs
        .iter()
        .map(|o| {
            json!({"item": o.item, "rate": o.rate, "fluid": o.fluid, "x": o.tile.x, "y": o.tile.y, "edge": edge(o.tile.x, o.tile.y)})
        })
        .collect();
    let mut m = Map::new();
    m.insert("box".into(), json!({"w": t.w, "h": t.h}));
    m.insert("inputs".into(), Value::Array(inputs));
    m.insert("outputs".into(), Value::Array(outs));
    // Aquilo: where heat must be brought in (heat pipe tiles on the ring).
    if !t.heat_ports.is_empty() {
        m.insert(
            "heat_ports".into(),
            Value::Array(t.heat_ports.iter().map(|p| json!({"x": p.x, "y": p.y, "edge": edge(p.x, p.y)})).collect()),
        );
    }
    Value::Object(m)
}
