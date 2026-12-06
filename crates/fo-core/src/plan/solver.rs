//! Linear programs, solved by HiGHS, and mixed-integer programs (the planner's fixed charge), solved by SCIP (as the
//! Kotlin version did through OR-Tools). On Py science 1's integer program HiGHS took 334 s for a plan of cost 350, SCIP
//! 21 s for 323 (an Apple M5, one core each): SCIP searches about seven times as many nodes a second and finds good
//! solutions from the start, where HiGHS kept its first one for minutes.
//!
//! A [Program] is plain data (columns with bounds and costs, rows with bounds and coefficients); every [Program::solve]
//! hands the whole program to a fresh solver, so changing costs or bounds between solves is just changing the data
//! (the Kotlin version reset the solver before each solve as well: a warm start stalled GLOP on Py's programs). Each
//! solver runs serially, an integer program's search is bounded by nodes, not the clock, and several searches of one
//! (each with its own seed, [Options::searches]) are told apart by their seeds alone, not by which ran first, so the
//! same program gives the same answer whatever else the machine is doing and however many cores it has.

use highs_sys::*;
use std::ffi::CString;
use std::os::raw::c_void;

#[derive(Clone, Debug)]
struct Col {
    lo: f64,
    hi: f64,
    cost: f64,
    integer: bool,
}

#[derive(Clone, Debug)]
struct Row {
    lo: f64,
    hi: f64,
    coefs: Vec<(usize, f64)>,
}

/// A linear (or mixed-integer) program, minimised.
#[derive(Clone, Debug, Default)]
pub struct Program {
    cols: Vec<Col>,
    rows: Vec<Row>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Solved to optimality.
    Optimal,
    /// A solution, not proven optimal (a node, time or iteration limit stopped the search).
    Feasible,
    Infeasible,
    Unbounded,
    /// Stopped without a solution (limit), or the solver failed.
    Failed,
}

impl std::fmt::Display for Status {
    /// As OR-Tools named its result statuses (they were in the Kotlin version's messages).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Status::Optimal => "OPTIMAL",
            Status::Feasible => "FEASIBLE",
            Status::Infeasible => "INFEASIBLE",
            Status::Unbounded => "UNBOUNDED",
            Status::Failed => "ABNORMAL",
        })
    }
}

impl Status {
    /// Optimal or feasible: there are values to read.
    pub fn has_solution(self) -> bool {
        matches!(self, Status::Optimal | Status::Feasible)
    }
}

#[derive(Clone, Debug)]
pub struct Solution {
    pub status: Status,
    /// The solver's own status code (HiGHS's kHighsModelStatus, SCIP's SCIP_STATUS), for messages.
    pub model_status: i32,
    /// Column values (empty without a solution).
    pub values: Vec<f64>,
    pub objective: f64,
}

impl Solution {
    pub fn value(&self, col: usize) -> f64 {
        self.values.get(col).copied().unwrap_or(0.0)
    }
}

/// How to solve: limits, and a start for an integer program.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Seconds; none: no limit.
    pub time_limit: Option<f64>,
    /// Branch-and-bound nodes an integer program may search (a work limit: the same result on a busy machine).
    pub mip_nodes: Option<i64>,
    /// How far from whole an integer column's value may be and still count as whole (SCIP and HiGHS: 1e-6; for SCIP
    /// this is its feasibility tolerance, rows included). Where an integer column switches a continuous one on
    /// (x <= big * y), y = 1e-6 lets x run at big * 1e-6 for a sixth of y's cost.
    pub mip_integrality: Option<f64>,
    /// A solution to start from (an integer program's incumbent), one value per column; NaN: not given. SCIP takes it
    /// as a partial solution and completes the columns not given itself (a full start a hair off somewhere, 1e-7 on a
    /// row under a 1e-9 tolerance, it would drop).
    pub start: Option<Vec<f64>>,
    /// The interior point method instead of the (dual) simplex: a second try at a program the simplex gave up on.
    pub ipm: bool,
    /// Write the program to this file (MPS) before solving it, to try solver settings on it outside.
    pub write_mps: Option<String>,
    /// An integer program's searches: this many, each with its own random seed (SCIP's randomization/randomseedshift
    /// 0, 1, ...), the best kept (ties: the lowest seed). Each is bounded by [mip_nodes] alone, so the result depends
    /// on how many there are, not on how many run at once. 0 or 1: one search, seed 0.
    pub searches: usize,
    /// How many of the [searches] run at once; 0: all of them.
    pub threads: usize,
    /// Where an integer program's searches report how they go ([TracePoint]).
    pub trace: Option<Tracer>,
    /// Set to end an integer program's searches early: each running search stops at its next LP or node (SCIP's
    /// interrupt, from inside the search: [Stopper]) with its best solution so far, and no more start.
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// Ends a search as soon as [Options::stop] is set: SCIP looks at it after every LP it solves, every node it takes up,
/// every presolving round and every solution, and interrupts itself (SCIPinterruptSolve, which SCIP takes only from
/// within its own solving: hence an event handler, not a call from the phase's thread). Py science's searches solve an
/// LP every second or so; a single LP that takes longer is waited for.
struct Stopper {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    sent: bool,
}

