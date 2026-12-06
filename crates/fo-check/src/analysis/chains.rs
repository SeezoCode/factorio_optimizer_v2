//! Port of tools/factorio-verify/chains.py: the belt networks of one item in game, which producers can reach which
//! consumers, and how each network did. Needs a report written with --dump (the belt and inserter dumps).
//!
//! Producers and consumers of the item are joined when the producer's output belt reaches a belt the consumer's
//! inserter takes from (downstream through belts, undergrounds and splitters). Each network is listed with its
//! producers (made in game and at full speed), its consumers (what they took in game against the plan's per-machine
//! share of their recipe), and the blocks it runs through (blocks.json). A network whose producers run flat out while
//! a consumer of it starves is short as built; one whose consumers take more than planned is over-drawn in game.
//!
//! Differences from the script (its bugs): the plan per machine is the plan the factory was built from (the blocks'
//! rebalanced plan when there is one; the script averaged plan.json's machines, not the ones built, so a factory of
//! blocks' "planned" was off by the ratio of the two counts); a product's amount counts its chance and a range's
//! middle (the script counted every product in full, and stopped with KeyError on a product given as a range, such as
//! Pyanodon's ash 2-5); a recipe with a tag or quality in its name is found.

use super::belts::Factory;
use super::{list, made_per_craft, num, py_str, s, taken_per_craft, text, CheckOut, GameData};
use crate::py::{fixed, fsum, ljust, repr_value, rjust};
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use std::collections::HashMap;

/// A network's producers and consumers (machine indexes).
type Network = (Vec<usize>, Vec<usize>);

