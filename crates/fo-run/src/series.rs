//! A sim or check run over game time (the job's checks.history_s, the check option --history-s), for the browser UI's
//! graphs: at every sample, the crafts so far by recipe and what each target's output took so far, with their plans.
//! The flow model samples them in its series (flow_sim::run::Options::series_every_s), the game in the verify mod's
//! report "history". Written as <phase>/series.json:
//!
//! ```text
//! { "kind": "model" | "game", "level": "L0", "label": "plain", "every_s": 60, "warmup_s": 7200, "measure_s": 79200,
//!   "t": [60, 120, ...],                                     game seconds from the build
//!   "outputs": [{ "item", "plan_per_s", "total": [...] }],    items each target's output took so far, at each t
//!   "recipes": [{ "recipe", "machines", "plan_crafts_per_s", "total": [...] }] }   crafts so far, at each t
//! ```
//!
//! The plan's recipes are named as the planner names them ("agar#250": a fluid ingredient's temperature after the
//! mark); the game and the model count crafts by the recipe's own name, so the plan's are summed by that.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// One sample: game seconds from the build, crafts so far by recipe, items each output took so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub t_s: f64,
    pub crafts: BTreeMap<String, f64>,
    pub out: BTreeMap<String, f64>,
}

/// What a series is of: the phase's kind, level and window.
#[derive(Clone, Debug, Default)]
pub struct Head {
    /// "model" (sim) or "game" (check).
    pub kind: String,
    pub level: String,
    pub label: String,
    pub every_s: f64,
    pub warmup_s: f64,
    pub measure_s: f64,
}

fn num_map(v: Option<&Value>) -> BTreeMap<String, f64> {
    // (Lua writes an empty table as [].)
    v.and_then(|x| x.as_object())
        .map_or_else(BTreeMap::new, |m| m.iter().filter_map(|(k, x)| x.as_f64().map(|n| (k.clone(), n))).collect())
}

/// The flow model's series (flow_sim::run::Report::series: "t" in ticks from the build, "pf", "out").
pub fn from_model(series: &[Value]) -> Vec<Sample> {
    series
        .iter()
        .map(|s| Sample {
            t_s: s.get("t").and_then(|t| t.as_f64()).unwrap_or(0.0) / 60.0,
            crafts: num_map(s.get("pf")),
            out: num_map(s.get("out")),
        })
        .collect()
}

/// The verify mod's history (the check report's "history": "t" in game seconds from the build, "pf", "out").
pub fn from_game(report: &Value) -> Vec<Sample> {
    report
        .get("history")
        .and_then(|h| h.as_array())
        .map_or(&[][..], |a| a.as_slice())
        .iter()
        .map(|s| Sample {
            t_s: s.get("t").and_then(|t| t.as_f64()).unwrap_or(0.0),
            crafts: num_map(s.get("pf")),
            out: num_map(s.get("out")),
        })
        .collect()
}

/// The plan's crafts/s and machines by recipe (its own name: before the temperature mark).
pub fn plan_recipes(plan: &Value) -> BTreeMap<String, (f64, usize)> {
    let mut by: BTreeMap<String, (f64, usize)> = BTreeMap::new();
    for m in plan.get("machines").and_then(|m| m.as_array()).map_or(&[][..], |a| a.as_slice()) {
        let Some(r) = m.get("recipe").and_then(|r| r.as_str()) else { continue };
        let name = r.split('#').next().unwrap_or(r).to_string();
        let e = by.entry(name).or_default();
        e.0 += m.get("crafts").and_then(|c| c.as_f64()).unwrap_or(0.0);
        e.1 += 1;
    }
    by
}

