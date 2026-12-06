//! Port of tools/factorio-verify/why.py: why a machine does not craft in game. What it waits for, then why each maker
//! of that does not make it, and so on down to the roots: a maker that works but is too slow ("made some: share or
//! route"), one standing with full output (and which of its products is stuck), an item nothing in the factory makes.
//!
//! Differences from the script (its bugs): a recipe the game data does not have, or one no machine runs, is said so
//! (the script stopped with a TypeError, or printed nothing); machines are found by the recipe's name without quality
//! too; a fluid at a temperature the recipe does not take does not count as held, an exact temperature included.

use super::{at, entries, fluid_held, list, num, place, py_str, py_total, s, text, CheckOut, GameData};
use crate::py::{base, hash_base, str_value};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// The waits of every machine of [recipe], [depth] levels deep at most.
pub fn why(out: &CheckOut, data: &GameData, recipe: &str, depth: i64) -> String {
    let machines = out.machines();
    // Each machine's fluid boxes as an older check's dump gave them ("amount/fluid ..."; a missing fluid as "-").
    let mut fluids_of: HashMap<(u64, u64), &str> = HashMap::new();
    for q in list(out.report.get("dump_pipes")) {
        if q.get("status").is_some() && !s(q.get("get_fluid")).is_empty() {
            fluids_of.insert(place(q), s(q.get("get_fluid")));
        }
    }
    let mut makers: IndexMap<&str, Vec<&Value>> = IndexMap::new();
    let mut users: IndexMap<&str, Vec<&Value>> = IndexMap::new();
    for m in machines {
        let Some(rc) = data.recipe(s(m.get("recipe"))) else { continue };
        for p in &rc.products {
            makers.entry(p.name.as_str()).or_default().push(m);
        }
        for i in &rc.ingredients {
            users.entry(i.name.as_str()).or_default().push(m);
        }
    }
    let ours: Vec<&Value> = machines
        .iter()
        .filter(|m| {
            let r = s(m.get("recipe"));
            hash_base(r) == recipe || base(r) == recipe
        })
        .collect();
    if data.recipe(recipe).is_none() {
        return format!("recipe {recipe} is not in the game data\n");
    }
    if ours.is_empty() {
        return format!("no machine runs recipe {recipe}\n");
    }
    let mut w = Why { data, makers, users, fluids_of, seen: HashSet::new(), lines: vec![] };
    for m in ours {
        w.show(m, depth, "");
    }
    text(&w.lines)
}

struct Why<'a> {
    data: &'a GameData,
    makers: IndexMap<&'a str, Vec<&'a Value>>,
    users: IndexMap<&'a str, Vec<&'a Value>>,
    fluids_of: HashMap<(u64, u64), &'a str>,
    seen: HashSet<(u64, u64)>,
    lines: Vec<String>,
}

impl Why<'_> {
    /// What [m] lacks for a craft: items by name, fluids as "[name]".
    fn missing(&self, m: &Value) -> Vec<String> {
        let Some(rc) = self.data.recipe(s(m.get("recipe"))) else { return vec![] };
        let mut out = vec![];
        for i in &rc.ingredients {
            if i.type_ == "item" {
                let held =
                    crate::py::fsum(entries(m.get("input")).filter(|(k, _)| **k == i.name).map(|(_, v)| num(Some(v))));
                if held < i.amount {
                    out.push(i.name.clone());
                }
            }
            if i.type_ == "fluid" {
                match fluid_held(m, i) {
                    // The machine's own fluid boxes (newer checks).
                    Some(h) => {
                        if h < i.amount {
                            out.push(format!("[{}]", i.name));
                        }
                    }
                    // An older check's dump: a box of the fluid with a "-" amount, or none at all while the machine
                    // waits for fluid.
                    None => {
                        let g = self.fluids_of.get(&place(m)).copied().unwrap_or("");
                        let suffix = format!("/{}", i.name);
                        let first = g.split_whitespace().find(|b| b.ends_with(&suffix));
                        let short = match first {
                            Some(b) => b.starts_with('-'),
                            None => s(m.get("status")).contains("fluid"),
                        };
                        if short {
                            out.push(format!("[{}]", i.name));
                        }
                    }
                }
            }
        }
        out
    }

    fn show(&mut self, m: &Value, depth: i64, ind: &str) {
        let tag = format!(
            "{} @{} {} crafts {}",
            py_str(m.get("recipe")),
            at(m),
            py_str(m.get("status")),
            py_str(m.get("crafts"))
        );
        if !self.seen.insert(place(m)) {
            self.lines.push(format!("{ind}{tag} (above)"));
            return;
        }
        self.lines.push(format!("{ind}{tag}"));
        if depth <= 0 {
            return;
        }
        if s(m.get("status")).contains("full_output") {
            let Some(rc) = self.data.recipe(s(m.get("recipe"))) else { return };
            for p in &rc.products {
                let n = p.name.as_str();
                let us: Vec<&Value> = self
                    .users
                    .get(n)
                    .map_or(&[][..], |v| &v[..])
                    .iter()
                    .copied()
                    .filter(|u| !std::ptr::eq(*u, m))
                    .collect();
                let busy = us.iter().filter(|u| num(u.get("crafts")) > 0.0).count();
                let held = m.get("output").and_then(|o| o.get(n)).map_or_else(String::new, str_value);
                self.lines.push(format!("{ind}  product {n}: {} users, {busy} crafting; held {held}", us.len()));
            }
            return;
        }
        for it in self.missing(m) {
            let name = it.trim_matches(|c| c == '[' || c == ']').to_string();
            let mk: Vec<&Value> = self.makers.get(name.as_str()).cloned().unwrap_or_default();
            let made = py_total(mk.iter().filter_map(|x| x.get("crafts")));
            self.lines.push(format!("{ind}  waits {it}: {} makers, made {}", mk.len(), made.str()));
            let mut by_crafts = mk.clone();
            by_crafts.sort_by(|a, b| {
                num(b.get("crafts")).partial_cmp(&num(a.get("crafts"))).unwrap_or(std::cmp::Ordering::Equal)
            });
            for x in by_crafts.into_iter().take(2) {
                if num(x.get("crafts")) > 0.0 {
                    self.lines.push(format!(
                        "{ind}    {} @{} crafts {} {} (made some: share or route)",
                        py_str(x.get("recipe")),
                        at(x),
                        py_str(x.get("crafts")),
                        py_str(x.get("status"))
                    ));
                } else {
                    self.show(x, depth - 1, &format!("{ind}    "));
                }
            }
        }
    }
}
