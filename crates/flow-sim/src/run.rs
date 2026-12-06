//! A run of the model: the World and its flow cells set up from a model document and the run's options, stepped
//! from the export's tick to the end of the check's measured window (or for a number of game hours), and the
//! report: pack crafts by game hour, the measured rate at the ports against the plan, each recipe's crafts against
//! its plan with the statuses its machines spent their time in. (Was the body of the flow-sim binary; the binary
//! is now src/main.rs on top of this.)

use crate::cells::Cells;
use crate::diag;
use crate::load;
use crate::sim::World;
use crate::world::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// How a run goes (the binary's command-line options).
#[derive(Clone, Debug)]
pub struct Options {
    /// Game hours from the export's tick; none: to the end of the check's measured window.
    pub hours: Option<f64>,
    /// Ticks a step.
    pub dt: u64,
    /// The inserters' shuffle and random products start from this (one seed gives one run).
    pub seed: Option<u64>,
    /// Settings of every flow cell (`--set k=v`): true, false or a number.
    pub set: Vec<(String, Value)>,
    /// Loop starters while measuring too, no seed-stop (`--seed-through`).
    pub seed_through: bool,
    /// Loop starters in the first S game seconds only (`--seed-stop=S`: runs an L1s export as L1c).
    pub seed_stop_s: Option<f64>,
    /// The carrier kit through the run (`--kit-through`).
    pub kit_through: bool,
    /// The kit hands in after a machine stood short S seconds (`--kit-after=S`, else the params' kit_after_s).
    pub kit_after_s: Option<f64>,
    /// Model experiment: a storage tank of this capacity on each pipe segment of the fluid (`--tank fluid=cap`).
    pub tanks: Vec<(String, f64)>,
    /// Belt ends closed into loops (`--loop-belts`), only in this box (`--loop-belts-box=x0,y0,x1,y1`).
    pub loop_belts: bool,
    pub loop_belts_box: Option<(f64, f64, f64, f64)>,
    /// The flow program in Rust (`--native`).
    pub native: bool,
    /// Hourly snapshots and a report at the end (`--diagnose`), every H game hours (`--diagnose-every H`).
    pub diagnose: bool,
    pub diagnose_every_h: Option<f64>,
    /// Crafts by recipe, and what each target's output took, every N game seconds (`--series N`; both so far).
    pub series_every_s: Option<u64>,
    /// Every machine's crafts, status and cell decision every N ticks for the first 6000 ticks (`--mseries N`).
    pub mseries_every: Option<u64>,
    /// Debugging: a fluid segment by its id (`--trace-seg`), cells (`--trace-until`, `--trace-signal`,
    /// `--trace-machine`).
    pub trace_seg: Option<i64>,
    pub trace_until_h: Option<f64>,
    pub trace_signal: Option<String>,
    pub trace_machine: Option<usize>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            hours: None,
            dt: 10,
            seed: None,
            set: vec![],
            seed_through: false,
            seed_stop_s: None,
            kit_through: false,
            kit_after_s: None,
            tanks: vec![],
            loop_belts: false,
            loop_belts_box: None,
            native: false,
            diagnose: false,
            diagnose_every_h: None,
            series_every_s: None,
            mseries_every: None,
            trace_seg: None,
            trace_until_h: None,
            trace_signal: None,
            trace_machine: None,
        }
    }
}