/// The series document: [targets] are the job's (item, items/s planned), [plan] the run's plan.json.
pub fn document(head: &Head, samples: &[Sample], plan: Option<&Value>, targets: &[(String, f64)]) -> Value {
    let planned = plan.map(plan_recipes).unwrap_or_default();
    let mut names: Vec<&String> = planned.keys().collect();
    for s in samples {
        names.extend(s.crafts.keys());
    }
    names.sort();
    names.dedup();
    // (A recipe or output missing from a sample has what it had before: none at first.)
    let totals = |pick: &dyn Fn(&Sample) -> Option<f64>| -> Vec<f64> {
        let mut last = 0.0;
        samples
            .iter()
            .map(|s| {
                last = pick(s).unwrap_or(last);
                last
            })
            .collect()
    };
    let recipes: Vec<Value> = names
        .iter()
        .map(|r| {
            let (crafts, machines) = planned.get(*r).copied().unwrap_or((0.0, 0));
            json!({
                "recipe": r,
                "machines": machines,
                "plan_crafts_per_s": crafts,
                "total": totals(&|s: &Sample| s.crafts.get(*r).copied()),
            })
        })
        .collect();
    let outputs: Vec<Value> = targets
        .iter()
        .map(|(item, per_s)| {
            json!({
                "item": item,
                "plan_per_s": per_s,
                "total": totals(&|s: &Sample| s.out.get(item).copied()),
            })
        })
        .collect();
    let mut doc = Map::new();
    doc.insert("kind".into(), json!(head.kind));
    doc.insert("level".into(), json!(head.level));
    doc.insert("label".into(), json!(head.label));
    doc.insert("every_s".into(), json!(head.every_s));
    doc.insert("warmup_s".into(), json!(head.warmup_s));
    doc.insert("measure_s".into(), json!(head.measure_s));
    doc.insert("t".into(), json!(samples.iter().map(|s| s.t_s).collect::<Vec<_>>()));
    doc.insert("outputs".into(), json!(outputs));
    doc.insert("recipes".into(), json!(recipes));
    Value::Object(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_from_the_model_and_the_plan() {
        let series = vec![
            json!({"t": 3600, "pf": {"agar": 1, "flask": 2}, "out": {"py-science-pack-1": 0}}),
            json!({"t": 7200, "pf": {"agar": 3, "flask": 4, "stopper": 1}, "out": {"py-science-pack-1": 2}}),
        ];
        let plan = json!({"machines": [
            {"recipe": "agar#250", "crafts": 0.01},
            {"recipe": "agar#250", "crafts": 0.02},
            {"recipe": "flask", "crafts": 0.05},
        ]});
        let head = Head { kind: "model".into(), level: "L0".into(), every_s: 60.0, ..Default::default() };
        let d = document(&head, &from_model(&series), Some(&plan), &[("py-science-pack-1".into(), 0.02)]);
        assert_eq!(d["t"], json!([60.0, 120.0]));
        let r = d["recipes"].as_array().unwrap();
        assert_eq!(r.iter().map(|x| x["recipe"].as_str().unwrap()).collect::<Vec<_>>(), ["agar", "flask", "stopper"]);
        assert_eq!(r[0]["machines"], json!(2));
        assert!((r[0]["plan_crafts_per_s"].as_f64().unwrap() - 0.03).abs() < 1e-12);
        assert_eq!(r[0]["total"], json!([1.0, 3.0]));
        // (stopper: not in the plan, none in the first sample.)
        assert_eq!(r[2]["machines"], json!(0));
        assert_eq!(r[2]["total"], json!([0.0, 1.0]));
        assert_eq!(d["outputs"][0]["total"], json!([0.0, 2.0]));
        assert_eq!(d["outputs"][0]["plan_per_s"], json!(0.02));
    }

    #[test]
    fn a_series_from_the_game_reads_lua_empty_tables() {
        let report = json!({"history": [
            {"t": 60, "phase": "warmup", "pf": [], "out": []},
            {"t": 120, "phase": "measure", "pf": {"flask": 5}, "out": {"py-science-pack-1": 1}},
        ]});
        let s = from_game(&report);
        assert_eq!(s.len(), 2);
        assert!(s[0].crafts.is_empty() && s[0].out.is_empty());
        assert_eq!(s[1].t_s, 120.0);
        assert_eq!(s[1].crafts["flask"], 5.0);
        assert!(from_game(&json!({})).is_empty());
    }
}
