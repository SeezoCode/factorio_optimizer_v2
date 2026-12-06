//! Port of tools/factorio-verify/nets.py: where an item goes in an in-game check. Each belt network that carries it,
//! or that its makers drop onto or its users take from, with those makers and users (status, crafts while measured,
//! what they hold of it), the items on its belts, and the edge sinks and sources on it.
//!
//! The networks are the check's own ids: "feeds"/"drops" per machine, "net" per edge port and, in a report written
//! with --dump, per belt (without the dump no belt counts, and a network shows only through its machines and ports).
//!
//! Difference from the script (its bug): a product's amount counts its chance (Factorio 2.1's independent and shared
//! probability; the script read a "probability" key the 2.1 data does not have, so every product counted in full:
//! 3431 products of Pyanodon's data have a chance below one) and its extra fraction. Recipes are found by their name
//! without quality too.

use super::{at, cut, entries, get_or_0, list, made_per_craft, num, pad, py_str, s, taken_per_craft, text, whole};
use super::{CheckOut, GameData};
use crate::py::{fixed, fmt_g, ljust};
use indexmap::IndexMap;
use serde_json::Value;

/// The networks of [item].
pub fn nets(out: &CheckOut, data: &GameData, item: &str) -> String {
    let r = &out.report;
    // Networks by their id as Python prints it (an int, or None for a belt or machine without one).
    let mut on_belts: IndexMap<String, f64> = IndexMap::new();
    let mut belts: IndexMap<String, usize> = IndexMap::new();
    for b in list(r.get("dump_belts")) {
        let n = crate::py::fsum(list(b.get("lanes")).iter().map(|l| num(l.get(item))));
        if n != 0.0 {
            let k = py_str(b.get("net"));
            *on_belts.entry(k.clone()).or_default() += n;
            *belts.entry(k).or_default() += 1;
        }
    }
    let ids = |v: Option<&Value>| -> Vec<String> {
        let l = list(v);
        if l.is_empty() {
            vec!["None".into()]
        } else {
            l.iter().map(|n| py_str(Some(n))).collect()
        }
    };
    let mut makers: IndexMap<String, Vec<&Value>> = IndexMap::new();
    let mut users: IndexMap<String, Vec<&Value>> = IndexMap::new();
    for m in out.machines() {
        let Some(rec) = data.recipe(s(m.get("recipe"))) else { continue };
        if made_per_craft(rec, item) > 0.0 {
            for n in ids(m.get("drops")) {
                makers.entry(n).or_default().push(m);
            }
        }
        if taken_per_craft(rec, item) > 0.0 {
            for n in ids(m.get("feeds")) {
                users.entry(n).or_default().push(m);
            }
        }
    }
    let has = |p: &Value| p.get("per_s").and_then(|ps| ps.get(item)).is_some();
    let mut sinks: IndexMap<String, Vec<&Value>> = IndexMap::new();
    for o in list(r.get("outputs")) {
        let k = py_str(o.get("net"));
        if has(o) || on_belts.contains_key(&k) {
            sinks.entry(k).or_default().push(o);
        }
    }
    let mut sources: IndexMap<String, Vec<&Value>> = IndexMap::new();
    for i in list(r.get("inputs")) {
        if has(i) {
            sources.entry(py_str(i.get("net"))).or_default().push(i);
        }
    }
    let mut nets: Vec<&String> =
        on_belts.keys().chain(makers.keys()).chain(users.keys()).chain(sources.keys()).collect();
    nets.sort();
    nets.dedup();
    let held = |k: &String| on_belts.get(k).copied().unwrap_or(0.0);
    nets.sort_by(|a, b| held(b).partial_cmp(&held(a)).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.cmp(b)));
    let secs = num(r.get("measured_s"));
    let empty = vec![];
    let mut lines = vec![];
    for n in nets {
        lines.push(format!("net {n}: {} on {} belts", whole(held(n)), belts.get(n).copied().unwrap_or(0)));
        for src in sources.get(n).unwrap_or(&empty) {
            let rate = num(src.get("per_s").and_then(|p| p.get(item)));
            lines.push(format!("  source {} {}/s", at(src), fixed(rate, 3)));
        }
        for m in makers.get(n).unwrap_or(&empty) {
            let rec = data.recipe(s(m.get("recipe"))).expect("a maker's recipe");
            let rate = num(m.get("crafts")) * made_per_craft(rec, item) / secs;
            lines.push(format!(
                "  maker  {} {} {} {} crafts ({}/s)  holds {}",
                cut(&py_str(m.get("recipe")), 30),
                at(m),
                cut(&py_str(m.get("status")), 24),
                pad(m.get("crafts"), 5),
                fixed(rate, 3),
                get_or_0(m.get("output"), item)
            ));
        }
        for m in users.get(n).unwrap_or(&empty) {
            let rec = data.recipe(s(m.get("recipe"))).expect("a user's recipe");
            let need = taken_per_craft(rec, item);
            lines.push(format!(
                "  user   {} {} {} {} crafts ({}/s)  holds {} of {} a craft",
                cut(&py_str(m.get("recipe")), 30),
                at(m),
                cut(&py_str(m.get("status")), 24),
                pad(m.get("crafts"), 5),
                fixed(num(m.get("crafts")) * need / secs, 3),
                get_or_0(m.get("input"), item),
                fmt_g(need)
            ));
        }
        for o in sinks.get(n).unwrap_or(&empty) {
            let kind = if o.get("overflow").is_some_and(crate::py::truthy) {
                "overflow"
            } else if o.get("mixed").is_some_and(crate::py::truthy) {
                "mixed"
            } else {
                "sink"
            };
            let rates: Vec<String> = entries(o.get("per_s"))
                .filter(|(_, v)| num(Some(v)) != 0.0)
                .map(|(k, v)| format!("{k} {}/s", fixed(num(Some(v)), 3)))
                .collect();
            lines.push(format!("  {} {} {}", ljust(kind, 8), at(o), rates.join(", ")));
        }
    }
    text(&lines)
}