impl Options {
    /// The run options of the binary's command line ([args]: what follows the model): --hours, --dt, --seed, --set,
    /// --seed-through, --seed-stop=S, --kit-through, --kit-after=S, --tank, --loop-belts, --loop-belts-box=..,
    /// --native, --diagnose, --diagnose-every, --series, --mseries and the traces. Anything else (--programs,
    /// --report, --quiet, the end-state views) is left to the caller; an argument that is not an option is skipped.
    /// (Was the binary's main; sweep's variants pass their flags through it.)
    pub fn parse_args(args: &[String]) -> Result<Options, String> {
        let mut o = Options::default();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--hours" => {
                    o.hours = args.get(i + 1).and_then(|x| x.parse().ok());
                    i += 1;
                }
                "--dt" => {
                    o.dt = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(10);
                    i += 1;
                }
                "--trace-seg" => {
                    o.trace_seg = args.get(i + 1).and_then(|x| x.parse().ok());
                    i += 1;
                }
                // (options with a value the caller reads: their value is not an option)
                "--programs" | "--report" => i += 1,
                _ => {}
            }
            i += 1;
        }
        let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
        let flag = |name: &str| args.iter().any(|a| a == name);
        let eq = |prefix: &str| args.iter().find_map(|a| a.strip_prefix(prefix)).map(|s| s.to_string());
        let num = |v: String, what: &str| v.parse::<f64>().map_err(|_| what.to_string());
        // (--seed N: the inserters' shuffle and random products start from N; runs of one model with other seeds show
        // how much a result is luck)
        o.seed = opt("--seed").and_then(|x| x.parse::<u64>().ok());
        // (--set k=v[,k=v...]: settings of every flow cell, as the check's --circuit-set gives them: true/false or a
        // number)
        if flag("--set") {
            for kv in opt("--set").unwrap_or_default().split(',').filter(|x| !x.is_empty()) {
                let (k, v) = kv.split_once('=').ok_or("--set k=v")?;
                let val = match v {
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => serde_json::json!(v.parse::<f64>().map_err(|_| "--set: true, false or a number")?),
                };
                o.set.push((k.to_string(), val));
            }
        }
        o.seed_through = flag("--seed-through");
        o.seed_stop_s = eq("--seed-stop=").map(|s| num(s, "--seed-stop=seconds")).transpose()?;
        o.kit_through = flag("--kit-through");
        o.kit_after_s = eq("--kit-after=").map(|s| num(s, "--kit-after=seconds")).transpose()?;
        if flag("--tank") {
            for kv in opt("--tank").unwrap_or_default().split(',') {
                let Some((name, cap)) = kv.split_once('=') else { continue };
                o.tanks.push((name.to_string(), num(cap.to_string(), "--tank fluid=capacity")?));
            }
        }
        if let Some(v) = eq("--loop-belts-box=") {
            let f: Vec<f64> =
                v.split(',').map(|x| num(x.to_string(), "--loop-belts-box=x0,y0,x1,y1")).collect::<Result<_, _>>()?;
            if f.len() < 4 {
                return Err("--loop-belts-box=x0,y0,x1,y1".into());
            }
            o.loop_belts_box = Some((f[0], f[1], f[2], f[3]));
        }
        o.loop_belts = flag("--loop-belts");
        o.native = flag("--native");
        if flag("--trace-until") {
            o.trace_until_h = Some(opt("--trace-until").and_then(|x| x.parse::<f64>().ok()).unwrap_or(1.0));
        }
        o.trace_signal = opt("--trace-signal");
        if flag("--trace-machine") {
            o.trace_machine = Some(opt("--trace-machine").and_then(|x| x.parse().ok()).unwrap_or(0));
        }
        o.diagnose = flag("--diagnose");
        o.diagnose_every_h = opt("--diagnose-every").and_then(|x| x.parse::<f64>().ok());
        o.series_every_s = opt("--series").and_then(|x| x.parse::<u64>().ok());
        o.mseries_every = opt("--mseries").and_then(|x| x.parse::<u64>().ok());
        Ok(o)
    }
}

/// Where a run is, for a progress callback.
#[derive(Clone, Debug)]
pub struct Progress {
    /// Game hours since the check's start (t0).
    pub game_hour: f64,
    /// Pack crafts by game hour so far.
    pub by_hour: Vec<u64>,
    /// Game seconds per wall second so far.
    pub speed: f64,
    /// The share of the run done (0..1).
    pub done: f64,
}

/// A port's measured rate.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PortRate {
    pub items: i64,
    pub rate: f64,
    pub planned: f64,
    pub pct: f64,
}

/// A recipe's crafts over the measured window against its plan.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RecipeRate {
    pub recipe: String,
    pub machines: usize,
    pub crafts: f64,
    pub planned: f64,
    pub pct: f64,
    /// The status its machines spent most of the run in.
    pub usual: String,
    /// Each status's share of the run, in percent (one decimal).
    pub statuses: BTreeMap<String, f64>,
}

/// Crafts by recipe at a moment.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Crafts {
    pub h: f64,
    pub pf: BTreeMap<String, u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CellStats {
    pub count: usize,
    pub runs: u64,
    pub errors: u64,
    pub first_error: Option<String>,
}

/// The target makers' crafts over the last hours of the measured window (verify.py's "kept on to the end").
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct KeptOn {
    pub hours: usize,
    pub crafts: u64,
    pub planned: f64,
}

impl KeptOn {
    /// [crafts] against [planned] fails the run: under 80% of a plan of two crafts or more.
    fn failed_with(crafts: u64, planned: f64) -> bool {
        planned >= 2.0 && (crafts as f64) < 0.8 * planned
    }

