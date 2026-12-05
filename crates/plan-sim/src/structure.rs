//! Port of tools/plan-sim/structure.py.
//!
//! What makes a plan fragile: how far machines can outrun their plan, how many items are balanced exactly and made
//! only as one of several products, and how much of the plan is one loop.
//! `plan-sim structure <run>/plan_rebalanced.json [biggest_loop.json]`

use crate::graph::tarjan;
use crate::plan::Plan;
use crate::py::{fd, ff, fsum, int_of, pmax, PyJson};
use anyhow::{anyhow, bail, Result};
use std::collections::HashMap;
use std::io::Write;

pub const USAGE: &str = "plan-sim structure plan.json [biggest_loop.json]";

/// A dict kept in insertion order, of floats added up as `defaultdict(float)` adds them.
fn add(d: &mut Vec<(String, f64)>, k: &str, v: f64) {
    match d.iter_mut().find(|e| e.0 == k) {
        Some(e) => e.1 += v,
        None => d.push((k.to_string(), 0.0 + v)),
    }
}

/// `d[i][r] = v` of a dict of dicts kept in insertion order.
fn put<'a>(d: &mut Vec<(String, Vec<(&'a str, f64)>)>, ix: &mut HashMap<String, usize>, i: &str, r: &'a str, v: f64) {
    let k = *ix.entry(i.to_string()).or_insert_with(|| {
        d.push((i.to_string(), Vec::new()));
        d.len() - 1
    });
    match d[k].1.iter_mut().find(|e| e.0 == r) {
        Some(e) => e.1 = v,
        None => d[k].1.push((r, v)),
    }
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.is_empty() || args.len() > 2 {
        bail!("usage: {USAGE}");
    }
    let p = Plan::read(&args[0])?;
    let mm = &p.machines;
    // per recipe: products and ingredients with rates (items and fluids together)
    let mut prod: HashMap<String, Vec<(String, f64)>> = HashMap::new();
    let mut cons: HashMap<String, Vec<(String, f64)>> = HashMap::new();
    for t in &p.terminals {
        if t.role == "PRODUCER" {
            let m = t.machine.ok_or_else(|| anyhow!("a producer terminal without a machine"))?;
            add(prod.entry(mm[m].recipe.clone()).or_default(), &t.item, t.rate);
        } else if t.role == "CONSUMER" {
            if let Some(m) = t.machine {
                add(cons.entry(mm[m].recipe.clone()).or_default(), &t.item, t.rate);
            }
        }
    }
    let mut count: HashMap<&str, i64> = HashMap::new();
    let mut crafts: HashMap<&str, f64> = HashMap::new();
    let mut maxc: HashMap<&str, f64> = HashMap::new();
    for m in mm {
        *count.entry(&m.recipe).or_insert(0) += 1;
        *crafts.entry(&m.recipe).or_insert(0.0) += m.crafts;
        *maxc.entry(&m.recipe).or_insert(0.0) += m.max_crafts;
    }
    let mut recipes: Vec<&str> = count.keys().copied().collect();
    recipes.sort();
    writeln!(out, "machines {} recipes {}", mm.len(), recipes.len())?;
    // S1 capacity over plan
    let mut ratio: Vec<f64> = recipes.iter().filter(|r| crafts[*r] > 0.0).map(|r| maxc[r] / crafts[r]).collect();
    ratio.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if ratio.is_empty() {
        bail!("no recipe of the plan crafts anything");
    }
    let q = |f: f64| -> Result<f64> { Ok(ratio[(ratio.len() - 1).min(int_of(f * ratio.len() as f64)? as usize)]) };
    writeln!(
        out,
        "S1 capacity / planned rate per recipe: median {}  p25 {}  p75 {}  p90 {};  >=2x: {}  >=10x: {}  >=100x: {} of {}",
        ff(q(0.5)?, 1),
        ff(q(0.25)?, 1),
        ff(q(0.75)?, 1),
        ff(q(0.9)?, 1),
        ratio.iter().filter(|&&x| x >= 2.0).count(),
        ratio.iter().filter(|&&x| x >= 10.0).count(),
        ratio.iter().filter(|&&x| x >= 100.0).count(),
        ratio.len()
    )?;
    // S2 coupling
    let empty: Vec<(String, f64)> = Vec::new();
    let prod_of = |r: &str| prod.get(r).unwrap_or(&empty);
    let cons_of = |r: &str| cons.get(r).unwrap_or(&empty);
    let mut np: Vec<(usize, i64)> = Vec::new();
    for r in &recipes {
        let n = prod_of(r).len();
        match np.iter_mut().find(|e| e.0 == n) {
            Some(e) => e.1 += 1,
            None => np.push((n, 1)),
        }
    }
    let mut nps = np.clone();
    nps.sort();
    let multi: i64 = np.iter().filter(|e| e.0 > 1).map(|e| e.1).sum();
    writeln!(
        out,
        "S2 products per recipe: {{{}}}  multi-product recipes: {} ({}%)",
        nps.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join(", "),
        multi,
        ff(100.0 * multi as f64 / recipes.len() as f64, 0)
    )?;
    let mut makers: Vec<(String, Vec<(&str, f64)>)> = Vec::new();
    let mut makix: HashMap<String, usize> = HashMap::new();
    let mut users: Vec<(String, Vec<(&str, f64)>)> = Vec::new();
    let mut useix: HashMap<String, usize> = HashMap::new();
    for r in &recipes {
        for (i, v) in prod_of(r) {
            put(&mut makers, &mut makix, i, r, *v);
        }
        for (i, v) in cons_of(r) {
            put(&mut users, &mut useix, i, r, *v);
        }
    }
    let mut items: Vec<&str> = makers.iter().chain(users.iter()).map(|e| e.0.as_str()).collect();
    items.sort();
    items.dedup();
    writeln!(
        out,
        "items {}  made in plan {}  raw {}",
        items.len(),
        makers.len(),
        items.iter().filter(|i| !makix.contains_key(**i)).count()
    )?;
    writeln!(
        out,
        "   items with >1 maker recipe: {} ; with >1 user recipe: {}",
        makers.iter().filter(|e| e.1.len() > 1).count(),
        users.iter().filter(|e| e.1.len() > 1).count()
    )?;
    // S3 knife edge: an item whose supply cannot follow its demand by itself
    let mut kn: Vec<(&str, i64)> = Vec::new();
    let mut ex: HashMap<&str, Vec<&str>> = HashMap::new();
    for (i, mk) in &makers {
        let sup = fsum(mk.iter().map(|e| e.1));
        let us = useix.get(i).map(|&k| &users[k].1);
        let use_ = us.map_or(0.0, |u| fsum(u.iter().map(|e| e.1)));
        let surplus = sup - use_;
        // makers that make only this, and makers of several products
        let solo = mk.iter().any(|e| prod_of(e.0).len() == 1);
        let multi = mk.iter().any(|e| prod_of(e.0).len() > 1);
        let k = if us.is_none_or(|u| u.is_empty()) {
            "only leaves (by-product or target)"
        } else if surplus > 1e-6 * pmax(1.0, sup) + 1e-9 {
            "used, with planned surplus leaving"
        } else if !multi {
            "exact, made only by single-product makers (self-regulating)"
        } else if solo {
            "exact, by-product supply plus a dedicated maker"
        } else {
            "exact, made ONLY as one of several products (knife edge)"
        };
        match kn.iter_mut().find(|e| e.0 == k) {
            Some(e) => e.1 += 1,
            None => kn.push((k, 1)),
        }
        ex.entry(k).or_default().push(i.as_str());
    }
    writeln!(out, "S3 items by how their supply meets demand:")?;
    let mut knm = kn.clone();
    knm.sort_by_key(|e| std::cmp::Reverse(e.1));
    for (k, v) in &knm {
        writeln!(out, "   {:>4}  {}   e.g. {}", v, k, ex[k].iter().take(6).copied().collect::<Vec<_>>().join(", "))?;
    }
    // S4 loops
    let rix: HashMap<&str, usize> = recipes.iter().enumerate().map(|(k, r)| (*r, k)).collect();
    // recipe -> the recipes using one of its products (sorted, so the walk is the same every run)
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, mk) in &makers {
        for (a, _) in mk {
            if let Some(&k) = useix.get(i) {
                adj.entry(rix[a]).or_default().extend(users[k].1.iter().map(|(b, _)| rix[b]));
            }
        }
    }
    for v in adj.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    let roots: Vec<usize> = (0..recipes.len()).collect();
    let c = tarjan(&roots, |v| adj.get(&v).cloned().unwrap_or_default());
    let mut big: Vec<usize> = c.comps.iter().map(Vec::len).collect();
    big.sort_by(|a, b| b.cmp(a));
    writeln!(
        out,
        "S4 loops: recipes in a loop with others: {} of {}; biggest loops: [{}]",
        big.iter().filter(|&&x| x > 1).sum::<usize>(),
        recipes.len(),
        big.iter().take(8).map(|x| x.to_string()).collect::<Vec<_>>().join(", ")
    )?;
    // max(sccs, key=len): the first of the longest
    let mut bigc = &c.comps[0];
    for comp in &c.comps {
        if comp.len() > bigc.len() {
            bigc = comp;
        }
    }
    writeln!(out, "   machines in the biggest loop: {}", fd(bigc.iter().map(|&r| count[recipes[r]] as f64).sum()))?;
    if let Some(path) = args.get(1) {
        let names = bigc.iter().map(|&r| PyJson::Str(recipes[r].to_string())).collect();
        std::fs::write(path, PyJson::Dict(vec![("big".into(), PyJson::List(names))]).dump())?;
    }
    Ok(())
}