impl russcip::Eventhdlr for Stopper {
    fn get_type(&self) -> russcip::EventMask {
        russcip::EventMask::LP_SOLVED
            | russcip::EventMask::NODE_FOCUSED
            | russcip::EventMask::PRESOLVE_ROUND
            | russcip::EventMask::BEST_SOL_FOUND
            | russcip::EventMask::POOR_SOL_FOUND
    }

    fn execute(&mut self, model: russcip::Model<russcip::Solving>, _: russcip::SCIPEventhdlr, _: russcip::Event) {
        if !self.sent && self.stop.load(std::sync::atomic::Ordering::Relaxed) {
            self.sent = true;
            unsafe { russcip::ffi::SCIPinterruptSolve(model.scip_ptr()) };
        }
    }
}

/// How one of an integer program's searches stands: at its start, at each better solution, at a better bound (at
/// most every half second of the search) and at its end.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct TracePoint {
    /// Which search (its seed).
    pub search: usize,
    /// The search's own seconds so far.
    pub search_s: f64,
    pub nodes: usize,
    /// The best solution's objective (infinite: none yet).
    pub primal: f64,
    /// The proven bound: no solution of the program costs less (minus infinity: none yet).
    pub dual: f64,
    /// The search ended.
    pub end: bool,
}

/// A sink for [TracePoint]s, called from the searches' threads.
#[derive(Clone)]
pub struct Tracer(pub std::sync::Arc<dyn Fn(TracePoint) + Send + Sync>);

impl std::fmt::Debug for Tracer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tracer")
    }
}

/// Reports a search's better solutions and bounds to its [Tracer].
struct Watch {
    search: usize,
    tracer: Tracer,
    /// The search's seconds at the last bound reported.
    last: f64,
}

impl russcip::Eventhdlr for Watch {
    fn get_type(&self) -> russcip::EventMask {
        russcip::EventMask::BEST_SOL_FOUND | russcip::EventMask::DUAL_BOUND_IMPROVED
    }

    fn execute(&mut self, model: russcip::Model<russcip::Solving>, _: russcip::SCIPEventhdlr, event: russcip::Event) {
        use russcip::WithSolvingStats;
        let t = model.solving_time();
        let found = event.event_type() == russcip::EventMask::BEST_SOL_FOUND;
        if !found && t - self.last < 0.5 {
            return;
        }
        self.last = t;
        // (The solution just found: the primal bound may not have taken it yet.)
        let primal = if found {
            unsafe { russcip::ffi::SCIPgetSolOrigObj(model.scip_ptr(), russcip::ffi::SCIPeventGetSol(event.inner())) }
        } else {
            model.obj_val()
        };
        (self.tracer.0)(TracePoint {
            search: self.search,
            search_s: t,
            nodes: model.n_nodes(),
            primal: unbounded(primal),
            dual: unbounded(model.best_bound()),
            end: false,
        });
    }
}

/// SCIP's infinity (1e20) as f64's.
fn unbounded(v: f64) -> f64 {
    if v >= 1e20 {
        f64::INFINITY
    } else if v <= -1e20 {
        f64::NEG_INFINITY
    } else {
        v
    }
}

impl Program {
    pub fn new() -> Self {
        Program::default()
    }

    /// A column lo <= x <= hi (f64::INFINITY for none) costing [cost] per unit; its index.
    pub fn add_col(&mut self, lo: f64, hi: f64, cost: f64) -> usize {
        self.cols.push(Col { lo, hi, cost, integer: false });
        self.cols.len() - 1
    }