    /// The target makers fell short over the last hours (the run fails).
    pub fn failed(&self) -> bool {
        KeptOn::failed_with(self.crafts, self.planned)
    }
}

/// What a run gives. Written as JSON (`--report`) in sorted key order.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Report {
    /// Target (pack) crafts by game hour from t0.
    pub by_hour: Vec<u64>,
    /// Crafts by recipe at each full game hour from t0.
    pub timeline: Vec<Crafts>,
    pub series: Vec<Value>,
    pub mseries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnose: Option<Value>,
    /// Crafts by recipe at the end of the run, from the start.
    pub end: Crafts,
    pub bootstrapped: BTreeMap<String, i64>,
    pub seeded: BTreeMap<String, i64>,
    pub taken: BTreeMap<String, i64>,
    pub relieved: BTreeMap<String, i64>,
    pub given: BTreeMap<String, i64>,
    pub given_measure: BTreeMap<String, i64>,
    pub taken_measure: BTreeMap<String, i64>,
    pub voided: BTreeMap<String, f64>,
    pub carrier_base: Vec<String>,
    /// Each target's port over the measured window.
    pub ports: BTreeMap<String, PortRate>,
    pub recipes: Vec<RecipeRate>,
    pub cells: CellStats,
    /// Wall seconds of the run.
    pub seconds: f64,
    pub game_seconds: f64,
    pub measured_seconds: f64,
    pub kept_on: Option<KeptOn>,
    pub pass: bool,
}

impl Report {
    /// The report as JSON, keys sorted (the binary's `--report` file).
    pub fn to_json(&self) -> Value {
        crate::json::canonical(serde_json::to_value(self).expect("a report is JSON"))
    }
}

/// A model being run.
pub struct Sim {
    pub w: World,
    pub cells: Cells,
    /// Notes on the set-up (seed-through, kit, tanks, loop belts, native cells, traced machine), with whether the
    /// binary prints them under --quiet too.
    pub notes: Vec<(bool, String)>,
    pub load_seconds: f64,
    pub t0: u64,
    pub m_from: u64,
    pub m_to: u64,
    pub end: u64,
    pub dt: u64,
    pub targets: Vec<Sig>,
    pub target_rate: HashMap<Sig, f64>,
    pub by_hour: Vec<u64>,
    /// Target (pack) crafts by hour of the measured window (from its start, not from t0): the kept-on rule reads the
    /// window's last whole hours from these, which the hours from t0 only match when the warm-up is whole hours.
    by_measured_hour: Vec<u64>,
    /// Wall seconds by part of the step: nets, count+conditions, cells, deciders+ports+relief+fluids+machines,
    /// inserters, belts.
    pub prof: [f64; 6],
    started: Option<Instant>,
    /// Wall seconds from the first step to the last.
    wall: f64,
    measured_start_crafts: Option<Vec<u64>>,
    timeline: Vec<Crafts>,
    next_hour: u64,
    diag: Option<diag::Diag>,
    diag_every: u64,
    next_diag: u64,
    series_every: Option<u64>,
    series: Vec<Value>,
    next_series: u64,
    mseries_every: Option<u64>,
    mseries: Vec<String>,
    next_ms: u64,
    cell_of_machine: Vec<Option<usize>>,
    trace_seg: Option<i64>,
}

/// Crafts by recipe now.
fn crafts_by_recipe(w: &World) -> BTreeMap<String, u64> {
    let mut pf = BTreeMap::new();
    for m in w.machines.iter() {
        if let Some(r) = m.recipe {
            *pf.entry(w.recipes[r].name.clone()).or_insert(0) += m.finished;
        }
    }
    pf
}