/// The networks of [item]; with [all] also those whose consumers all kept up.
pub fn chains(out: &CheckOut, data: &GameData, item: &str, all: bool) -> anyhow::Result<String> {
    let report = &out.report;
    if report.get("dump_belts").is_none() {
        anyhow::bail!("the report has no belt dump: run the check with --dump");
    }
    let f = Factory::new(report, data);
    let machines = f.machines;
    let t = num(report.get("measured_s"));
    let recipe_of = |m: usize| data.recipe(s(machines[m].get("recipe")));
    let produced = |m: usize| recipe_of(m).map_or(0.0, |r| made_per_craft(r, item));
    let consumed = |m: usize| recipe_of(m).map_or(0.0, |r| taken_per_craft(r, item));

    // The plan's crafts per machine of each recipe (an average over the recipe's machines).
    let mut per: IndexMap<&str, Vec<f64>> = IndexMap::new();
    for m in list(out.plan.as_ref().and_then(|p| p.get("machines"))) {
        per.entry(s(m.get("recipe"))).or_default().push(num(m.get("crafts")));
    }
    let planned: HashMap<&str, f64> = per.iter().map(|(r, v)| (*r, fsum(v.iter().copied()) / v.len() as f64)).collect();

    // The report's coordinates are the factory's: blocks.json is in the same frame.
    let blocks = list(out.blocks.as_ref());
    let block_of = |m: &Value| -> Value {
        let (x, y) = (num(m.get("x")), num(m.get("y")));
        for b in blocks {
            let (bx, by) = (num(b.get("x")), num(b.get("y")));
            if bx <= x && x < bx + num(b.get("w")) && by <= y && y < by + num(b.get("h")) {
                return b.get("block").cloned().unwrap_or(Value::Null);
            }
        }
        Value::Null
    };

    // Producer machine -> belts its item lands on; consumer machine -> belts it takes the item from.
    let mut prod_belts: IndexMap<usize, IndexSet<usize>> = IndexMap::new();
    let mut cons_belts: IndexMap<usize, IndexSet<usize>> = IndexMap::new();
    for i in 0..f.inserters.len() {
        let (px, py) = f.pickup(i);
        let (dx, dy) = f.dropoff(i);
        let (src, dst) = (f.machine_at(px, py), f.machine_at(dx, dy));
        let (pb, db) = (f.belt_at(px, py), f.belt_at(dx, dy));
        if let (Some(src), Some(db)) = (src, db) {
            if produced(src) > 0.0 {
                prod_belts.entry(src).or_default().insert(db);
            }
        }
        if let (Some(dst), Some(pb)) = (dst, pb) {
            if consumed(dst) > 0.0 {
                cons_belts.entry(dst).or_default().insert(pb);
            }
        }
    }
    // Union-find over producers and consumers: a producer joins every consumer its belts reach.
    let mut parent: HashMap<usize, usize> = HashMap::new();
    fn find(parent: &mut HashMap<usize, usize>, mut a: usize) -> usize {
        parent.entry(a).or_insert(a);
        while parent[&a] != a {
            let up = parent[&parent[&a]];
            parent.insert(a, up);
            a = up;
        }
        a
    }
    let mut pickers: HashMap<usize, IndexSet<usize>> = HashMap::new();
    for (c, bs) in &cons_belts {
        for b in bs {
            pickers.entry(*b).or_default().insert(*c);
        }
    }
    for (&p, bs) in &prod_belts {
        find(&mut parent, p);
        let mut seen: IndexSet<usize> = IndexSet::new();
        for &b in bs {
            seen.extend(f.reach(b, false));
        }
        for b in seen {
            for &c in pickers.get(&b).into_iter().flatten() {
                let (ra, rb) = (find(&mut parent, p), find(&mut parent, c));
                parent.insert(ra, rb);
            }
        }
    }
    for &c in cons_belts.keys() {
        find(&mut parent, c);
    }
    let mut nets: IndexMap<usize, Network> = IndexMap::new();
    for &p in prod_belts.keys() {
        let r = find(&mut parent, p);
        nets.entry(r).or_default().0.push(p);
    }
    for &c in cons_belts.keys() {
        let r = find(&mut parent, c);
        nets.entry(r).or_default().1.push(c);
    }

    let made = |m: usize| num(machines[m].get("crafts")) / t * produced(m);
    let full = |m: usize| {
        let e = recipe_of(m).map_or(0.0, |r| r.energy);
        num(machines[m].get("speed")) / if e > 0.0 { e } else { 0.5 } * produced(m)
    };
    let took = |m: usize| num(machines[m].get("crafts")) / t * consumed(m);
    let want = |m: usize| planned.get(s(machines[m].get("recipe"))).copied().unwrap_or(0.0) * consumed(m);

    let mut order: Vec<(&usize, &Network)> = nets.iter().collect();
    order.sort_by(|a, b| {
        let (ma, mb) = (fsum(a.1 .0.iter().map(|&m| made(m))), fsum(b.1 .0.iter().map(|&m| made(m))));
        mb.partial_cmp(&ma).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut lines = vec![];
    let mut shown = 0;
    for (_, (ps, cs)) in order {
        let short: Vec<usize> = cs
            .iter()
            .copied()
            .filter(|&c| {
                let m = &machines[c];
                s(m.get("usual_status")) == "item_ingredient_shortage"
                    && num(m.get("input").and_then(|i| i.get(item))) < consumed(c)
            })
            .collect();
        if !all && short.is_empty() {
            continue;
        }
        shown += 1;
        let mut bl: IndexMap<String, (Value, i64)> = IndexMap::new();
        for &m in ps.iter().chain(cs.iter()) {
            let b = block_of(&machines[m]);
            bl.entry(repr_value(&b)).or_insert((b, 0)).1 += 1;
        }
        let bl_text: Vec<String> = bl.iter().map(|(k, (_, n))| format!("{k}: {n}")).collect();
        lines.push(String::new());
        lines.push(format!(
            "network of {} producers, {} consumers; blocks {{{}}}",
            ps.len(),
            cs.len(),
            bl_text.join(", ")
        ));
        lines.push(format!(
            "  made {}/s of {}/s at full speed; taken {}/s, planned {}/s",
            fixed(fsum(ps.iter().map(|&m| made(m))), 2),
            fixed(fsum(ps.iter().map(|&m| full(m))), 2),
            fixed(fsum(cs.iter().map(|&c| took(c))), 2),
            fixed(fsum(cs.iter().map(|&c| want(c))), 2)
        ));
        let mut byb: IndexMap<(String, String), Vec<usize>> = IndexMap::new();
        for &m in ps {
            let key = (py_str(machines[m].get("recipe")), crate::py::str_value(&block_of(&machines[m])));
            byb.entry(key).or_default().push(m);
        }
        let mut byb: Vec<_> = byb.into_iter().collect();
        byb.sort_by(|a, b| a.0 .1.cmp(&b.0 .1));
        for ((r, b), ms) in byb {
            let mut st: IndexMap<&str, i64> = IndexMap::new();
            for &m in &ms {
                *st.entry(s(machines[m].get("usual_status"))).or_default() += 1;
            }
            let st: Vec<String> = st.iter().map(|(k, v)| format!("{k} {v}")).collect();
            lines.push(format!(
                "  made by {} block {} x{} {}/s of {}/s  {}",
                ljust(&r, 20),
                ljust(&b, 4),
                ljust(&ms.len().to_string(), 3),
                rjust(&fixed(fsum(ms.iter().map(|&m| made(m))), 2), 7),
                rjust(&fixed(fsum(ms.iter().map(|&m| full(m))), 2), 7),
                st.join(", ")
            ));
        }
        let mut byr: IndexMap<(String, String), Vec<usize>> = IndexMap::new();
        for &c in cs {
            let key = (py_str(machines[c].get("recipe")), crate::py::str_value(&block_of(&machines[c])));
            byr.entry(key).or_default().push(c);
        }
        let mut byr: Vec<_> = byr.into_iter().collect();
        let tk = |ms: &Vec<usize>| fsum(ms.iter().map(|&c| took(c)));
        byr.sort_by(|a, b| tk(&b.1).partial_cmp(&tk(&a.1)).unwrap_or(std::cmp::Ordering::Equal));
        for ((r, b), ms) in byr {
            let (tt, w) = (tk(&ms), fsum(ms.iter().map(|&c| want(c))));
            let starving = ms.iter().filter(|c| short.contains(c)).count();
            let pct = if w != 0.0 { 100.0 * tt / w } else { 0.0 };
            lines.push(format!(
                "  {} block {} x{} took {}/s  planned {}/s  {}%{}",
                ljust(&r, 28),
                ljust(&b, 4),
                ljust(&ms.len().to_string(), 3),
                rjust(&fixed(tt, 2), 7),
                rjust(&fixed(w, 2), 7),
                rjust(&fixed(pct, 0), 5),
                if starving > 0 { format!("  {starving} starving") } else { String::new() }
            ));
        }
    }
    if shown == 0 {
        lines.push(format!(
            "no network of {item} has a consumer starving for it{}",
            if all { "" } else { " (--all lists them all)" }
        ));
    }
    Ok(text(&lines))
}