    /// An integer column.
    pub fn add_int_col(&mut self, lo: f64, hi: f64, cost: f64) -> usize {
        self.cols.push(Col { lo, hi, cost, integer: true });
        self.cols.len() - 1
    }

    /// A row lo <= sum(coef * x) <= hi; its index. Coefficients on one column add up.
    pub fn add_row(&mut self, lo: f64, hi: f64, coefs: Vec<(usize, f64)>) -> usize {
        self.rows.push(Row { lo, hi, coefs });
        self.rows.len() - 1
    }

    /// Adds [coef] for [col] to row [row].
    pub fn add_coef(&mut self, row: usize, col: usize, coef: f64) {
        self.rows[row].coefs.push((col, coef));
    }

    pub fn set_cost(&mut self, col: usize, cost: f64) {
        self.cols[col].cost = cost;
    }

    pub fn cost(&self, col: usize) -> f64 {
        self.cols[col].cost
    }

    pub fn set_bounds(&mut self, col: usize, lo: f64, hi: f64) {
        self.cols[col].lo = lo;
        self.cols[col].hi = hi;
    }

    pub fn num_cols(&self) -> usize {
        self.cols.len()
    }

    pub fn num_rows(&self) -> usize {
        self.rows.len()
    }

    fn is_mip(&self) -> bool {
        self.cols.iter().any(|c| c.integer)
    }

    /// Solves the program from scratch: an integer program with SCIP, a linear one with HiGHS.
    pub fn solve(&self, opts: &Options) -> Solution {
        if let Some(path) = &opts.write_mps {
            self.write_mps(path, opts.start.as_deref());
        }
        if self.is_mip() {
            self.solve_scip(opts)
        } else {
            self.solve_highs(opts)
        }
    }

    /// Writes the program as MPS (through HiGHS) and the start beside it (<path>.start, one value a line).
    fn write_mps(&self, path: &str, start: Option<&[f64]>) {
        if let (Some(h), Ok(c)) = (self.to_highs(), CString::new(path)) {
            unsafe { Highs_writeModel(h.0, c.as_ptr()) };
        }
        if let Some(s) = start {
            let text: String = s.iter().map(|v| format!("{v}\n")).collect();
            let _ = std::fs::write(format!("{path}.start"), text);
        }
    }

    /// Each row's coefficients, those on one column summed and zeros dropped, by column.
    fn merged_rows(&self) -> Vec<Vec<(usize, f64)>> {
        self.rows
            .iter()
            .map(|row| {
                let mut coefs = row.coefs.clone();
                coefs.sort_by_key(|e| e.0);
                let mut merged: Vec<(usize, f64)> = Vec::with_capacity(coefs.len());
                for (c, v) in coefs {
                    match merged.last_mut() {
                        Some(last) if last.0 == c => last.1 += v,
                        _ => merged.push((c, v)),
                    }
                }
                merged.retain(|e| e.1 != 0.0);
                merged
            })
            .collect()
    }