impl Sim {
    /// Sets up a run of the model document [model] (in sorted key order: [crate::json::read_file] or
    /// [crate::json::canonical]) with the flow programs in [programs].
    pub fn new(model: &Value, programs: &str, o: &Options) -> Sim {
        let t_load = Instant::now();
        let mut w = load::load_value(model);
        let mut notes: Vec<(bool, String)> = vec![];
        // (the inserters' shuffle and random products start from the seed; runs of one model with other seeds show
        // how much a result is luck)
        if let Some(sd) = o.seed {
            w.rng = sd.wrapping_mul(0x9E3779B97F4A7C15).max(1);
        }
        // (Ticks; a whole number written as a float counts too: 36000.0.)
        let ticks = |k: &str| {
            model.get(k).and_then(|x| x.as_u64().or_else(|| x.as_f64().filter(|f| *f >= 0.0).map(|f| f.round() as u64)))
        };
        let t0 = ticks("t0").unwrap_or(w.tick0);
        let warm = ticks("warmup").unwrap_or(7200 * 60);
        let meas = ticks("measure").unwrap_or(36000 * 60);
        let m_from = t0 + warm;
        let m_to = m_from + meas;
        let end = match o.hours {
            Some(h) => w.tick0 + (h * 216000.0) as u64,
            None => m_to,
        };
        // targets and their planned rates
        let mut targets: Vec<Sig> = vec![];
        let mut target_rate: HashMap<Sig, f64> = HashMap::default();
        for t in load::arr(w.params.get("targets")) {
            if let Some(n) = t.as_str() {
                let s = w.sig.item(n);
                targets.push(s);
                if let Some(r) = w.params.get("sink_rates").and_then(|x| x.get(n)).and_then(|x| x.as_f64()) {
                    target_rate.insert(s, r);
                }
            }
        }
        for m in w.machines.iter_mut() {
            if let Some(r) = m.recipe {
                if w.recipes[r].products.iter().any(|p| targets.contains(&p.sig)) {
                    m.target = true;
                }
            }
        }
        w.target_items = targets.clone();
        // (settings of every flow cell, as the check's --circuit-set gives them)
        for (k, val) in o.set.iter() {
            for c in w.cells.iter_mut() {
                if c.cfg.get("program").and_then(|x| x.as_str()) == Some("flow") {
                    if let Some(Value::Object(p)) = c.cfg.get_mut("params") {
                        p.insert(k.to_string(), val.clone());
                    }
                }
            }
        }
        if o.seed_through {
            w.seed_through = true;
            w.seed_stop = u64::MAX / 4;
            notes.push((false, "seed-through: loop starters while measuring too, no seed-stop".into()));
        }
        // (seed-stop: loop starters in the first S game seconds only, as a check run with --seed-stop S and without
        // --seed-through: runs the export of a check at level L1s as level L1c)
        if let Some(s) = o.seed_stop_s {
            w.seed_through = false;
            w.seed_stop = (s * 60.0) as u64;
            notes.push((false, format!("seed-stop: loop starters in the first {} s only", fmt_g(s))));
        }
        // (seed-stop runs an L1s export as L1c, whose carrier kit is the warm-up's only: the kit through the run then
        // only with kit-through)
        let as_l1c = o.seed_stop_s.is_some();
        if o.kit_through || (!as_l1c && w.params.get("carrier_kit").and_then(|v| v.as_str()) == Some("run")) {
            w.kit_through = true;
            notes.push((false, "kit-through: the carrier kit through the run".into()));
        }
        // (kit-after, or the check's params.kit_after_s: the kit hands in after a machine stood short of a carrier S
        // seconds, not 120)
        if let Some(s) = o.kit_after_s.or_else(|| w.params.get("kit_after_s").and_then(|v| v.as_f64())) {
            w.kit_after = Some((s * 60.0) as u64);
            notes.push((false, format!("kit-after: the kit hands in after {} s short", fmt_g(s))));
        }
        // (model experiment: a storage tank of that capacity on each pipe segment of the fluid)
        for (name, cap) in o.tanks.iter() {
            let cap = *cap;
            let sig = w.sig.fluid(name);
            let mut segs: Vec<usize> = (0..w.segments.len()).filter(|&k| w.segments[k].fluid == Some(sig)).collect();
            for m in w.machines.iter() {
                for b in m.boxes.iter() {
                    if b.filter == Some(sig) || b.fluid == Some(sig) {
                        if let Some(k) = b.member {
                            segs.push(k);
                        }
                        for l in b.links.iter() {
                            if let FLink::Segment(k) = l {
                                segs.push(*k);
                            }
                        }
                    }
                }
            }
            segs.sort();
            segs.dedup();
            for &k in segs.iter() {
                w.segments[k].cap += cap;
            }
            notes.push((false, format!("tank: {} on {} {} segments", cap, segs.len(), name)));
        }
        if o.loop_belts || o.loop_belts_box.is_some() {
            let k = w.belts.loop_dead_ends_in(o.loop_belts_box);
            notes.push((false, format!("loop-belts: {} belt ends closed into loops", k)));
        }
        let mut cells = Cells::new(&mut w, programs, o.native);
        if o.native {
            notes.push((false, format!("native flow program: {} of {} cells", cells.native_cells, cells.rt.len())));
        }
        if let Some(h) = o.trace_until_h {
            cells.trace_until = (h * 216000.0) as u64;
        }
        if let Some(s) = &o.trace_signal {
            cells.trace_sig = Some(s.clone());
        }
        if let Some(n) = o.trace_machine {
            // the combinator of machine index N: the cell whose red network is the machine's
            // (a machine's index, or its entity id in the model)
            let mi = w.machines.iter().position(|m| m.id == n as u64).unwrap_or(n);
            let red = w.machines[mi].conn.red;
            cells.trace = cells
                .rt
                .iter()
                .find(|c| {
                    w.combinators[c.comb].conn.in_red == red && red.is_some() && c.program.as_deref() == Some("flow")
                })
                .map(|c| c.comb);
            notes.push((true, format!("tracing machine {} cell {:?}", mi, cells.trace)));
        }
        let next_hour = t0 + ((w.tick.saturating_sub(t0)) / 216000 + 1) * 216000;
        let diag = if o.diagnose { Some(diag::Diag::new(&w)) } else { None };
        cells.keep_strings = o.diagnose;
        let diag_every = o.diagnose_every_h.map(|h| (h * 216000.0) as u64).unwrap_or(216000).max(600);
        let series_every = o.series_every_s.map(|x| x * 60);
        let next_series = series_every.map(|e| t0 + e).unwrap_or(u64::MAX);
        let next_ms = o.mseries_every.map(|e| t0 + e).unwrap_or(u64::MAX);
        let cell_of_machine: Vec<Option<usize>> = w
            .machines
            .iter()
            .map(|m| {
                cells.rt.iter().position(|c| {
                    m.conn.red.is_some()
                        && w.combinators[c.comb].conn.in_red == m.conn.red
                        && c.program.as_deref() == Some("flow")
                })
            })
            .collect();
        Sim {
            w,
            cells,
            notes,
            load_seconds: t_load.elapsed().as_secs_f64(),
            t0,
            m_from,
            m_to,
            end,
            dt: o.dt,
            targets,
            target_rate,
            by_hour: vec![],
            by_measured_hour: vec![],
            prof: [0.0; 6],
            started: None,
            wall: 0.0,
            measured_start_crafts: None,
            timeline: vec![],
            next_hour,
            diag,
            diag_every,
            next_diag: t0 + diag_every,
            series_every,
            series: vec![],
            next_series,
            mseries_every: o.mseries_every,
            mseries: vec![],
            next_ms,
            cell_of_machine,
            trace_seg: o.trace_seg,
        }
    }

