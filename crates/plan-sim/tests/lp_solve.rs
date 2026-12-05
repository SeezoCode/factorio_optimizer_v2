//! `plan-sim lp-solve` on small LP files with known answers: optimal (minimising and maximising), infeasible,
//! unbounded, bounds left out or null, a coefficient given twice, and several files in one call.

use plan_sim::lp_file::{self, Lp};
use serde_json::{json, Value};
use std::path::PathBuf;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("plan-sim-lp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Dir(d)
    }

    fn write(&self, name: &str, v: &Value) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, v.to_string()).unwrap();
        p.to_str().unwrap().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn solved(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{path}.sol.json")).unwrap()).unwrap()
}

fn x(sol: &Value) -> Vec<f64> {
    sol["x"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-7 * b.abs().max(1.0)
}

#[test]
fn optimal_max_and_min() {
    let d = Dir::new("opt");
    // max 3x + 2y: x + y <= 4, x + 3y <= 6, 0 <= x <= 3 -> x = 3, y = 1, 11
    let a = d.write(
        "a.json",
        &json!({"vars": [{"lb": 0, "ub": 3, "obj": 3}, {"lb": 0, "ub": null, "obj": 2}],
                "cons": [{"lb": null, "ub": 4, "terms": [[0, 1], [1, 1]]}, {"ub": 6, "terms": [[0, 1], [1, 3.0]]}],
                "maximize": true}),
    );
    // min x + y: x + 2y >= 4, 3x + y >= 6 -> x = 1.6, y = 1.2, 2.8
    let b = d.write(
        "b.json",
        &json!({"vars": [{"obj": 1.0}, {"obj": 1.0}],
                "cons": [{"lb": 4, "terms": [[0, 1], [1, 2]]}, {"lb": 6, "ub": null, "terms": [[0, 3], [1, 1]]}]}),
    );
    let mut out = Vec::new();
    lp_file::run(&[format!("{a},{b}")], &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].starts_with(&format!("LPFILE {a}: OPTIMAL objective ")), "{text}");
    assert!(lines[1].starts_with(&format!("LPFILE {b}: OPTIMAL objective ")), "{text}");
    let sa = solved(&a);
    assert_eq!(sa["status"], "OPTIMAL");
    assert!(near(sa["objective"].as_f64().unwrap(), 11.0), "{sa}");
    let xa = x(&sa);
    assert!(near(xa[0], 3.0) && near(xa[1], 1.0), "{xa:?}");
    let sb = solved(&b);
    assert!(near(sb["objective"].as_f64().unwrap(), 2.8), "{sb}");
    let xb = x(&sb);
    assert!(near(xb[0], 1.6) && near(xb[1], 1.2), "{xb:?}");
}

#[test]
fn infeasible_and_unbounded() {
    let d = Dir::new("bad");
    // x >= 2 by its bound, x <= 1 by a constraint
    let a = d.write("a.json", &json!({"vars": [{"lb": 2, "obj": 1}], "cons": [{"ub": 1, "terms": [[0, 1]]}]}));
    let sa = lp_file::solve_file(&a).unwrap();
    assert_eq!(sa.status, "INFEASIBLE");
    assert!(!sa.ok);
    assert!(sa.line(&a).ends_with("INFEASIBLE objective NaN"), "{}", sa.line(&a));
    let ja = solved(&a);
    assert_eq!(ja["objective"], 0.0);
    assert_eq!(x(&ja), [0.0]);
    // max x + y with x - y <= 1: unbounded (HiGHS may also call it infeasible or unbounded; never optimal)
    let b = d.write(
        "b.json",
        &json!({"vars": [{"obj": 1}, {"obj": 1}], "cons": [{"ub": 1, "terms": [[0, 1], [1, -1]]}], "maximize": true}),
    );
    let sb = lp_file::solve_file(&b).unwrap();
    assert!(!sb.ok, "{}", sb.status);
    assert!(["UNBOUNDED", "INFEASIBLE", "ABNORMAL"].contains(&sb.status.as_str()), "{}", sb.status);
}

#[test]
fn coefficients_and_bounds() {
    // a variable named twice in one constraint has the last coefficient (as OR-Tools' setCoefficient): 2x >= 4
    let lp = Lp::from_json(&json!({"vars": [{"obj": 1}], "cons": [{"lb": 4, "terms": [[0, 1.0], [0, 2.0]]}]})).unwrap();
    let s = lp.solve();
    assert_eq!(s.status, "OPTIMAL");
    assert!(near(s.x[0], 2.0), "{:?}", s.x);
    // a negative lower bound and no upper bound on a variable, a range constraint
    let lp = Lp::from_json(&json!({"vars": [{"lb": -5, "obj": 1}, {"lb": 0, "ub": 1, "obj": -1}],
                                   "cons": [{"lb": -3, "ub": 3, "terms": [[0, 1], [1, 1]]}]}))
    .unwrap();
    let s = lp.solve();
    assert!(near(s.objective, -5.0) && near(s.x[0], -4.0) && near(s.x[1], 1.0), "{} {:?}", s.objective, s.x);
    // a program writes back as it was read
    let v = json!({"vars": [{"lb": 0, "ub": null, "obj": 1.5}], "cons": [{"lb": 1.0, "ub": null, "terms": [[0, 2.0]]}],
                   "maximize": false});
    let lp = Lp::from_json(&v).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&lp.to_json()).unwrap(), v);
    // a term naming a variable that is not there
    assert!(Lp::from_json(&json!({"vars": [{"obj": 1}], "cons": [{"lb": 1, "terms": [[1, 1.0]]}]})).is_err());
    let mut out = Vec::new();
    assert!(lp_file::run(&[], &mut out).is_err());
    assert!(lp_file::run(&["/nonexistent/plan-sim.json".to_string()], &mut out).is_err());
}
