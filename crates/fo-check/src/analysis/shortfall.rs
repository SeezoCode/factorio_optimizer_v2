//! Port of tools/factorio-verify/shortfall.py: why a factory fell short in an in-game check. From the machines making
//! the target: what each stood short of at the end, who makes that, and what those stood short of in turn, as a tree
//! (each machine once), with each machine's crafts against its plan and the statuses it spent its time in. (why
//! starts from a recipe and digs for the roots.)
//!
//! A machine line shows its recipe, place, status at the end, crafts while measured against its plan, and in brackets
//! the two statuses it spent most time in; "short:" lists the ingredients it held less than one craft of (fluids from
//! its fluid boxes, at a temperature the recipe takes).
//!
//! Differences from the script (its bugs): the plan per machine is the plan the factory was built from (the blocks'
//! rebalanced plan when there is one); the script divided plan.json's crafts by plan.json's machine count, which in a
//! factory of blocks is not the number built (chemical science: 487 planned, 539 built). A fluid held at a
//! temperature the recipe does not take does not count as held. Without an item or a job file, the targets are the
//! job's of the output folder.

use super::{at, cut, entries, ffix, fluid_held, list, num, pad, place, py_total, s, text, CheckOut, GameData};
use crate::py::{base, fmt_g, PyNum};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::HashSet;

/// The tree of [targets]' makers, [depth] levels deep at most.
pub fn shortfall(out: &CheckOut, data: &GameData, targets: &[String], depth: i64) -> String {
    let secs = num(out.report.get("measured_s"));
    let mut planned: IndexMap<&str, f64> = IndexMap::new();
    let mut count: IndexMap<&str, usize> = IndexMap::new();
    for m in list(out.plan.as_ref().and_then(|p| p.get("machines"))) {
        let r = base(s(m.get("recipe")));
        *planned.entry(r).or_default() += num(m.get("crafts"));
        *count.entry(r).or_default() += 1;
    }
    let mut makers: IndexMap<&str, Vec<&Value>> = IndexMap::new();
    for m in out.machines() {
        if let Some(rec) = data.recipe(s(m.get("recipe"))) {
            for p in &rec.products {
                makers.entry(p.name.as_str()).or_default().push(m);
            }
        }
    }
    let mut w = Walk { data, makers, planned, count, secs, seen: HashSet::new(), lines: vec![] };
    for t in targets {
        w.walk(t, depth, "");
    }
    text(&w.lines)
}

struct Walk<'a> {
    data: &'a GameData,
    makers: IndexMap<&'a str, Vec<&'a Value>>,
    planned: IndexMap<&'a str, f64>,
    count: IndexMap<&'a str, usize>,
    secs: f64,
    seen: HashSet<(u64, u64)>,
    lines: Vec<String>,
}

impl Walk<'_> {
    /// The ingredients [m] held less than a craft of: (name, held, needed).
    fn short_of(&self, m: &Value) -> Vec<(String, f64, f64)> {
        let Some(rec) = self.data.recipe(s(m.get("recipe"))) else { return vec![] };
        let input = m.get("input");
        rec.ingredients
            .iter()
            .map(|i| {
                let held = if i.is_fluid() {
                    fluid_held(m, i).unwrap_or(0.0)
                } else {
                    crate::py::fsum(entries(input).filter(|(k, _)| **k == i.name).map(|(_, v)| num(Some(v))))
                };
                (i.name.clone(), held, i.amount)
            })
            .filter(|(_, held, need)| held < need)
            .collect()
    }

    fn line(&self, m: &Value) -> String {
        let r = base(s(m.get("recipe")));
        let n = self.count.get(r).copied().unwrap_or(0).max(1);
        let plan_crafts = self.planned.get(r).copied().unwrap_or(0.0) / n as f64 * self.secs;
        let statuses: Vec<(&String, &Value)> = entries(m.get("statuses")).collect();
        let mut top = statuses.clone();
        top.sort_by(|a, b| num(Some(b.1)).partial_cmp(&num(Some(a.1))).unwrap_or(std::cmp::Ordering::Equal));
        let tot = py_total(statuses.iter().map(|(_, v)| *v));
        let tot = if tot.is_zero() { PyNum::Int(1) } else { tot };
        let st: Vec<String> = top
            .iter()
            .take(2)
            .map(|(k, v)| {
                let share = match (PyNum::of(v), tot) {
                    (PyNum::Int(v), PyNum::Int(t)) => PyNum::Int((100 * v).div_euclid(t)),
                    (v, t) => PyNum::Float((100.0 * v.f() / t.f()).floor()),
                };
                format!("{k} {}%", share.str())
            })
            .collect();
        format!(
            "{} {} {} {} of {} planned  [{}]",
            cut(r, 34),
            at(m),
            cut(s(m.get("status")), 26),
            pad(m.get("crafts"), 4),
            ffix(plan_crafts, 6, 1),
            st.join(", ")
        )
    }

    fn walk(&mut self, item: &str, depth: i64, pad: &str) {
        let ms = self.makers.get(item).cloned().unwrap_or_default();
        if ms.is_empty() {
            self.lines.push(format!("{pad}{item}: no machine makes it (an input)"));
            return;
        }
        for m in ms {
            if !self.seen.insert(place(m)) {
                self.lines.push(format!("{pad}{item} <- {} {} (above)", base(s(m.get("recipe"))), at(m)));
                continue;
            }
            let sh = self.short_of(m);
            let l = self.line(m);
            self.lines.push(format!("{pad}{item} <- {l}"));
            if !sh.is_empty() {
                let parts: Vec<String> =
                    sh.iter().map(|(n, h, need)| format!("{n} {}/{}", fmt_g(*h), fmt_g(*need))).collect();
                self.lines.push(format!("{pad}    short: {}", parts.join(", ")));
            }
            let status = s(m.get("status"));
            if depth > 0 && !matches!(status, "working" | "full_output" | "output_full") {
                for (n, _, _) in &sh {
                    self.walk(n, depth - 1, &format!("{pad}    "));
                }
            }
        }
    }
}