    /// The run has reached its end.
    pub fn finished(&self) -> bool {
        self.w.tick >= self.end
    }

    /// Game hours since t0.
    pub fn game_hour(&self) -> f64 {
        (self.w.tick - self.t0) as f64 / 216000.0
    }

    /// Game seconds per wall second since the first step.
    pub fn speed(&self) -> f64 {
        ((self.w.tick - self.w.tick0) as f64 / 60.0) / self.wall
    }

    /// One step of [Options::dt] ticks.
    pub fn step(&mut self) {
        if self.started.is_none() {
            self.started = Some(Instant::now());
        }
        let t0 = self.t0;
        let dt = self.dt;
        let dtf = dt as f64;
        let w = &mut self.w;
        let cells = &mut self.cells;
        if w.tick >= self.next_diag {
            if let Some(d) = self.diag.as_mut() {
                cells.sync_why();
                d.snapshot(w, cells, (w.tick - t0) as f64 / 216000.0);
            }
            self.next_diag += self.diag_every;
        }
        if w.tick >= self.next_ms && w.tick <= t0 + 6000 {
            let mut row = vec![format!("{}", w.tick - t0)];
            for (mi, m) in w.machines.iter().enumerate() {
                let on = match self.cell_of_machine[mi] {
                    Some(ci) => {
                        if cells.mem_bool(ci, "on").unwrap_or(false) {
                            "1"
                        } else {
                            "0"
                        }
                    }
                    None => "-",
                };
                row.push(format!("{}:{}:{}:{}", m.id, m.finished, m.status.name(), on));
            }
            self.mseries.push(row.join(" "));
            self.next_ms += self.mseries_every.unwrap();
        }
        if w.tick >= self.next_series {
            let pf = crafts_by_recipe(w);
            // (And what each target's output took so far, for a run's history: fo-run's sim/history.json.)
            let out: BTreeMap<String, i64> = self
                .targets
                .iter()
                .map(|&t| (w.sig.bare(t).to_string(), w.sinks.iter().map(|k| inv_get(&k.taken, t)).sum()))
                .collect();
            self.series.push(serde_json::json!({"t": w.tick - t0, "pf": pf, "out": out}));
            self.next_series += self.series_every.unwrap();
        }
        if w.tick >= self.next_hour {
            self.timeline.push(Crafts { h: (w.tick - t0) as f64 / 216000.0, pf: crafts_by_recipe(w) });
            self.next_hour += 216000;
        }
        w.measuring = w.tick >= self.m_from && w.tick < self.m_to;
        if w.measuring && self.measured_start_crafts.is_none() {
            self.measured_start_crafts = Some(w.machines.iter().map(|m| m.finished).collect());
            for k in w.sinks.iter_mut() {
                k.taken_measure.clear();
            }
        }
        let prof = &mut self.prof;
        let t_a = Instant::now();
        w.compute_nets(dtf);
        prof[0] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        cells.count(w, dtf);
        w.apply_conditions();
        prof[1] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        cells.run(w, dt);
        prof[2] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.run_deciders();
        w.step_ports(dtf);
        if w.params.get("relief").and_then(|x| x.as_bool()).unwrap_or(false) {
            w.step_relief(w.tick.saturating_sub(dt), w.tick);
        }
        w.step_seeds(w.tick.saturating_sub(dt), w.tick);
        w.step_kit(w.tick.saturating_sub(dt), w.tick);
        w.step_fluids(dtf);
        if let Some(tid) = self.trace_seg {
            if let Some(si) = w.segments.iter().position(|x| x.id == tid) {
                if w.tick - w.tick0 < 3000 {
                    let mach: Vec<String> = w
                        .machines
                        .iter()
                        .enumerate()
                        .filter(|(_, m)| {
                            m.boxes.iter().any(|b| b.links.iter().any(|l| matches!(l, FLink::Segment(x) if *x == si)))
                        })
                        .map(|(i, m)| {
                            format!("M{}:{:?}", i, m.boxes.iter().map(|b| b.amount as i64).collect::<Vec<_>>())
                        })
                        .collect();
                    eprintln!("t{} seg {} {:.0} {:?}", w.tick - w.tick0, tid, w.segments[si].amount, mach);
                }
            }
        }
        let before = w.hour_crafts;
        w.step_machines(dtf);
        let made = w.hour_crafts - before;
        if self.trace_seg.is_some() && w.tick - w.tick0 < 3000 {
            let m = &w.machines[53];
            eprintln!(
                "  after machines t{}: M53 {:?} crafting {} prog {:.2} fin {} boxes {:?}",
                w.tick - w.tick0,
                m.status,
                m.crafting,
                m.progress,
                m.finished,
                m.boxes
                    .iter()
                    .map(|b| (b.amount as i64, b.fluid.map(|f| w.sig.bare(f).to_string())))
                    .collect::<Vec<_>>()
            );
        }
        let h = ((w.tick.saturating_sub(t0)) / 216000) as usize;
        while self.by_hour.len() <= h {
            self.by_hour.push(0);
        }
        self.by_hour[h] += made;
        if w.measuring {
            let h = ((w.tick - self.m_from) / 216000) as usize;
            if self.by_measured_hour.len() <= h {
                self.by_measured_hour.resize(h + 1, 0);
            }
            self.by_measured_hour[h] += made;
        }
        prof[3] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.step_inserters(dtf);
        prof[4] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.step_belts(dtf);
        prof[5] += t_a.elapsed().as_secs_f64();
        w.tick += dt;
        self.wall = self.started.map(|s| s.elapsed().as_secs_f64()).unwrap_or(0.0);
    }

