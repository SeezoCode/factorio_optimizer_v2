//! Port of tools/factorio-verify/starve.py: why machines starve in game. For each machine short of an ingredient, the
//! belts that bring it, traced upstream. Needs a report written with --dump (the belt and inserter dumps).
//!
//! For each machine whose usual status is an ingredient shortage (with `slow` also each that crafted under `share` of
//! the busiest machine of its recipe), it finds the items it holds less than one craft of, then for each such item
//! the belts its inserters take from and everything upstream of them (belts, undergrounds, splitters). It lists who
//! puts the item there (producer machines and their status: a producer standing with full output while a consumer
//! downstream starves means its output does not reach that consumer, or the belt is blocked between them) and who
//! else takes it on the way (consumers upstream draw first). It also says, for each producer of the item standing
//! with full output anywhere in the factory, whether its output can reach the starving machine at all.
//!
//! Differences from the script: its lines within a machine come in the order of the tiles (the script's came in its
//! sets' hash order). Its bugs: the last list (producers standing full anywhere) left out the machines listed as
//! taking the item on the way instead of those already listed as making it (a variable reused), so a producer upstream
//! came twice and a full machine that also takes the item never; a producer handing the item over by two inserters
//! was listed twice, and a feed belt two inserters take from counted twice; a recipe with a tag or quality in its name
//! was not found (the machine was left out).

use super::belts::{Factory, Tile};
use super::{num, py_str, repr_opt, s, text, whole, CheckOut, GameData};
use crate::py::{fmt_g, repr_value, truthy};
use anyhow::{bail, Result};
use fo_core::data::Recipe;
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;

/// What to look at.
#[derive(Clone, Debug, Default)]
pub struct StarveArgs {
    /// Only machines short of this item.
    pub item: Option<String>,
    /// Also machines that crafted under [share] of the busiest of their recipe (planned rates differ, so these need
    /// not be short).
    pub slow: bool,
    pub share: f64,
}

/// A machine as the script names it: recipe@(x,y).
fn named(m: &Value) -> String {
    format!("{}@{}", py_str(m.get("recipe")), super::at(m))
}

/// The item products of a recipe.
fn item_products(r: Option<&Recipe>) -> Vec<&str> {
    r.map_or(vec![], |r| {
        r.products.iter().filter(|p| p.type_.is_empty() || p.type_ == "item").map(|p| p.name.as_str()).collect()
    })
}

/// The item ingredients of a recipe and the amount a craft takes (a name given twice: the last amount).
fn item_needs(r: Option<&Recipe>) -> IndexMap<&str, f64> {
    let mut out = IndexMap::new();
    for i in r.map_or(&[][..], |r| &r.ingredients[..]) {
        if i.type_.is_empty() || i.type_ == "item" {
            out.insert(i.name.as_str(), i.amount);
        }
    }
    out
}

