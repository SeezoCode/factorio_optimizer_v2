//! Port of src/test/kotlin/LpFileTest.kt (a tool, not a test): solves linear programs written as JSON with the
//! planner's own solver (HiGHS here, through fo-core's `plan::solver`; the Kotlin version used OR-Tools GLOP) and
//! writes `<in>.sol.json` beside each.   `plan-sim lp-solve in.json[,in2.json ...]`
//!
//! In: `{"vars": [{"lb", "ub" (null = none), "obj"}], "cons": [{"lb", "ub" (null = none), "terms": [[var,
//! coefficient], ...]}], "maximize": false}`. Out: `{"status", "objective", "x"}` (zeros without a solution).

use crate::plan::read_json;
use crate::py::{Num, PyJson};
use anyhow::{anyhow, bail, Result};
use fo_core::plan::solver::{Options, Program, Status};
use fo_core::util::fmt::java_double;
use serde_json::Value;
use std::io::Write;

pub const USAGE: &str = "plan-sim lp-solve in.json[,in2.json ...]";

/// A bound as the writer gave it: an int or a float (margin writes `0` and `1.0`), or none.
pub type Bound = Option<Num>;

#[derive(Clone, Debug)]
pub struct Var {
    pub lb: Bound,
    pub ub: Bound,
    pub obj: f64,
}

#[derive(Clone, Debug)]
pub struct Con {
    pub lb: Bound,
    pub ub: Bound,
    pub terms: Vec<(usize, f64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Lp {
    pub vars: Vec<Var>,
    pub cons: Vec<Con>,
    pub maximize: bool,
}

pub struct LpSolution {
    /// As OR-Tools names it: OPTIMAL, FEASIBLE, INFEASIBLE, UNBOUNDED, ABNORMAL.
    pub status: String,
    pub objective: f64,
    pub x: Vec<f64>,
    pub ok: bool,
}

fn bound_json(b: &Bound) -> PyJson {
    match b {
        None => PyJson::Null,
        Some(Num::I(i)) => PyJson::Int(*i),
        Some(Num::F(x)) => PyJson::Float(*x),
    }
}

fn bound_of(v: Option<&Value>) -> Result<Bound> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => Ok(Some(match n.as_i64() {
            Some(i) if !n.is_f64() => Num::I(i),
            _ => Num::F(n.as_f64().ok_or_else(|| anyhow!("bound {n}"))?),
        })),
        Some(v) => bail!("a bound is a number or null ({v})"),
    }
}

impl Lp {
    /// The program as margin.py's json.dump wrote it.
    pub fn to_json(&self) -> String {
        let vars = self
            .vars
            .iter()
            .map(|v| {
                PyJson::Dict(vec![
                    ("lb".into(), bound_json(&v.lb)),
                    ("ub".into(), bound_json(&v.ub)),
                    ("obj".into(), PyJson::Float(v.obj)),
                ])
            })
            .collect();
        let cons = self
            .cons
            .iter()
            .map(|c| {
                PyJson::Dict(vec![
                    ("lb".into(), bound_json(&c.lb)),
                    ("ub".into(), bound_json(&c.ub)),
                    (
                        "terms".into(),
                        PyJson::List(
                            c.terms
                                .iter()
                                .map(|&(k, a)| PyJson::List(vec![PyJson::Int(k as i64), PyJson::Float(a)]))
                                .collect(),
                        ),
                    ),
                ])
            })
            .collect();
        PyJson::Dict(vec![
            ("vars".into(), PyJson::List(vars)),
            ("cons".into(), PyJson::List(cons)),
            ("maximize".into(), PyJson::Bool(self.maximize)),
        ])
        .dump()
    }

    pub fn from_json(v: &Value) -> Result<Lp> {
        let vars = v
            .get("vars")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("no vars"))?
            .iter()
            .map(|e| {
                Ok(Var {
                    lb: bound_of(e.get("lb"))?,
                    ub: bound_of(e.get("ub"))?,
                    obj: bound_of(e.get("obj"))?.map_or(0.0, Num::f),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let cons = v
            .get("cons")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("no cons"))?
            .iter()
            .map(|e| {
                let terms = e
                    .get("terms")
                    .and_then(Value::as_array)
                    .ok_or_else(|| anyhow!("a constraint without terms"))?
                    .iter()
                    .map(|t| {
                        let k = t.get(0).and_then(Value::as_u64).ok_or_else(|| anyhow!("term {t}"))? as usize;
                        let a = t.get(1).and_then(Value::as_f64).ok_or_else(|| anyhow!("term {t}"))?;
                        if k >= vars.len() {
                            bail!("term {t}: no variable {k}");
                        }
                        Ok((k, a))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Con { lb: bound_of(e.get("lb"))?, ub: bound_of(e.get("ub"))?, terms })
            })
            .collect::<Result<Vec<_>>>()?;
        let maximize = v.get("maximize").and_then(Value::as_bool).unwrap_or(false);
        Ok(Lp { vars, cons, maximize })
    }

    /// Solves it as LpFileTest did: missing bounds are 0 and none for a variable, none for a constraint; a variable's
    /// coefficient given twice in a row is the last one (MPConstraint.setCoefficient); 300 s at most.
    pub fn solve(&self) -> LpSolution {
        let inf = f64::INFINITY;
        let sign = if self.maximize { -1.0 } else { 1.0 };
        let mut p = Program::new();
        for v in &self.vars {
            p.add_col(v.lb.map_or(0.0, Num::f), v.ub.map_or(inf, Num::f), sign * v.obj);
        }
        for c in &self.cons {
            let mut terms: Vec<(usize, f64)> = Vec::new();
            for &(k, a) in &c.terms {
                match terms.iter_mut().find(|e| e.0 == k) {
                    Some(e) => e.1 = a,
                    None => terms.push((k, a)),
                }
            }
            p.add_row(c.lb.map_or(-inf, Num::f), c.ub.map_or(inf, Num::f), terms);
        }
        let s = p.solve(&Options { time_limit: Some(300.0), ..Default::default() });
        let ok = matches!(s.status, Status::Optimal | Status::Feasible);
        LpSolution {
            status: s.status.to_string(),
            objective: if ok { sign * s.objective } else { f64::NAN },
            x: if ok { s.values } else { vec![0.0; self.vars.len()] },
            ok,
        }
    }
}

impl LpSolution {
    /// `<in>.sol.json` as LpFileTest wrote it (kotlinx JSON, Java's Double.toString).
    pub fn to_json(&self) -> String {
        let x: Vec<String> = self.x.iter().map(|&v| java_double(v)).collect();
        format!(
            "{{\"status\":\"{}\",\"objective\":{},\"x\":[{}]}}",
            self.status,
            java_double(if self.ok { self.objective } else { 0.0 }),
            x.join(",")
        )
    }

    /// The line LpFileTest printed.
    pub fn line(&self, path: &str) -> String {
        format!("LPFILE {}: {} objective {}", path, self.status, java_double(self.objective))
    }
}

/// Solves one LP file and writes its solution beside it.
pub fn solve_file(path: &str) -> Result<LpSolution> {
    let lp = Lp::from_json(&read_json(path)?)?;
    let sol = lp.solve();
    std::fs::write(format!("{path}.sol.json"), sol.to_json())?;
    Ok(sol)
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.len() != 1 {
        bail!("usage: {USAGE}");
    }
    for path in args[0].split(',') {
        let sol = solve_file(path)?;
        writeln!(out, "{}", sol.line(path))?;
    }
    Ok(())
}
