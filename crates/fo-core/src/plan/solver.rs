//! Linear and mixed-integer programs, solved by HiGHS (the Kotlin version used OR-Tools: GLOP for linear programs,
//! SCIP for the fixed-charge integer program).
//!
//! A [Program] is plain data (columns with bounds and costs, rows with bounds and coefficients); every [Program::solve]
//! hands the whole program to a fresh HiGHS instance, so changing costs or bounds between solves is just changing the
//! data (the Kotlin version reset the solver before each solve as well: a warm start stalled GLOP on Py's programs).
//! HiGHS runs serially here, so the same program gives the same answer whatever else the machine is doing.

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
    /// HiGHS's own model status (kHighsModelStatus), for messages.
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
    /// How far from whole an integer column's value may be and still count as whole (HiGHS: 1e-6). Where an integer
    /// column switches a continuous one on (x <= big * y), y = 1e-6 lets x run at big * 1e-6 for a sixth of y's cost.
    pub mip_integrality: Option<f64>,
    /// A solution to start from (an integer program's incumbent), one value per column.
    pub start: Option<Vec<f64>>,
    /// The interior point method instead of the (dual) simplex: a second try at a program the simplex gave up on.
    pub ipm: bool,
    /// Write the program to this file (MPS) before solving it, to try solver settings on it outside.
    pub write_mps: Option<String>,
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

    /// Solves the program from scratch.
    pub fn solve(&self, opts: &Options) -> Solution {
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
        let mip = self.is_mip();
        let h = Highs::new();
        h.set_bool("output_flag", false);
        h.set_string("parallel", "off");
        h.set_int("threads", 1);
        h.set_int("random_seed", 0);
        if let Some(t) = opts.time_limit {
            h.set_double("time_limit", t);
        }
        if let Some(nodes) = opts.mip_nodes {
            h.set_int("mip_max_nodes", nodes.clamp(0, i32::MAX as i64) as i32);
        }
        if let Some(t) = opts.mip_integrality {
            h.set_double("mip_feasibility_tolerance", t);
        }
        if opts.ipm {
            h.set_string("solver", "ipm");
        }
        let pass = unsafe {
            if mip {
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
        if pass == kHighsStatusError {
            return Solution { status: Status::Failed, model_status: -1, values: vec![], objective: f64::NAN };
        }
        if let Some(path) = &opts.write_mps {
            if let Ok(c) = CString::new(path.as_str()) {
                unsafe { Highs_writeModel(h.0, c.as_ptr()) };
            }
            // The start, one value per column, beside it.
            if let Some(s) = &opts.start {
                let text: String = s.iter().map(|v| format!("{v}\n")).collect();
                let _ = std::fs::write(format!("{path}.start"), text);
            }
        }
        if let Some(s) = &opts.start {
            if s.len() == n {
                unsafe {
                    Highs_setSolution(h.0, s.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null());
                }
            }
        }
        let run = unsafe { Highs_run(h.0) };
        let ms = unsafe { Highs_getModelStatus(h.0) };
        let primal = h.int_info("primal_solution_status");
        let status = match ms {
            x if x == kHighsModelStatusOptimal => Status::Optimal,
            x if x == kHighsModelStatusInfeasible => Status::Infeasible,
            x if x == kHighsModelStatusUnbounded || x == kHighsModelStatusUnboundedOrInfeasible => Status::Unbounded,
            // A limit (time, iterations, nodes) with a feasible solution in hand.
            _ if run != kHighsStatusError && primal == Some(kHighsSolutionStatusFeasible) && mip => Status::Feasible,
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
    fn int_info(&self, k: &str) -> Option<i32> {
        let k = CString::new(k).unwrap();
        let mut v: HighsInt = 0;
        let s = unsafe { Highs_getIntInfoValue(self.0, k.as_ptr(), &mut v) };
        (s != kHighsStatusError).then_some(v)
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
}
