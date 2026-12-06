//! Port of tools/factorio-verify/stall.py: where a factory stalls in game. Per item the idle machines (no craft while
//! measured) are short of: how many wait for it, and whether anything made it while measured (its makers' crafts and
//! statuses). Items no maker made, waited on by many, are the roots.
//!
//! Differences from the script (its bugs): a recipe is found by its name without quality too (the script looked up
//! `name@quality` as it was and left such machines out); a fluid at a temperature the recipe does not take does not
//! count as held, an exact temperature included (the script read the minimum and maximum only).

use super::{entries, fluid_held, num, py_total, s, text, CheckOut, GameData};
use crate::py::{ljust, repr_value, rjust};
use indexmap::IndexMap;
use serde_json::Value;
use std::collections::BTreeSet;

/// The [top] items most machines wait for.
pub fn stall(out: &CheckOut, data: &GameData, top: usize) -> String {
    let mut waiting: IndexMap<String, Vec<&Value>> = IndexMap::new();
    let mut makers: IndexMap<&str, Vec<&Value>> = IndexMap::new();
    let machines = out.machines();
    for m in machines {
        let Some(rc) = data.recipe(s(m.get("recipe"))) else { continue };
        for p in &rc.products {
            makers.entry(p.name.as_str()).or_default().push(m);
        }
        if num(m.get("crafts")) > 0.0 {
            continue;
        }
        let st = s(m.get("status"));
        if st.contains("shortage") || st.contains("no_ingredients") {
            for i in &rc.ingredients {
                if i.type_ == "item" {
                    let held = crate::py::fsum(
                        entries(m.get("input")).filter(|(k, _)| **k == i.name).map(|(_, v)| num(Some(v))),
                    );
                    if held < i.amount {
                        waiting.entry(i.name.clone()).or_default().push(m);
                    }
                } else if i.type_ == "fluid" && st.contains("fluid") {
                    // Without the machine's fluid boxes in the report (older checks), every fluid of a fluid-short
                    // machine counts.
                    if fluid_held(m, i).is_none_or(|h| h < i.amount) {
                        waiting.entry(format!("[{}]", i.name)).or_default().push(m);
                    }
                }
            }
        }
    }
    let crafted = machines.iter().filter(|m| num(m.get("crafts")) > 0.0).count();
    let mut lines = vec![format!("{crafted} of {} machines crafted while measured", machines.len())];
    let mut items: Vec<(&String, &Vec<&Value>)> = waiting.iter().collect();
    items.sort_by_key(|(_, ws)| std::cmp::Reverse(ws.len()));
    for (item, ws) in items.into_iter().take(top) {
        let mk = makers.get(item.trim_matches(|c| c == '[' || c == ']')).map_or(&[][..], |v| &v[..]);
        let made = py_total(mk.iter().filter_map(|m| m.get("crafts")));
        let mut sts: IndexMap<String, i64> = IndexMap::new();
        for m in mk {
            *sts.entry(s(m.get("status")).to_string()).or_default() += 1;
        }
        let recipes: BTreeSet<&str> = ws.iter().map(|w| s(w.get("recipe"))).collect();
        let first3: Vec<&str> = recipes.into_iter().take(3).collect();
        let counts = Value::Object(sts.into_iter().map(|(k, v)| (k, Value::from(v))).collect());
        lines.push(format!(
            "  {} {} waiting ({}) | makers {} made {} {}",
            ljust(item, 32),
            rjust(&ws.len().to_string(), 3),
            first3.join(", "),
            mk.len(),
            made.str(),
            repr_value(&counts)
        ));
    }
    text(&lines)
}
