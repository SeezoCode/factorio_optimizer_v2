//! Port of the probes' readings (mods/factorio-optimizer-verify/probes): peek2.py (recipes behind their plan in a
//! running check, what they lack, and whether the makers of that kept to plan), chainlive.py (from the target recipe
//! down, what each stopped machine lacks now), item.py (an item's makers and users now), sum.py (a run by the hour:
//! packs, recipes at their rate in the last hours, carriers and starters handed in, what the overflow took) and sa.py
//! (loop samples by the hour). The Lua probes stay Lua (probes/*.lua; peek.lua is peek2.py's query).
//!
//! Each reading takes the probe's reply as data, so a saved reply reads the same as a live one (`--state`). The
//! scripts' fixed paths (solves/<run>/plan_rebalanced.json, data/pyanodon.json, resume/job.json) are the out folder's
//! own files here: the built plan, the job's data and the job, in either run folder layout.
//!
//! Differences from the scripts (their bugs): sum.py divided by the target's planned rate and failed
//! (ZeroDivisionError) when the target's recipe has another name than the item or is not in the plan: its shares are
//! then left out; it divided by the window's hours too, and failed for a window of none (or two timeline entries at
//! the same hour): the window's lines are left out then. A recipe the game data does not know no longer stops peek
//! (KeyError). peek2.py asked the game once and stopped on an empty reply (a server sometimes answers a new
//! connection's first command with nothing); the query is asked again then.

use crate::analysis::{entries, list, num, s, GameData};
use crate::py::{base, fixed, hash_base, ljust, repr_value, rjust, round_py, PyNum};
use indexmap::IndexMap;
use serde_json::Value;

/// The Lua of `fo-check peek` (peek2.py's query): per recipe the crafts finished, statuses, what is lacking, outputs.
pub const PEEK_LUA: &str = include_str!("../../../mods/factorio-optimizer-verify/probes/peek.lua");
/// The Lua of `fo-check sum` on a running check (probes/tl.lua): the timeline so far and the counts now.
pub const TIMELINE_LUA: &str = include_str!("../../../mods/factorio-optimizer-verify/probes/tl.lua");

/// `'%d' % v`: a float truncated toward zero, an int as it is.
fn pct_d(v: f64) -> String {
    format!("{}", v.trunc() as i64)
}

/// The planned crafts per second of each recipe (by its name without tag or quality), summed over its machines.
fn planned_rates(plan: Option<&Value>) -> IndexMap<String, f64> {
    let mut rate: IndexMap<String, f64> = IndexMap::new();
    for m in list(plan.and_then(|p| p.get("machines"))) {
        *rate.entry(base(s(m.get("recipe"))).to_string()).or_default() += num(m.get("crafts"));
    }
    rate
}

/// The recipes of the probe's reply ("rec").
fn recs(state: &Value) -> Vec<(&String, &Value)> {
    entries(state.get("rec")).collect()
}

