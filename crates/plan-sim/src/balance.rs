//! Port of tools/plan-sim/balance.py.
//!
//! Material balance of one in-game check against the plan: what came in, what left, what was made and used (items).
//! `plan-sim balance <run>/plan_rebalanced.json <run>/verify_report.json data/<game data>.json`

use crate::plan::{num, read_json, Plan};
use crate::py::{ff, fsum, pmax, Tally};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write;

pub const USAGE: &str = "plan-sim balance plan.json verify_report.json game-data.json";

/// An item's name without its quality (`@`) or instance (`#`) suffix.
pub fn base(n: &str) -> &str {
    let n = n.split('#').next().unwrap_or(n);
    n.split('@').next().unwrap_or(n)
}

/// A product's mean amount per craft: `amount`, else the middle of `amount_min`..`amount_max`, times its probability.
pub fn amount(p: &Value) -> f64 {
    let a = match p.get("amount").and_then(Value::as_f64) {
        Some(a) => a,
        None => {
            (p.get("amount_min").and_then(Value::as_f64).unwrap_or(0.0)
                + p.get("amount_max").and_then(Value::as_f64).unwrap_or(0.0))
                / 2.0
        }
    };
    let prob = p.get("probability").or_else(|| p.get("independent_probability")).and_then(Value::as_f64).unwrap_or(1.0);
    a * prob
}

/// The game data's recipes and the names of its fluids.
pub struct GameData {
    pub recipes: serde_json::Map<String, Value>,
    pub fluids: HashSet<String>,
}

impl GameData {
    pub fn read(path: &str) -> Result<GameData> {
        GameData::from_value(read_json(path)?).with_context(|| format!("reading the game data {path}"))
    }

    pub fn from_value(mut d: Value) -> Result<GameData> {
        let recipes = match d.get_mut("recipes").map(Value::take) {
            Some(Value::Object(o)) => o,
            _ => bail!("no recipes"),
        };
        // `set(D['fluids'])`: the names of a dict, or the members of a list
        let fluids = match d.get("fluids") {
            Some(Value::Object(o)) => o.keys().cloned().collect(),
            Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => HashSet::new(),
        };
        Ok(GameData { recipes, fluids })
    }

    /// (name, amount) of a recipe's products or ingredients; an unknown recipe has none.
    pub fn parts<'a>(&'a self, recipe: &str, key: &str) -> impl Iterator<Item = &'a Value> + 'a {
        self.recipes.get(recipe).and_then(|r| r.get(key)).and_then(Value::as_array).into_iter().flatten()
    }
}

/// `{name: rate}` of a report's input or output source.
fn per_s(s: &Value) -> Result<Vec<(String, f64)>> {
    match s.get("per_s") {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| Ok((k.clone(), num(v, "per_s")?))).collect(),
        None => Ok(vec![]),
        Some(v) => bail!("per_s: not an object ({v})"),
    }
}

/// The report's measured seconds.
pub fn measured_s(rep: &Value) -> Result<f64> {
    let s = num(rep.get("measured_s").ok_or_else(|| anyhow!("the report has no measured_s"))?, "measured_s")?;
    if s <= 0.0 {
        bail!("the report measured {s} s");
    }
    Ok(s)
}

/// 100 a / b, and 0 where b is 0.
fn pct(a: f64, b: f64) -> f64 {
    if b != 0.0 {
        100.0 * a / b
    } else {
        0.0
    }
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.len() != 3 {
        bail!("usage: {USAGE}");
    }
    let plan = Plan::read(&args[0])?;
    let rep = read_json(&args[1])?;
    let d = GameData::read(&args[2])?;
    balance(&plan, &rep, &d, out)?;
    Ok(())
}

/// The totals the balance prints, items only, per second: (planned, in game).
#[derive(Clone, Debug, PartialEq)]
pub struct Totals {
    pub raw_in: (f64, f64),
    pub leaving: (f64, f64),
    pub made: (f64, f64),
    pub used: (f64, f64),
    /// what left beyond the plan, and the part of it the factory itself uses
    pub left_beyond: f64,
    pub left_used_inside: f64,
}