    /// Wall seconds the steps took.
    pub fn wall_seconds(&self) -> f64 {
        self.wall
    }

    /// What the binary prints at the end of a run, from its report [rep]: the target makers' shortfall over the last
    /// hours when that failed the run, pack crafts by game hour, each target's port, the cells, the game time against
    /// the wall time and the verdict. (The tools that run a model print these lines as the binary did.)
    pub fn summary(&self, rep: &Report) -> Vec<String> {
        let mut out = vec![];
        if let Some(k) = rep.kept_on.as_ref().filter(|k| k.failed()) {
            out.push(format!(
                "target makers kept on to the end only in part: {} crafts in the last {} hours, planned {:.1}",
                k.crafts, k.hours, k.planned
            ));
        }
        out.push(format!("pack crafts by game hour: {:?}", rep.by_hour));
        for (k, v) in rep.ports.iter() {
            out.push(format!(
                "port {}: {} items, {:.4}/s of {:.4}/s planned ({:.1}%)",
                k, v.items, v.rate, v.planned, v.pct
            ));
        }
        out.push(format!(
            "cells: {} runs, {} errors{}",
            rep.cells.runs,
            rep.cells.errors,
            rep.cells.first_error.clone().map(|e| format!(" (first: {})", e)).unwrap_or_default()
        ));
        let span = self.end - self.w.tick0;
        out.push(format!(
            "{} game seconds in {:.1} s ({:.0}x real time); {}",
            span / 60,
            rep.seconds,
            (span as f64 / 60.0) / rep.seconds,
            if rep.pass { "PASS" } else { "FAIL" }
        ));
        out
    }