pub fn starve(out: &CheckOut, data: &GameData, a: &StarveArgs) -> Result<String> {
    let report = &out.report;
    if report.get("dump_belts").is_none() {
        bail!("the report has no belt dump: run the check with --dump");
    }
    let f = Factory::new(report, data);
    let machines = f.machines;
    let recipe_of = |m: usize| data.recipe(s(machines[m].get("recipe")));
    let makes = |m: usize, item: &str| item_products(recipe_of(m)).contains(&item);
    let mut best: IndexMap<&str, f64> = IndexMap::new();
    for m in machines {
        let b = best.entry(s(m.get("recipe"))).or_insert(0.0);
        *b = b.max(num(m.get("crafts")));
    }
    let best_of = |m: &Value| best.get(s(m.get("recipe"))).copied().unwrap_or(0.0);
    let starving: Vec<usize> = (0..machines.len())
        .filter(|&k| {
            let m = &machines[k];
            s(m.get("usual_status")) == "item_ingredient_shortage"
                || (a.slow && best_of(m) > 0.0 && num(m.get("crafts")) < a.share * best_of(m))
        })
        .collect();
    let mut by_item: IndexMap<&str, Vec<usize>> = IndexMap::new();
    for k in 0..machines.len() {
        for it in item_products(recipe_of(k)) {
            by_item.entry(it).or_default().push(k);
        }
    }
    let mut lines: Vec<String> = vec![];
    let mut found = 0;
    for &k in &starving {
        let m = &machines[k];
        let need = item_needs(recipe_of(k));
        let have = m.get("input");
        let held = |it: &str| num(have.and_then(|h| h.get(it)));
        let short: Vec<&str> = need
            .iter()
            .filter(|(it, amount)| held(it) < **amount)
            .map(|(it, _)| *it)
            .filter(|it| a.item.as_deref().is_none_or(|want| want == *it))
            .collect();
        if short.is_empty() {
            continue;
        }
        found += 1;
        let holds = match have {
            Some(h) if truthy(h) => repr_value(h),
            _ => "{}".into(),
        };
        lines.push(String::new());
        lines.push(format!(
            "{}: crafted {} (busiest {}: {}), {}, holds {holds}; short of {}",
            named(m),
            py_str(m.get("crafts")),
            py_str(m.get("recipe")),
            fmt_g(best_of(m)),
            py_str(m.get("usual_status")),
            short.join(", ")
        ));
        let tiles = f.tiles_of(k);
        for it in &short {
            let feeders: Vec<usize> = tiles.iter().flat_map(|t| f.drop.get(t).into_iter().flatten().copied()).collect();
            let mut belts: IndexSet<usize> = IndexSet::new();
            let mut direct: IndexSet<usize> = IndexSet::new();
            for &i in &feeders {
                let (px, py) = f.pickup(i);
                if let Some(b) = f.belt_at(px, py) {
                    belts.insert(b);
                }
                if let Some(p) = f.machine_at(px, py).filter(|&p| makes(p, it)) {
                    direct.insert(p);
                }
            }
            for &p in &direct {
                let pm = &machines[p];
                lines.push(format!(
                    "  {it}: direct from {} ({}, crafted {})",
                    named(pm),
                    py_str(pm.get("usual_status")),
                    py_str(pm.get("crafts"))
                ));
            }
            let mut up: IndexSet<usize> = IndexSet::new();
            for &b in &belts {
                up.extend(f.reach(b, true));
            }
            if up.is_empty() {
                if direct.is_empty() {
                    lines.push(format!("  {it}: no inserter brings it"));
                }
                continue;
            }
            let tiles_up: IndexSet<Tile> = up.iter().flat_map(|&b| f.belts[b].tiles.iter().copied()).collect();
            let on = crate::py::fsum(up.iter().map(|&b| f.belts[b].holds(it)));
            let (mut producers, mut rivals, mut sources): (Vec<(usize, usize)>, Vec<usize>, usize) =
                (vec![], vec![], 0);
            for t in &tiles_up {
                for &i in f.drop.get(t).into_iter().flatten() {
                    let (px, py) = f.pickup(i);
                    match f.machine_at(px, py) {
                        None => {
                            let h = f.inserters[i].get("h").filter(|h| !h.is_null());
                            if h.is_none_or(|h| h.as_str() == Some(it)) {
                                sources += 1;
                            }
                        }
                        Some(p) if makes(p, it) => producers.push((p, i)),
                        Some(_) => {}
                    }
                }
                for &i in f.pick.get(t).into_iter().flatten() {
                    let (dx, dy) = f.dropoff(i);
                    if let Some(c) = f.machine_at(dx, dy) {
                        if c != k && item_needs(recipe_of(c)).contains_key(it) {
                            rivals.push(c);
                        }
                    }
                }
            }
            lines.push(format!(
                "  {it}: {} belt pieces upstream of its {} feed belt(s), {} {it} on them",
                up.len(),
                belts.len(),
                whole(on)
            ));
            let mut listed: IndexSet<usize> = IndexSet::new();
            for &(p, i) in &producers {
                if !listed.insert(p) {
                    continue;
                }
                let pm = &machines[p];
                lines.push(format!(
                    "    made by {}: {}, crafted {}, output {}, inserter {}",
                    named(pm),
                    py_str(pm.get("usual_status")),
                    py_str(pm.get("crafts")),
                    repr_opt(pm.get("output")),
                    py_str(f.inserters[i].get("s"))
                ));
            }
            if sources > 0 {
                lines.push(format!("    plus {sources} inserter(s) from chests/ports"));
            }
            let mut taken: IndexSet<usize> = IndexSet::new();
            for &c in &rivals {
                if !taken.insert(c) {
                    continue;
                }
                let cm = &machines[c];
                lines.push(format!(
                    "    also taken by {}: {}, crafted {}, holds {}",
                    named(cm),
                    py_str(cm.get("usual_status")),
                    py_str(cm.get("crafts")),
                    super::get_or_0(cm.get("input"), it)
                ));
            }
            // Producers of the item standing full anywhere (but those listed above): can their output reach this
            // machine's feed belts?
            for &p in by_item.get(it).into_iter().flatten() {
                if s(machines[p].get("usual_status")) != "full_output" || listed.contains(&p) {
                    continue;
                }
                let outs: Vec<usize> = f
                    .tiles_of(p)
                    .iter()
                    .flat_map(|t| f.pick.get(t).into_iter().flatten())
                    .filter_map(|&i| {
                        let (dx, dy) = f.dropoff(i);
                        f.belt_at(dx, dy)
                    })
                    .collect();
                let reaches = outs.iter().any(|&o| f.reach(o, false).iter().any(|b| belts.contains(b)));
                lines.push(format!(
                    "    {} stands with full output; its output {} this machine",
                    named(&machines[p]),
                    if reaches { "reaches" } else { "never reaches" }
                ));
            }
        }
    }
    if found == 0 {
        lines.push("no machine is short of an ingredient".into());
    }
    Ok(text(&lines))
}