/// peek2.py: the recipes under 85 % of their plan so far, those lacking something whose makers kept to plan (or that
/// nothing here makes) first: the roots.
pub fn peek(name: &str, state: &Value, plan: Option<&Value>, data: &GameData) -> String {
    let rate = planned_rates(plan);
    let t = num(state.get("tick")) / 60.0;
    let rate_of = |k: &str| rate.get(k).copied().unwrap_or(0.0);
    let frac: IndexMap<&str, Option<f64>> = recs(state)
        .iter()
        .map(|(k, r)| {
            let planned = rate_of(k);
            (k.as_str(), if planned != 0.0 { Some(num(r.get("pf")) / (planned * t)) } else { None })
        })
        .collect();
    let mut makers: IndexMap<String, Vec<&str>> = IndexMap::new();
    for (k, _) in recs(state) {
        for p in data.recipes.get(k.as_str()).map_or(&[][..], |r| &r.products[..]) {
            let key = if p.type_ == "fluid" { format!("[{}]", p.name) } else { p.name.clone() };
            makers.entry(key).or_default().push(k.as_str());
        }
    }
    let behind = |k: &str, f: Option<f64>| f.is_some_and(|f| f < 0.85 && rate_of(k) * t >= 2.0);
    let n_behind = frac.iter().filter(|(k, f)| behind(k, **f)).count();
    let mut lines = vec![format!(
        "{name} hour {} {} ; recipes under 85% of plan so far: {n_behind} of {}",
        fixed(t / 3600.0, 1),
        crate::analysis::py_str(state.get("phase")),
        frac.len()
    )];
    let stock = state.get("stock");
    let fstock = state.get("fstock");
    let mut rows: Vec<(bool, f64, &str, &Value, Vec<String>)> = vec![];
    for (k, r) in recs(state) {
        let f = frac[k.as_str()];
        if !behind(k, f) {
            continue;
        }
        let f = f.expect("behind has a share");
        let mut root = true;
        let mut lacks = vec![];
        for (item, _) in entries(r.get("lack")) {
            let mk = makers.get(item.as_str()).cloned().unwrap_or_default();
            let mf: Vec<f64> = mk.iter().filter_map(|m| frac.get(m).copied().flatten()).collect();
            let st = if item.starts_with('[') {
                fstock.and_then(|f| f.get(&item[1..item.len() - 1]))
            } else {
                stock.and_then(|st| st.get(item.as_str()))
            };
            if !mk.is_empty() && !mf.is_empty() && mf.iter().copied().fold(f64::INFINITY, f64::min) < 0.85 {
                root = false;
            }
            let shares: Vec<String> = mk
                .iter()
                .filter_map(|m| frac.get(m).copied().flatten().map(|f| format!("{m} {}%", fixed(100.0 * f, 0))))
                .collect();
            let shares = if shares.is_empty() { "none here".to_string() } else { shares.join(", ") };
            lacks.push(format!("{item} (stock {}; makers {shares})", crate::analysis::py_str(st)));
        }
        let has_lack = entries(r.get("lack")).next().is_some();
        rows.push((root && has_lack, f, k.as_str(), r, lacks));
    }
    rows.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
    for (tag, sel) in
        [("LACK SOMETHING WHOSE MAKERS KEPT TO PLAN (or that nothing here makes):", true), ("others behind:", false)]
    {
        lines.push(tag.to_string());
        for (root, f, k, r, lacks) in &rows {
            if *root != sel {
                continue;
            }
            let out = r.get("out").filter(|o| crate::py::truthy(o)).map_or(String::new(), repr_value);
            lines.push(format!(
                "  {} {}% of plan ({} crafts) {} out {out}",
                ljust(&k.chars().take(30).collect::<String>(), 30),
                rjust(&fixed(100.0 * f, 0), 3),
                pct_d(num(r.get("pf"))),
                crate::analysis::repr_opt(r.get("st"))
            ));
            for l in lacks {
                lines.push(format!("       lacks {l}"));
            }
        }
    }
    crate::analysis::text(&lines)
}

/// chainlive.py: from recipe [start] down (to ten levels), what each recipe's machines lack right now, the makers of
/// what they lack in turn (by the plan's products).
pub fn chain(name: &str, state: &Value, plan: Option<&Value>, start: &str) -> String {
    let mut makers: IndexMap<String, Vec<String>> = IndexMap::new();
    for m in list(plan.and_then(|p| p.get("machines"))) {
        for (k, _) in entries(m.get("products")) {
            let v = makers.entry(hash_base(k).to_string()).or_default();
            let r = hash_base(s(m.get("recipe"))).to_string();
            if !v.contains(&r) {
                v.push(r);
            }
        }
    }
    let hours = PyNum::Float(round_py(num(state.get("tick")) / 216000.0, 1)).str();
    let mut lines = vec![format!("{name} hour {hours}")];
    let mut seen = std::collections::HashSet::new();
    walk_chain(state, &makers, start, 0, &mut seen, &mut lines);
    crate::analysis::text(&lines)
}

fn walk_chain(
    state: &Value,
    makers: &IndexMap<String, Vec<String>>,
    r: &str,
    dep: usize,
    seen: &mut std::collections::HashSet<String>,
    lines: &mut Vec<String>,
) {
    if seen.contains(r) || dep > 9 {
        return;
    }
    seen.insert(r.to_string());
    let pad = "  ".repeat(dep);
    let Some(t) = state.get("rec").and_then(|rec| rec.get(r)) else {
        lines.push(format!("{pad}{r} ?"));
        return;
    };
    let keys: Vec<Value> = entries(t.get("st")).map(|(k, _)| Value::String(k.clone())).collect();
    let text = format!(
        "{r}: {} lacks {} out {}",
        repr_value(&Value::Array(keys)),
        crate::analysis::repr_opt(t.get("lack")),
        crate::analysis::repr_opt(t.get("out"))
    );
    lines.push(format!("{pad}{}", text.chars().take(230).collect::<String>()));
    for (it, _) in entries(t.get("lack")) {
        let mut mk = makers.get(it.trim_matches(|c| c == '[' || c == ']')).cloned().unwrap_or_default();
        mk.sort();
        for m in mk {
            walk_chain(state, makers, &m, dep + 1, seen, lines);
        }
    }
}

