//! Port of tools/flow-sim/supply.py: the planned supply of each item on each belt network of a built factory, against
//! what its users there plan to take (from the model's flow combinator settings, no simulation).
//!
//! ```text
//! flow-sim supply <model.json> [--min 0.2] [--item NAME] [--data FILE | --no-upgrade]
//! ```
//!
//! Each maker's planned output of an item (crafts a second x amount x probability x (1 + productivity)) goes onto its
//! belts by the plan shares the check's builder set (o.share; an only output takes it all); each user's planned intake
//! of the item is split evenly over the channels it takes it from. A user whose networks' supply falls short of its
//! intake by more than --min (default 20%) is listed: it starves however well the factory runs. With the shares
//! balanced over all makers (control.lua share_flow), what is left is the layout's: a network only makers with too
//! little output reach. Networks with no maker are raw feeds (not listed). Approximate: hand-overs get what the belts'
//! shares leave (in the game direct insertion goes first), burnt results (ash) and fluids' by-products are not
//! counted; use it to compare builds, not as a verdict.
//!
//! Changed from the script: an old export is upgraded as it is read ([crate::upgrade]): the products' chances, which
//! an export from before 2026-12-03 lacks, so its makers no longer count a chance product as made every craft. Fixed:
//! a product's chance of 0 counted as 1 (`probability or 1`).

use crate::upgrade::Data;
use anyhow::Result;
use fo_check::py::{fixed, fsum, repr_f64, repr_str, round_py};
use indexmap::IndexMap;
use serde_json::Value;
use std::path::PathBuf;

pub const USAGE: &str = "flow-sim supply <model.json> [--min 0.2] [--item NAME] [--data FILE | --no-upgrade]";

#[derive(Clone, Debug)]
pub struct SupplyArgs {
    pub model: PathBuf,
    pub min: f64,
    pub item: Option<String>,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<SupplyArgs> {
    let mut a = super::Args::new(args, USAGE);
    let min = a.num::<f64>("--min")?.unwrap_or(0.2);
    let item = a.value("--item")?;
    let data = super::compare::data_arg(&mut a)?;
    let pos = a.positionals(1, 1)?;
    Ok(SupplyArgs { model: PathBuf::from(&pos[0]), min, item, data })
}

/// Python's repr() of a maker: (id, 'recipe', share), the share as Python's repr() of round(share, 3), or 'hand'.
fn repr_maker(m: &(i64, Option<String>, String)) -> String {
    let r = m.1.as_deref().map_or("None".to_string(), repr_str);
    format!("({}, {}, {})", m.0, r, m.2)
}

/// repr(round(share, 3)) as Python has it: a JSON integer stays an int, and `o.get("share") or 0` makes a share of
/// 0.0 (or none) the int 0.
fn repr_share(v: Option<&Value>) -> String {
    match v {
        Some(x) if truthy(Some(x)) => match x.as_i64() {
            Some(i) => i.to_string(),
            None => repr_f64(round_py(f(Some(x)), 3)),
        },
        _ => "0".into(),
    }
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::to_string)
}

fn f(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

/// A Lua table's entries: a list's, or an object's values (Python's dict.values()).
fn values(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().collect(),
        _ => vec![],
    }
}

/// Python's truth of a JSON value.
fn truthy(v: Option<&Value>) -> bool {
    v.is_some_and(fo_check::py::truthy)
}