/// Prints the balance of one check against its plan and returns its totals.
pub fn balance(plan: &Plan, rep: &Value, d: &GameData, out: &mut dyn Write) -> Result<Totals> {
    let secs = measured_s(rep)?;
    let (mut made, mut used, mut pmade, mut pused) = (Tally::new(), Tally::new(), Tally::new(), Tally::new());
    let machines =
        rep.get("machines").and_then(Value::as_array).ok_or_else(|| anyhow!("the report has no machines"))?;
    for m in machines {
        let recipe = m.get("recipe").and_then(Value::as_str).unwrap_or("");
        let crafts = num(m.get("crafts").unwrap_or(&Value::Null), "crafts")?;
        for p in d.parts(recipe, "products") {
            made.add(p["name"].as_str().unwrap_or(""), amount(p) * crafts / secs);
        }
        for g in d.parts(recipe, "ingredients") {
            used.add(
                g["name"].as_str().unwrap_or(""),
                g.get("amount").and_then(Value::as_f64).unwrap_or(1.0) * crafts / secs,
            );
        }
    }
    for t in &plan.terminals {
        if t.role == "PRODUCER" {
            pmade.add(base(&t.item), t.rate);
        } else if t.role == "CONSUMER" {
            pused.add(base(&t.item), t.rate);
        }
    }
    let mut pin = Tally::new();
    for (k, v) in &plan.raw_rates {
        pin.add(base(k), *v);
    }
    let mut pout = Tally::new();
    for (k, v) in &plan.outputs {
        pout.add(base(k), *v);
    }
    let (mut gin, mut gout) = (Tally::new(), Tally::new());
    for (key, t) in [("inputs", &mut gin), ("outputs", &mut gout)] {
        for s in rep.get(key).and_then(Value::as_array).into_iter().flatten() {
            for (k, v) in per_s(s)? {
                t.add(&k, v);
            }
        }
    }
    let fl = &d.fluids;
    let solid = |c: &Tally| fsum(c.iter().filter(|(k, _)| !fl.contains(*k)).map(|(_, v)| v));
    let (raw_in, leaving) = ((solid(&pin), solid(&gin)), (solid(&pout), solid(&gout)));
    let (made_t, used_t) = ((solid(&pmade), solid(&made)), (solid(&pused), solid(&used)));
    writeln!(out, "items only (fluids leaving are not measured):")?;
    writeln!(out, "  raw in:  planned {}/s, in game {}/s", ff(raw_in.0, 1), ff(raw_in.1, 1))?;
    writeln!(out, "  leaving: planned {}/s, in game {}/s", ff(leaving.0, 1), ff(leaving.1, 1))?;
    writeln!(
        out,
        "  made:    planned {}/s, in game {}/s ({}%)",
        ff(made_t.0, 1),
        ff(made_t.1, 1),
        ff(pct(made_t.1, made_t.0), 0)
    )?;
    writeln!(
        out,
        "  used:    planned {}/s, in game {}/s ({}%)",
        ff(used_t.0, 1),
        ff(used_t.1, 1),
        ff(pct(used_t.1, used_t.0), 0)
    )?;
    // what left that the plan wanted used inside: (left in game, planned to leave, planned use inside)
    let leak: Vec<(&str, f64, f64, f64)> =
        gout.iter().filter(|(k, _)| !fl.contains(*k)).map(|(k, g)| (k, g, pout.get(k), pused.get(k))).collect();
    let unplanned = fsum(leak.iter().map(|&(_, g, p, _)| pmax(0.0, g - p)));
    let inside = fsum(leak.iter().filter(|e| e.3 > 0.0).map(|&(_, g, p, _)| pmax(0.0, g - p)));
    writeln!(
        out,
        "  left beyond the plan: {}/s; of that, items the factory itself uses: {}/s",
        ff(unplanned, 1),
        ff(inside, 1)
    )?;
    let mut top: Vec<(f64, &str, f64, f64, f64)> =
        leak.iter().filter(|e| e.3 > 0.0 && e.1 - e.2 > 0.01).map(|&(k, g, p, u)| (g - p, k, g, p, u)).collect();
    top.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then_with(|| b.1.cmp(a.1)));
    top.truncate(25);
    writeln!(out, "  biggest (item: left/s, planned to leave, planned use inside, made in game, planned make):")?;
    for (_, k, g, p, u) in top {
        writeln!(
            out,
            "    {:<28} left {}  plan-leave {}  plan-use {}  made {}  plan-make {}",
            k,
            ff(g, 2),
            ff(p, 2),
            ff(u, 2),
            ff(made.get(k), 2),
            ff(pmade.get(k), 2)
        )?;
    }
    // raw inputs: delivered against plan
    writeln!(out, "  raw inputs taken against plan (items):")?;
    let mut raw: Vec<(&str, f64)> = pin.iter().collect();
    raw.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (k, p) in raw {
        if fl.contains(k) {
            continue;
        }
        writeln!(out, "    {:<22} plan {}  game {}  ({}%)", k, ff(p, 2), ff(gin.get(k), 2), ff(pct(gin.get(k), p), 0))?;
    }
    Ok(Totals { raw_in, leaving, made: made_t, used: used_t, left_beyond: unplanned, left_used_inside: inside })
}