/// item.py: [item]'s makers and users now, each recipe's crafts against what its plan has due by now, what its
/// machines lack and hold.
pub fn item(name: &str, state: &Value, plan: Option<&Value>, item: &str) -> String {
    struct Entry {
        crafts: f64,
        inputs: IndexMap<String, f64>,
        outputs: IndexMap<String, f64>,
    }
    let mut by: IndexMap<String, Entry> = IndexMap::new();
    for m in list(plan.and_then(|p| p.get("machines"))) {
        let e = by.entry(base(s(m.get("recipe"))).to_string()).or_insert_with(|| Entry {
            crafts: 0.0,
            inputs: IndexMap::new(),
            outputs: IndexMap::new(),
        });
        e.crafts += num(m.get("crafts"));
        for (k, v) in entries(m.get("demand")) {
            *e.inputs.entry(base(k).to_string()).or_default() += num(Some(v));
        }
        for (k, v) in entries(m.get("products")) {
            *e.outputs.entry(base(k).to_string()).or_default() += num(Some(v));
        }
    }
    let h = num(state.get("tick")) / 216000.0;
    let held = state.get("stock").and_then(|st| st.get(item));
    let mut lines =
        vec![format!("{name} hour {} {item} on belts/in machines: {}", fixed(h, 1), crate::analysis::py_str(held))];
    for (kind, outputs) in [("maker", true), ("user", false)] {
        let side = |e: &Entry| if outputs { e.outputs.get(item).copied() } else { e.inputs.get(item).copied() };
        let mut order: Vec<(&String, &Entry)> = by.iter().collect();
        order.sort_by(|a, b| {
            side(b.1).unwrap_or(0.0).partial_cmp(&side(a.1).unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal)
        });
        for (r, e) in order {
            let Some(rate) = side(e) else { continue };
            let t = state.get("rec").and_then(|rec| rec.get(r.as_str()));
            let pf = t.map_or(0.0, |t| num(t.get("pf")));
            let due = e.crafts * h * 3600.0;
            let keys: Vec<Value> =
                entries(t.and_then(|t| t.get("st"))).map(|(k, _)| Value::String(k.clone())).collect();
            lines.push(format!(
                "  {} {} plan {}/h of it, crafts {} of {} due ({}%) {} lacks {} out {}",
                ljust(kind, 5),
                ljust(r, 34),
                rjust(&fixed(rate * 3600.0, 1), 7),
                rjust(&pct_d(pf), 5),
                rjust(&fixed(due, 1), 7),
                rjust(&pct_d(if due != 0.0 { 100.0 * pf / due } else { 0.0 }), 3),
                repr_value(&Value::Array(keys)),
                crate::analysis::repr_opt(t.and_then(|t| t.get("lack"))),
                crate::analysis::repr_opt(t.and_then(|t| t.get("out")))
            ));
        }
    }
    crate::analysis::text(&lines)
}

/// sum.py's timeline: one entry per game hour (crafts finished by recipe, what was seeded, voided and handed in so
/// far), the last one now; and the real fluid voids' totals.
pub struct Timeline {
    pub entries: Vec<Value>,
    pub hours: f64,
    pub phase: String,
    /// Fluid destroyed by each fluid's real voids (none: no real voids, "n/a").
    pub real_voids: IndexMap<String, f64>,
}

impl Timeline {
    /// From a finished check's report.
    pub fn from_report(r: &Value) -> Timeline {
        let entries: Vec<Value> = list(r.get("timeline")).to_vec();
        let hours = entries.last().map_or(0.0, |t| num(t.get("h")));
        let mut real_voids: IndexMap<String, f64> = IndexMap::new();
        for b in list(r.get("real_voids").and_then(|v| v.get("built"))) {
            *real_voids.entry(s(b.get("fluid")).to_string()).or_default() += num(b.get("voided"));
        }
        Timeline { entries, hours, phase: "finished".into(), real_voids }
    }