    /// [Options::searches] searches of an integer program, [Options::threads] at a time; the best.
    fn solve_scip(&self, opts: &Options) -> Solution {
        let n = opts.searches.max(1);
        if n == 1 {
            return self.solve_scip_seeded(opts, 0);
        }
        let workers = if opts.threads == 0 { n } else { opts.threads.min(n) };
        let next = std::sync::atomic::AtomicUsize::new(0);
        let found: std::sync::Mutex<Vec<(usize, Solution)>> = std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..workers {
                // (SCIP's own stack needs: the main thread's 8 MB, as one search had.)
                let _ = std::thread::Builder::new().stack_size(8 << 20).spawn_scoped(s, || loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // (Stopped: no more searches; the first always runs, for a solution to return.)
                    let stopped = opts.stop.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed));
                    if seed >= n || (seed > 0 && stopped) {
                        break;
                    }
                    let sol = self.solve_scip_seeded(opts, seed);
                    found.lock().unwrap_or_else(|e| e.into_inner()).push((seed, sol));
                });
            }
        });
        let mut found = found.into_inner().unwrap_or_else(|e| e.into_inner());
        found.sort_by_key(|f| f.0);
        let best = found
            .iter()
            .filter(|f| f.1.status.has_solution())
            .min_by(|a, b| a.1.objective.total_cmp(&b.1.objective).then(a.0.cmp(&b.0)))
            .map(|f| f.0);
        let pick = best.or(found.first().map(|f| f.0));
        match pick.and_then(|p| found.into_iter().find(|f| f.0 == p)) {
            Some((_, sol)) => sol,
            None => Solution { status: Status::Failed, model_status: -1, values: vec![], objective: f64::NAN },
        }
    }

    /// One search of an integer program with SCIP, its random seeds shifted by [seed].
    fn solve_scip_seeded(&self, opts: &Options, seed: usize) -> Solution {
        use russcip::{
            Model, ObjSense, ProblemCreated, ProblemOrSolving, Retcode, VarType, Variable, WithSolutions,
            WithSolvingStats,
        };
        static MUTE: std::sync::Once = std::sync::Once::new();
        MUTE.call_once(|| unsafe { fo_mute_cxx_stderr() });
        let failed = |code: i32| Solution { status: Status::Failed, model_status: code, values: vec![], objective: f64::NAN };
        // SCIP's infinity is 1e20 (anything beyond counts as infinite); f64's own would turn into NaNs in its sums.
        let finite = |v: f64| v.clamp(-1e20, 1e20);
        let mut m = Model::new()
            .hide_output()
            .include_default_plugins()
            .create_prob("program")
            .set_obj_sense(ObjSense::Minimize);
        let vars: Vec<Variable> = self
            .cols
            .iter()
            .enumerate()
            .map(|(j, c)| {
                let ty = match (c.integer, c.lo >= 0.0 && c.hi <= 1.0) {
                    (true, true) => VarType::Binary,
                    (true, false) => VarType::Integer,
                    (false, _) => VarType::Continuous,
                };
                m.add_var(finite(c.lo), finite(c.hi), c.cost, &format!("c{j}"), ty)
            })
            .collect();
        for (i, (row, coefs)) in self.rows.iter().zip(self.merged_rows()).enumerate() {
            let vs: Vec<&Variable> = coefs.iter().map(|&(c, _)| &vars[c]).collect();
            let cs: Vec<f64> = coefs.iter().map(|&(_, v)| v).collect();
            m.add_cons(vs, &cs, finite(row.lo), finite(row.hi), &format!("r{i}"));
        }
        let configured = (|| -> Result<Model<ProblemCreated>, Retcode> {
            let mut m = m.set_int_param("randomization/randomseedshift", seed as i32)?;
            if let Some(t) = opts.time_limit {
                m = m.set_real_param("limits/time", t)?;
            }
            if let Some(n) = opts.mip_nodes {
                m = m.set_longint_param("limits/nodes", n.max(1))?;
            }
            if let Some(t) = opts.mip_integrality {
                m = m.set_real_param("numerics/feastol", t)?;
            }
            Ok(m)
        })();
        let Ok(mut m) = configured else { return failed(-1) };
        if let Some(stop) = &opts.stop {
            m.include_eventhdlr(
                "fo_stop",
                "ends the search when told to stop",
                Box::new(Stopper { stop: stop.clone(), sent: false }),
            );
        }
        if let Some(tracer) = &opts.trace {
            let watch = Watch { search: seed, tracer: tracer.clone(), last: f64::NEG_INFINITY };
            m.include_eventhdlr("fo_watch", "reports better solutions and bounds", Box::new(watch));
            (tracer.0)(TracePoint {
                search: seed,
                search_s: 0.0,
                nodes: 0,
                primal: f64::INFINITY,
                dual: f64::NEG_INFINITY,
                end: false,
            });
        }
        if let Some(s) = &opts.start {
            if s.len() == vars.len() {
                let sol = m.create_partial_sol();
                for ((c, v), &x) in self.cols.iter().zip(&vars).zip(s) {
                    if !x.is_nan() {
                        let x = x.clamp(c.lo, c.hi);
                        sol.set_val(v, if c.integer { x.round() } else { x });
                    }
                }
                // Refused (it cannot be completed to a solution): the search starts without it.
                let _ = m.add_sol(sol);
            }
        }
        // (SCIP's concurrent mode, deterministic, 4 threads on Py science 1: 20 000 nodes in 204 s for 290.4, the
        // serial search 107 s for 295.3; the start did not reach its searches. Hence [Options::searches]: whole
        // searches side by side, each with the start.)
        let Ok(m) = m.try_solve() else { return failed(-1) };
        if let Some(tracer) = &opts.trace {
            (tracer.0)(TracePoint {
                search: seed,
                search_s: m.solving_time(),
                nodes: m.n_nodes(),
                primal: unbounded(m.obj_val()),
                dual: unbounded(m.best_bound()),
                end: true,
            });
        }
        let st = m.status();
        let status = match st {
            russcip::Status::Optimal => Status::Optimal,
            russcip::Status::Infeasible => Status::Infeasible,
            russcip::Status::Unbounded | russcip::Status::Inforunbd => Status::Unbounded,
            // A limit (nodes, time) with a solution in hand.
            _ if m.n_sols() > 0 => Status::Feasible,
            _ => Status::Failed,
        };
        let (mut values, mut objective) = (Vec::new(), f64::NAN);
        if status.has_solution() {
            if let Some(best) = m.best_sol() {
                values = vars.iter().map(|v| best.val(v)).collect();
                objective = m.obj_val();
            }
        }
        if values.is_empty() && status.has_solution() {
            return failed(st as i32);
        }
        Solution { status, model_status: st as i32, values, objective }
    }

    /// The program passed to a new HiGHS instance (quiet, serial, seed 0); none if HiGHS refuses it.
    fn to_highs(&self) -> Option<Highs> {
        let n = self.cols.len();
        let m = self.rows.len();
        // Column-wise matrix, coefficients of one column in one row summed.
        let mut by_col: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        for (r, row) in self.rows.iter().enumerate() {
            for &(c, v) in &row.coefs {
                by_col[c].push((r, v));
            }
        }
        let mut start = Vec::with_capacity(n);
        let mut index = Vec::new();
        let mut value = Vec::new();
        for col in &mut by_col {
            col.sort_by_key(|e| e.0);
            start.push(index.len() as HighsInt);
            let mut i = 0;
            while i < col.len() {
                let r = col[i].0;
                let mut v = 0.0;
                while i < col.len() && col[i].0 == r {
                    v += col[i].1;
                    i += 1;
                }
                if v != 0.0 {
                    index.push(r as HighsInt);
                    value.push(v);
                }
            }
        }
        let cost: Vec<f64> = self.cols.iter().map(|c| c.cost).collect();
        let lower: Vec<f64> = self.cols.iter().map(|c| c.lo).collect();
        let upper: Vec<f64> = self.cols.iter().map(|c| c.hi).collect();
        let row_lower: Vec<f64> = self.rows.iter().map(|r| r.lo).collect();
        let row_upper: Vec<f64> = self.rows.iter().map(|r| r.hi).collect();
        let integrality: Vec<HighsInt> =
            self.cols.iter().map(|c| if c.integer { kHighsVarTypeInteger } else { kHighsVarTypeContinuous }).collect();
        let h = Highs::new();
        h.set_bool("output_flag", false);
        h.set_string("parallel", "off");
        h.set_int("threads", 1);
        h.set_int("random_seed", 0);
        let pass = unsafe {
            if self.is_mip() {
                Highs_passMip(
                    h.0,
                    n as HighsInt,
                    m as HighsInt,
                    index.len() as HighsInt,
                    kHighsMatrixFormatColwise,
                    kHighsObjSenseMinimize,
                    0.0,
                    cost.as_ptr(),
                    lower.as_ptr(),
                    upper.as_ptr(),
                    row_lower.as_ptr(),
                    row_upper.as_ptr(),
                    start.as_ptr(),
                    index.as_ptr(),
                    value.as_ptr(),
                    integrality.as_ptr(),
                )
            } else {
                Highs_passLp(
                    h.0,
                    n as HighsInt,
                    m as HighsInt,
                    index.len() as HighsInt,
                    kHighsMatrixFormatColwise,
                    kHighsObjSenseMinimize,
                    0.0,
                    cost.as_ptr(),
                    lower.as_ptr(),
                    upper.as_ptr(),
                    row_lower.as_ptr(),
                    row_upper.as_ptr(),
                    start.as_ptr(),
                    index.as_ptr(),
                    value.as_ptr(),
                )
            }
        };
        (pass != kHighsStatusError).then_some(h)
    }

    /// A linear program with HiGHS (the simplex, or with [Options::ipm] the interior point method).
    fn solve_highs(&self, opts: &Options) -> Solution {
        let (n, m) = (self.cols.len(), self.rows.len());
        let Some(h) = self.to_highs() else {
            return Solution { status: Status::Failed, model_status: -1, values: vec![], objective: f64::NAN };
        };
        if let Some(t) = opts.time_limit {
            h.set_double("time_limit", t);
        }
        if opts.ipm {
            h.set_string("solver", "ipm");
        }
        unsafe { Highs_run(h.0) };
        let ms = unsafe { Highs_getModelStatus(h.0) };
        let status = match ms {
            x if x == kHighsModelStatusOptimal => Status::Optimal,
            x if x == kHighsModelStatusInfeasible => Status::Infeasible,
            x if x == kHighsModelStatusUnbounded || x == kHighsModelStatusUnboundedOrInfeasible => Status::Unbounded,
            _ => Status::Failed,
        };
        let mut values = Vec::new();
        let mut objective = f64::NAN;
        if status.has_solution() {
            values = vec![0.0; n];
            let mut row_values = vec![0.0; m];
            let mut col_dual = vec![0.0; n];
            let mut row_dual = vec![0.0; m];
            unsafe {
                Highs_getSolution(
                    h.0,
                    values.as_mut_ptr(),
                    col_dual.as_mut_ptr(),
                    row_values.as_mut_ptr(),
                    row_dual.as_mut_ptr(),
                );
                objective = Highs_getObjectiveValue(h.0);
            }
        }
        Solution { status, model_status: ms, values, objective }
    }
}