    /// After the last step: the cells' decision counts brought up to date (for --chain, --flow and the report).
    pub fn finish(&mut self) {
        self.cells.sync_why();
    }

    /// Steps to the end, calling [progress] about every [every] wall seconds; stops early when [stop] is set.
    pub fn run_to_end(&mut self, every: f64, stop: &AtomicBool, progress: &mut dyn FnMut(&Progress)) {
        let mut last = Instant::now();
        while !self.finished() {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            self.step();
            if last.elapsed().as_secs_f64() > every {
                last = Instant::now();
                progress(&self.progress());
            }
        }
    }

    pub fn progress(&self) -> Progress {
        let span = (self.end - self.w.tick0).max(1) as f64;
        Progress {
            game_hour: self.game_hour(),
            by_hour: self.by_hour.clone(),
            speed: self.speed(),
            done: ((self.w.tick - self.w.tick0) as f64 / span).min(1.0),
        }
    }

    /// The report, at the end of the run (or wherever it stopped). The binary prints its text.
    pub fn report(&mut self) -> Report {
        let secs = self.wall;
        self.cells.sync_why();
        let w = &self.w;
        let t0 = self.t0;
        let end = self.end;
        let diagnose = match self.diag.as_mut() {
            Some(d) => {
                d.snapshot(w, &self.cells, (w.tick - t0) as f64 / 216000.0);
                let (text, j) = d.report(w, &self.cells, (w.tick - t0) as f64);
                println!("{}", text);
                Some(j)
            }
            None => None,
        };
        let named =
            |v: &Inv| -> BTreeMap<String, i64> { v.iter().map(|(&k, &n)| (w.sig.bare(k).to_string(), n)).collect() };
        let mut taken = Inv::default();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken.iter() {
                inv_add(&mut taken, a, b);
            }
        }
        let mut tm = Inv::default();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken_measure.iter() {
                inv_add(&mut tm, a, b);
            }
        }
        // The measured time that ran (all of it, or up to a stop).
        let measured_s = ((w.tick.min(end).min(self.m_to)).saturating_sub(self.m_from)) as f64 / 60.0;
        let mut ports = BTreeMap::new();
        let mut verdict = true;
        for &t in self.targets.iter() {
            let got: i64 = w.sinks.iter().map(|k| inv_get(&k.taken_measure, t)).sum();
            let rate = if measured_s > 0.0 { got as f64 / measured_s } else { 0.0 };
            let plan = *self.target_rate.get(&t).unwrap_or(&0.0);
            let pct = if plan > 0.0 { 100.0 * rate / plan } else { 0.0 };
            if pct < 95.0 {
                verdict = false;
            }
            ports.insert(w.sig.bare(t).to_string(), PortRate { items: got, rate, planned: plan, pct });
        }
        // recipes against plan over the measured window
        let mut recipes: HashMap<String, (f64, f64, [f64; 8], usize)> = HashMap::default();
        if let Some(start) = &self.measured_start_crafts {
            for (mi, m) in w.machines.iter().enumerate() {
                if let Some(r) = m.recipe {
                    let made = (m.finished - start[mi]) as f64;
                    let plan = m.plan_crafts.unwrap_or(0.0) * measured_s;
                    let e = recipes.entry(w.recipes[r].name.clone()).or_insert((0.0, 0.0, [0.0; 8], 0));
                    e.0 += made;
                    e.1 += plan;
                    for k in 0..8 {
                        e.2[k] += m.status_ticks[k];
                    }
                    e.3 += 1;
                }
            }
        }
        let mut rv = vec![];
        let mut names: Vec<&String> = recipes.keys().collect();
        names.sort();
        for n in names {
            let (made, plan, st, cnt) = recipes[n];
            let mut best = 0;
            for k in 0..8 {
                if st[k] > st[best] {
                    best = k;
                }
            }
            let tot: f64 = st.iter().sum::<f64>().max(1e-9);
            let statuses: BTreeMap<String, f64> = (0..8)
                .filter(|&k| st[k] > 0.0)
                .map(|k| (STATUSES[k].name().to_string(), (1000.0 * st[k] / tot).round() / 10.0))
                .collect();
            rv.push(RecipeRate {
                recipe: n.clone(),
                machines: cnt,
                crafts: made,
                planned: plan,
                pct: if plan > 0.0 { 100.0 * made / plan } else { 0.0 },
                usual: STATUSES[best].name().to_string(),
                statuses,
            });
        }
        let errs: u64 = self.cells.rt.iter().map(|c| c.errors).sum();
        let first_err = self.cells.rt.iter().find_map(|c| c.last_error.clone());
        // Kept on to the end (verify.py): the target makers' crafts over the last quarter of the measured time (two
        // hours at least; whole hours here, as the game's hourly timeline makes it: 3 h of a 10 h window) at 80% of
        // their plan. The port alone can pass a factory that stopped, from what its belt still held. The hours are the
        // measured window's own, and only whole ones count: hours from t0 end in a part-hour when the warm-up is not
        // whole hours (10 minutes' warm-up and an hour measured left 10 minutes in the last, held against an hour's
        // plan), and a window shorter than an hour is not judged on it.
        let measured_h = measured_s / 3600.0;
        let whole = measured_h.floor() as usize;
        let mut kept = None;
        if whole > 0 {
            let span = (2.0f64).max(measured_h / 4.0).ceil().min(whole as f64) as usize;
            let mut hrs = self.by_measured_hour.clone();
            hrs.resize(hrs.len().max(whole), 0);
            let got: u64 = hrs[whole - span..whole].iter().sum();
            let want: f64 = w.machines.iter().filter(|m| m.target).map(|m| m.plan_crafts.unwrap_or(0.0)).sum::<f64>()
                * span as f64
                * 3600.0;
            // (said in [Sim::summary], which the binary prints)
            if KeptOn::failed_with(got, want) {
                verdict = false;
            }
            kept = Some(KeptOn { hours: span, crafts: got, planned: want });
        }
        Report {
            by_hour: self.by_hour.clone(),
            timeline: self.timeline.clone(),
            series: self.series.clone(),
            mseries: self.mseries.clone(),
            diagnose,
            end: Crafts { h: (w.tick - t0) as f64 / 216000.0, pf: crafts_by_recipe(w) },
            bootstrapped: named(&w.bootstrapped),
            seeded: named(&w.seeded),
            taken: named(&taken),
            relieved: named(&w.relieved),
            given: named(&w.given),
            given_measure: named(&w.given_measure),
            taken_measure: named(&tm),
            voided: w.voided.iter().map(|(&k, &v)| (w.sig.bare(k).to_string(), v.round())).collect(),
            carrier_base: w.carrier_base.iter().map(|&k| w.sig.bare(k).to_string()).collect(),
            ports,
            recipes: rv,
            cells: CellStats {
                count: self.cells.rt.len(),
                runs: self.cells.runs,
                errors: errs,
                first_error: first_err,
            },
            seconds: secs,
            // The game time that ran: the whole window, or up to a stop.
            game_seconds: (w.tick.min(end) - w.tick0) as f64 / 60.0,
            measured_seconds: measured_s,
            kept_on: kept,
            pass: verdict && measured_s > 0.0,
        }
    }
}

/// A number as Rust's `{}` prints an f64 parsed from a command line ("7200", "0.5").
fn fmt_g(x: f64) -> String {
    format!("{}", x)
}

/// Runs a model from its first tick to the end and reports: the sim phase's entry point. [progress] is called about
/// every [every] wall seconds; [stop] ends the run early (the report then covers the part that ran).
pub fn run_model(
    model: &Value,
    programs: &str,
    o: &Options,
    every: f64,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(&Progress),
) -> Report {
    let mut sim = Sim::new(model, programs, o);
    sim.run_to_end(every, stop, progress);
    sim.finish();
    sim.report()
}

/// The repository's flow programs (mods/flow-combinator/programs), searched upward from [from] (the binary's
/// folder, or the working directory).
pub fn find_programs(from: &std::path::Path) -> Option<String> {
    let mut d = from.to_path_buf();
    for _ in 0..6 {
        let cand = d.join("mods/flow-combinator/programs");
        if cand.exists() {
            return Some(cand.to_string_lossy().to_string());
        }
        if !d.pop() {
            break;
        }
    }
    None
}