    /// From probes/tl.lua's reply on a running check: its timeline so far (a table keyed by number is read in that
    /// order), then the counts now as the last entry.
    pub fn from_probe(r: &Value) -> Timeline {
        let mut entries: Vec<Value> = match r.get("tl") {
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Object(o)) => {
                let mut keyed: Vec<(i64, &Value)> = o.iter().map(|(k, v)| (k.parse().unwrap_or(0), v)).collect();
                keyed.sort_by_key(|(k, _)| *k);
                keyed.into_iter().map(|(_, v)| v.clone()).collect()
            }
            _ => vec![],
        };
        let hours = num(r.get("h"));
        let now = r.get("now");
        let part = |k: &str| {
            now.and_then(|n| n.get(k))
                .filter(|v| crate::py::truthy(v))
                .cloned()
                .unwrap_or(Value::Object(Default::default()))
        };
        entries.push(serde_json::json!({"h": hours, "pf": part("pf"), "seeded": part("seeded"), "voided": part("voided"), "boot": part("boot")}));
        let real_voids = entries_f(r.get("rv"));
        Timeline { entries, hours, phase: crate::analysis::py_str(r.get("phase")), real_voids }
    }
}

fn entries_f(v: Option<&Value>) -> IndexMap<String, f64> {
    entries(v).map(|(k, v)| (k.clone(), num(Some(v)))).collect()
}

/// sum.py: the run in a few lines: the target's crafts by hour against what is due, how the recipes kept to plan over
/// the last [window] hours, carriers and starters handed in, what the overflow took.
pub fn sum(name: &str, tl: &Timeline, plan: Option<&Value>, target: &str, window: usize) -> String {
    let rate = planned_rates(plan);
    let rate_of = |k: &str| rate.get(k).copied().unwrap_or(0.0);
    let pf = |t: &Value, k: &str| num(t.get("pf").and_then(|p| p.get(k)));
    let pk: Vec<f64> = tl.entries.iter().map(|t| pf(t, target)).collect();
    let mut per = vec![];
    let mut prev = 0.0;
    for &p in &pk {
        per.push(pct_d(p - prev));
        prev = p;
    }
    let mut lines = vec![format!(
        "{name}: hour {} ({}); pack crafts {}, due {}; by hour {}",
        fixed(tl.hours, 1),
        tl.phase,
        pct_d(pk.last().copied().unwrap_or(0.0)),
        fixed(tl.hours * rate_of(target) * 3600.0, 0),
        per.join(" ")
    )];
    let n = tl.entries.len();
    // (The window's two ends: none when the timeline is not that long, or they are the same moment.)
    let span = (n > window).then(|| (&tl.entries[n - window - 1], &tl.entries[n - 1]));
    if let Some((a, b)) = span.filter(|(a, b)| num(b.get("h")) > num(a.get("h"))) {
        let secs = (num(b.get("h")) - num(a.get("h"))) * 3600.0;
        let rel: Vec<f64> =
            rate.iter().filter(|(_, r)| **r * secs >= 2.0).map(|(k, r)| (pf(b, k) - pf(a, k)) / secs / r).collect();
        let packs = pk[n - 1] - pk[n - window - 1];
        let due = secs * rate_of(target);
        let share =
            if due != 0.0 { format!("{}%", (100.0 * packs / due).round_ties_even() as i64) } else { "n/a".into() };
        let count = |f: &dyn Fn(f64) -> bool| rel.iter().filter(|&&x| f(x)).count();
        lines.push(format!(
            "   last {} h: packs {} of {} due ({share}); recipes due two crafts or more: {}, at 90% or more {}, over 150% {}, over 300% {}, under 50% {}, at nothing {}",
            fixed(secs / 3600.0, 1),
            pct_d(packs),
            fixed(due, 1),
            rel.len(),
            count(&|x| x >= 0.9),
            count(&|x| x > 1.5),
            count(&|x| x > 3.0),
            count(&|x| x < 0.5),
            count(&|x| x == 0.0)
        ));
        // What was handed in or taken between the two entries: the [n] largest, the items' and the fluids' totals.
        let diff = |key: &str, n: usize| -> (String, f64, f64) {
            let (da, db) = (a.get(key), b.get(key));
            let mut t: Vec<(&String, f64)> =
                entries(db).map(|(k, v)| (k, num(Some(v)) - num(da.and_then(|d| d.get(k.as_str()))))).collect();
            t.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal));
            let top: Vec<String> =
                t.iter().take(n).filter(|(_, v)| *v >= 1.0).map(|(k, v)| format!("{k} {}", pct_d(*v))).collect();
            let items = crate::py::fsum(t.iter().filter(|(k, _)| !k.starts_with('[')).map(|(_, v)| *v));
            let fluids = crate::py::fsum(t.iter().filter(|(k, _)| k.starts_with('[')).map(|(_, v)| *v));
            (top.join(", "), items, fluids)
        };
        let (seeded, _, _) = diff("seeded", 8);
        let (voided, vi, vf) = diff("voided", 10);
        let (boot, _, _) = diff("boot", 8);
        let or_none = |t: String| if t.is_empty() { "none".to_string() } else { t };
        lines.push(format!(
            "   in those hours: carriers handed in: {} | starters: {} | overflow took {} items ({}/s), {} fluid: {voided}",
            or_none(boot),
            or_none(seeded),
            pct_d(vi),
            fixed(vi / secs, 2),
            pct_d(vf)
        ));
    }
    let boot: Vec<String> = entries(tl.entries.last().and_then(|t| t.get("boot")))
        .map(|(k, v)| format!("{k} {}", pct_d(num(Some(v)))))
        .collect();
    let voids = if tl.real_voids.is_empty() {
        "n/a".to_string()
    } else {
        let mut rv: Vec<(&String, &f64)> = tl.real_voids.iter().collect();
        rv.sort_by(|a, b| b.1.partial_cmp(a.1).unwrap_or(std::cmp::Ordering::Equal));
        let parts: Vec<String> = rv.iter().take(6).map(|(k, v)| format!("{k} {}k", pct_d(**v / 1000.0))).collect();
        if parts.is_empty() {
            "nothing".into()
        } else {
            parts.join(", ")
        }
    };
    lines.push(format!(
        "   carriers handed in so far: {}; real fluid voids destroyed {voids}",
        if boot.is_empty() { "none".to_string() } else { boot.join(", ") }
    ));
    crate::analysis::text(&lines)
}