extern "C" {
    /// Mutes C++'s std::cerr, where SoPlex writes its warnings (src/plan/quiet.cpp).
    fn fo_mute_cxx_stderr();
}

/// One HiGHS instance, destroyed when dropped.
struct Highs(*mut c_void);

impl Highs {
    fn new() -> Self {
        Highs(unsafe { Highs_create() })
    }
    fn set_bool(&self, k: &str, v: bool) {
        let k = CString::new(k).unwrap();
        unsafe { Highs_setBoolOptionValue(self.0, k.as_ptr(), v as HighsInt) };
    }
    fn set_int(&self, k: &str, v: i32) {
        let k = CString::new(k).unwrap();
        unsafe { Highs_setIntOptionValue(self.0, k.as_ptr(), v) };
    }
    fn set_double(&self, k: &str, v: f64) {
        let k = CString::new(k).unwrap();
        unsafe { Highs_setDoubleOptionValue(self.0, k.as_ptr(), v) };
    }
    fn set_string(&self, k: &str, v: &str) {
        let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
        unsafe { Highs_setStringOptionValue(self.0, k.as_ptr(), v.as_ptr()) };
    }
}

impl Drop for Highs {
    fn drop(&mut self) {
        unsafe { Highs_destroy(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_programs() {
        // min x + 2y, x + y >= 3, x <= 2.
        let mut p = Program::new();
        let x = p.add_col(0.0, 2.0, 1.0);
        let y = p.add_col(0.0, f64::INFINITY, 2.0);
        p.add_row(3.0, f64::INFINITY, vec![(x, 1.0), (y, 1.0)]);
        let s = p.solve(&Options::default());
        assert_eq!(s.status, Status::Optimal);
        assert!((s.value(x) - 2.0).abs() < 1e-9 && (s.value(y) - 1.0).abs() < 1e-9);
        assert!((s.objective - 4.0).abs() < 1e-9);
        // Infeasible.
        p.add_row(f64::NEG_INFINITY, 0.5, vec![(y, 1.0)]);
        assert_eq!(p.solve(&Options::default()).status, Status::Infeasible);
        // Fixed charge: x <= 10 y, y integer, x >= 1.5 => y = 1.
        let mut q = Program::new();
        let x = q.add_col(0.0, f64::INFINITY, 1.0);
        let y = q.add_int_col(0.0, 1.0, 5.0);
        q.add_row(f64::NEG_INFINITY, 0.0, vec![(x, 1.0), (y, -10.0)]);
        q.add_row(1.5, f64::INFINITY, vec![(x, 1.0)]);
        let s = q.solve(&Options { mip_nodes: Some(100), start: Some(vec![2.0, 1.0]), ..Default::default() });
        assert_eq!(s.status, Status::Optimal);
        assert!((s.value(y) - 1.0).abs() < 1e-9 && (s.objective - 6.5).abs() < 1e-9);
        // Coefficients on one column in one row add up.
        let mut r = Program::new();
        let x = r.add_col(0.0, f64::INFINITY, 1.0);
        r.add_row(4.0, 4.0, vec![(x, 1.0), (x, 1.0)]);
        assert!((r.solve(&Options::default()).value(x) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn integer_programs() {
        // min 3a + 2b - z with a, b whole: 2a + 2b + 2b >= 7 (b's coefficient given twice), z free above -inf but
        // z <= a + b. Best: a = 0, b = 2 (4 >= 3.5), z = 2: cost 4 - 2 = 2.
        let mut p = Program::new();
        let a = p.add_int_col(0.0, f64::INFINITY, 3.0);
        let b = p.add_int_col(0.0, 10.0, 2.0);
        let z = p.add_col(f64::NEG_INFINITY, f64::INFINITY, -1.0);
        p.add_row(7.0, f64::INFINITY, vec![(a, 2.0), (b, 2.0), (b, 2.0)]);
        p.add_row(f64::NEG_INFINITY, 0.0, vec![(z, 1.0), (a, -1.0), (b, -1.0)]);
        let s = p.solve(&Options { mip_nodes: Some(100), ..Default::default() });
        assert_eq!(s.status, Status::Optimal);
        assert!((s.value(a)).abs() < 1e-9 && (s.value(b) - 2.0).abs() < 1e-9 && (s.objective - 2.0).abs() < 1e-9);
        // A start that is no solution (a = b = 0 breaks the first row) is dropped, not trusted.
        let bad = Options { mip_nodes: Some(100), start: Some(vec![0.0, 0.0, 0.0]), ..Default::default() };
        assert!((p.solve(&bad).objective - 2.0).abs() < 1e-9);
        // An infeasible program says so.
        p.add_row(f64::NEG_INFINITY, 1.0, vec![(b, 1.0), (a, 1.0)]);
        assert_eq!(p.solve(&Options::default()).status, Status::Infeasible);
    }

    #[test]
    fn searches_side_by_side_answer_the_same_whatever_runs_at_once_and_report_how_they_go() {
        // A knapsack with many optima of one value: min -sum(v x) with sum(w x) <= cap, x binary.
        let mut p = Program::new();
        let items: Vec<(f64, f64)> = (0..24).map(|k| (3.0 + (k % 5) as f64, 2.0 + (k % 7) as f64)).collect();
        let xs: Vec<usize> = items.iter().map(|&(v, _)| p.add_int_col(0.0, 1.0, -v)).collect();
        p.add_row(f64::NEG_INFINITY, 31.0, xs.iter().zip(&items).map(|(&x, &(_, w))| (x, w)).collect());
        let points = std::sync::Arc::new(std::sync::Mutex::new(Vec::<TracePoint>::new()));
        let sink = points.clone();
        let tracer = Tracer(std::sync::Arc::new(move |pt| sink.lock().unwrap().push(pt)));
        let opts = |threads: usize, trace: Option<Tracer>| Options {
            mip_nodes: Some(200),
            searches: 3,
            threads,
            trace,
            ..Default::default()
        };
        let one = p.solve(&opts(1, Some(tracer)));
        let three = p.solve(&opts(3, None));
        assert!(one.status.has_solution());
        assert_eq!(one.values, three.values);
        assert_eq!(one.objective, three.objective);
        // The best of three is no worse than seed 0 alone (the one search there was before).
        assert!(one.objective <= p.solve(&Options { mip_nodes: Some(200), ..Default::default() }).objective + 1e-9);
        let pts = points.lock().unwrap();
        for k in 0..3 {
            let mine: Vec<&TracePoint> = pts.iter().filter(|t| t.search == k).collect();
            assert!(mine.first().is_some_and(|t| !t.end && t.primal.is_infinite()), "search {k} starts");
            let last = mine.last().unwrap();
            assert!(
                last.end && last.primal.is_finite() && last.dual <= last.primal + 1e-9,
                "search {k} ends: {last:?}"
            );
        }
    }
}