/// supply.py on the model document [m]: its lines.
pub fn supply(m: &Value, min: f64, item: Option<&str>) -> Vec<String> {
    let ents = super::list(m.get("entities"));
    let recipes = m.get("recipes");
    // (the machine of each flow cell: the entity whose `cell` it is; the last one when two name it)
    let mut mach_of_cell: IndexMap<i64, &Value> = IndexMap::new();
    for e in &ents {
        if truthy(e.get("cell")) {
            mach_of_cell.insert(super::int(e.get("cell")), e);
        }
    }
    type Key = (String, String);
    let mut supply: IndexMap<Key, f64> = IndexMap::new();
    let mut makers: IndexMap<Key, Vec<(i64, Option<String>, String)>> = IndexMap::new();
    let flow_cells = || {
        ents.iter().filter_map(|c| {
            let cfg = c.get("flow_cfg").filter(|x| truthy(Some(x)))?;
            (cfg.get("program").and_then(Value::as_str) == Some("flow")).then_some((c, cfg))
        })
    };
    for (c, cfg) in flow_cells() {
        let p = cfg.get("params").unwrap_or(&Value::Null);
        let Some(mach) = mach_of_cell.get(&super::int(c.get("id"))) else { continue };
        let crafts = f(p.get("crafts"));
        let mid = super::int(mach.get("id"));
        let rname = s(mach.get("recipe"));
        let r = rname.as_deref().and_then(|n| recipes.and_then(|rs| rs.get(n)));
        for q in super::list(p.get("prods")) {
            if truthy(q.get("listen")) || truthy(q.get("catalyst")) {
                continue;
            }
            let k = s(q.get("k")).unwrap_or_default();
            let mut amt = 0.0;
            for pr in r.map(|r| values(r.get("products"))).unwrap_or_default() {
                let kind = if pr.get("type").and_then(Value::as_str) == Some("fluid") { "fluid/" } else { "item/" };
                if format!("{kind}{}", pr.get("name").and_then(Value::as_str).unwrap_or_default()) == k {
                    let a = match pr.get("amount").filter(|a| !a.is_null()) {
                        Some(a) => f(Some(a)),
                        None => (f(pr.get("amount_min")) + f(pr.get("amount_max"))) / 2.0,
                    };
                    amt += a * pr.get("probability").and_then(Value::as_f64).unwrap_or(1.0);
                }
            }
            let rate = crafts * amt * (1.0 + f(mach.get("productivity")));
            let outs: Vec<&Value> = super::list(q.get("outs")).into_iter().filter(|o| truthy(o.get("ch"))).collect();
            let shared = outs.iter().any(|o| o.get("share").is_some_and(|x| !x.is_null()));
            let hands: Vec<String> = values(q.get("hands")).iter().filter_map(|h| s(Some(h))).collect();
            // (outs by their plan shares, or evenly; machines it hands to share the rest evenly)
            let mut rest = 1.0;
            for o in &outs {
                let (share, shown) = if shared {
                    (f(o.get("share")), repr_share(o.get("share")))
                } else {
                    let x = 1.0 / (outs.len() + hands.len()) as f64;
                    (x, repr_f64(round_py(x, 3)))
                };
                rest -= share;
                let key = (k.clone(), s(o.get("ch")).unwrap_or_default());
                *supply.entry(key.clone()).or_default() += rate * share;
                makers.entry(key).or_default().push((mid, rname.clone(), shown));
            }
            for h in &hands {
                let key = (k.clone(), h.clone());
                *supply.entry(key.clone()).or_default() += rate * f64::max(rest, 0.0) / hands.len() as f64;
                makers.entry(key).or_default().push((mid, rname.clone(), "'hand'".into()));
            }
        }
    }
    // Per user: each network's supply goes to its users in proportion to their whole planned intake; a user is short
    // when what its networks give it falls below its intake by more than [min].
    let mut full: IndexMap<Key, f64> = IndexMap::new();
    let mut takes: IndexMap<(i64, Option<String>, String), (f64, Vec<String>)> = IndexMap::new();
    for (c, cfg) in flow_cells() {
        let Some(mach) = mach_of_cell.get(&super::int(c.get("id"))) else { continue };
        let p = cfg.get("params").unwrap_or(&Value::Null);
        for g in super::list(p.get("ings")) {
            if !truthy(g.get("take")) || !truthy(g.get("ch")) {
                continue;
            }
            let chs: Vec<String> = values(g.get("ch")).iter().filter_map(|c| s(Some(c))).collect();
            let k = s(g.get("k")).unwrap_or_default();
            let take = f(g.get("take"));
            for ch in &chs {
                *full.entry((k.clone(), ch.clone())).or_default() += take;
            }
            // (a dict of the channels: each once)
            let mut once: Vec<String> = vec![];
            for ch in chs {
                if !once.contains(&ch) {
                    once.push(ch);
                }
            }
            takes.insert((super::int(mach.get("id")), s(mach.get("recipe")), k), (take, once));
        }
    }
    let mut rows = vec![];
    for ((uid, rec, k), (take, chs)) in &takes {
        if item.is_some_and(|i| k.split_once('/').map_or(k.as_str(), |x| x.1) != i) {
            continue;
        }
        if !chs.iter().any(|ch| supply.contains_key(&(k.clone(), ch.clone()))) {
            continue; // raw feeds, hand-overs only
        }
        // (Python's sum(): compensated)
        let got = fsum(
            chs.iter()
                .map(|ch| (k.clone(), ch.clone()))
                .filter(|key| full.get(key).copied().unwrap_or(0.0) > 0.0)
                .map(|key| supply.get(&key).copied().unwrap_or(0.0) * take / full[&key]),
        );
        if got < take * (1.0 - min) {
            rows.push((got / take, *uid, rec.clone(), k.clone(), got, *take, chs.clone()));
        }
    }
    // (Python's sort of the tuples: by ratio, then user)
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)).then(a.3.cmp(&b.3)));
    let pct = |x: f64| format!("{}%", fixed(x * 100.0, 0));
    let mut out = vec![format!(
        "{} users whose networks' planned supply falls short of their planned intake by more than {}:",
        rows.len(),
        pct(min)
    )];
    for (ratio, uid, rec, k, got, take, chs) in rows {
        out.push(format!(
            "  #{uid} [{}] {k}: {}/s of {}/s ({})",
            rec.as_deref().unwrap_or("None"),
            fixed(got, 4),
            fixed(take, 4),
            pct(ratio)
        ));
        for ch in chs {
            let key = (k.clone(), ch.clone());
            let ms: Vec<String> =
                makers.get(&key).map(|v| v.iter().take(3).map(repr_maker).collect()).unwrap_or_default();
            out.push(format!(
                "      channel {ch}: supply {}/s for intake {}/s; makers [{}]",
                fixed(supply.get(&key).copied().unwrap_or(0.0), 4),
                fixed(full.get(&key).copied().unwrap_or(0.0), 4),
                ms.join(", ")
            ));
        }
    }
    out
}

/// supply.py: lines go to [say].
pub fn run(a: &SupplyArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let m = super::read_model(&a.model, &a.data)?;
    for l in supply(&m, a.min, a.item.as_deref()) {
        say(&l);
    }
    Ok(())
}