/// sa.py: from loop samples (probes/ls.lua every two minutes, one JSON object a line): the [packs]' crafts per game
/// hour, and each of [items]' stock (on belts and in machines) at each whole hour and now.
pub fn samples(name: &str, rows: &[Value], items: &[String], packs: &[String]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let mut by_hour: IndexMap<i64, &Value> = IndexMap::new();
    for o in rows {
        by_hour.entry(num(o.get("h")).trunc() as i64).or_insert(o); // the first sample in each game hour
    }
    let mut hours: Vec<i64> = by_hour.keys().copied().collect();
    hours.sort();
    let machines = |o: &Value| list(o.get("m")).to_vec();
    let pack_crafts = |o: &Value| -> f64 {
        crate::py::fsum(
            machines(o)
                .iter()
                .filter(|m| packs.iter().any(|p| s(m.get(0)).starts_with(p.as_str())))
                .map(|m| num(m.get(2))),
        )
    };
    let stock = |o: &Value, it: &str| -> i64 {
        let mut n = crate::py::fsum(entries(o.get("nets").and_then(|ns| ns.get(it))).map(|(_, v)| num(Some(v))));
        for m in machines(o) {
            for part in s(m.get(3)).split(' ') {
                if part.starts_with(&format!("{it}<")) && part.contains('=') {
                    n += part.split('=').nth(1).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
                } else if let Some(rest) = part.strip_prefix(&format!("{it}>")) {
                    n += rest.split('>').next().and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
                }
            }
        }
        n as i64
    };
    let last = rows.last().expect("rows");
    let mut pk: Vec<f64> = hours.iter().map(|h| pack_crafts(by_hour[h])).collect();
    pk.push(pack_crafts(last));
    let steps: Vec<String> = pk.windows(2).map(|w| pct_d(w[1] - w[0])).collect();
    let mut lines =
        vec![format!("{} h {}  packs/h {}", ljust(name, 12), fixed(num(last.get("h")), 1), steps.join(" "))];
    for it in items {
        let by: Vec<String> = hours.iter().map(|h| stock(by_hour[h], it).to_string()).collect();
        lines.push(format!("   {} {} | now {}", ljust(it, 17), by.join(" "), stock(last, it)));
    }
    crate::analysis::text(&lines)
}

/// sa.py's loop items and packs (Py logistic science's mukmoux and fish loops).
pub const SAMPLE_ITEMS: [&str; 6] = ["seaweed", "fertilizer", "fish", "fish-egg", "filtration-media", "sea-sponge"];
pub const SAMPLE_PACKS: [&str; 3] = ["logistic-science-pack@", "py-science-pack-2@", "py-science-pack-1@"];
