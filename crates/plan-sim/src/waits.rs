//! Port of tools/plan-sim/waits.py.
//!
//! Who waits for whom in one in-game check: every machine's usual state, what it lacks or cannot get rid of, and the
//! state of the machines on the other side, and from the target down to the roots every wait ends at.
//! `plan-sim waits <run>/plan_rebalanced.json <run>/verify_report.json data/<game data>.json <target>`
//!
//! Sets of names (what a machine lacks, what it holds) are kept sorted, so the walks and the examples printed are the
//! same on every run.

use crate::balance::{base, measured_s, GameData};
use crate::graph::{roots_and_reach, tarjan};
use crate::plan::{num, read_json, Plan};
use crate::py::{fd, ff, fsum, repr_str, Tally};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::io::Write;

pub const USAGE: &str = "plan-sim waits plan.json verify_report.json game-data.json target";

/// One machine of the report, with what the analysis finds about it.
#[derive(Clone, Debug)]
pub struct Mach {
    pub recipe: String,
    pub crafts: f64,
    /// ingredient -> amount per craft, product -> amount per craft (in the recipe's order)
    pub ing: Vec<(String, f64)>,
    pub pro: Vec<(String, f64)>,
    /// share of the time in each group of statuses (work, off, full, short, or the game's own name)
    pub groups: Tally,
    /// crafts per second against the plan's mean for its recipe (0 when the plan has none)
    pub rel: f64,
    /// work (at least 80% working), else the group it spent most time in
    pub state: String,
    /// ingredients it holds less than one craft of
    pub lack: BTreeSet<String>,
    /// products it holds a craft's worth of (an item at least 1)
    pub stuck: BTreeSet<String>,
    /// the products it holds at all
    pub output: BTreeSet<String>,
    /// the networks (belts) it takes from and puts on
    pub feeds: BTreeSet<String>,
    pub drops: BTreeSet<String>,
}

impl Mach {
    /// What it holds: its stuck products, else anything in its output.
    pub fn holds(&self) -> &BTreeSet<String> {
        if self.stuck.is_empty() {
            &self.output
        } else {
            &self.stuck
        }
    }

    fn makes(&self, x: &str) -> bool {
        self.pro.iter().any(|e| e.0 == x)
    }
}

/// `{name: amount}` of an object in a report (input, output), or nothing.
fn amounts(v: Option<&Value>) -> Result<Vec<(String, f64)>> {
    match v {
        Some(Value::Object(o)) => o.iter().map(|(k, v)| Ok((k.clone(), num(v, "amount")?))).collect(),
        None | Some(Value::Null) | Some(Value::Array(_)) => Ok(vec![]),
        Some(v) => bail!("not an object of amounts ({v})"),
    }
}

/// The networks of a list or of a dict's values (`{}` when it has none).
fn nets(v: Option<&Value>) -> BTreeSet<String> {
    match v {
        Some(Value::Array(a)) => a.iter().map(Value::to_string).collect(),
        Some(Value::Object(o)) => o.values().map(Value::to_string).collect(),
        _ => BTreeSet::new(),
    }
}

fn group(status: &str) -> &str {
    match status {
        "working" => "work",
        // (switched off by the check's meter: by script, or by a circuit condition)
        "disabled_by_script" | "disabled_by_control_behavior" => "off",
        "full_output" | "waiting_for_space_in_destination" | "full_burnt_result_output" => "full",
        "item_ingredient_shortage" | "fluid_ingredient_shortage" | "no_ingredients" | "no_fuel" => "short",
        s => s,
    }
}

/// The report's machines as the analysis sees them.
pub fn machines(plan: &Plan, rep: &Value, d: &GameData) -> Result<Vec<Mach>> {
    let secs = measured_s(rep)?;
    let mut pc = Tally::new();
    let mut nmach = Tally::new();
    for m in &plan.machines {
        pc.add(base(&m.recipe), m.crafts);
        nmach.add(base(&m.recipe), 1.0);
    }
    let ms = rep.get("machines").and_then(Value::as_array).ok_or_else(|| anyhow!("the report has no machines"))?;
    let mut out = Vec::with_capacity(ms.len());
    for m in ms {
        let recipe = m.get("recipe").and_then(Value::as_str).unwrap_or("").to_string();
        let crafts = num(m.get("crafts").unwrap_or(&Value::Null), "crafts")?;
        let mut ing: Vec<(String, f64)> = Vec::new();
        let mut pro: Vec<(String, f64)> = Vec::new();
        let put = |d: &mut Vec<(String, f64)>, k: &str, v: f64| match d.iter_mut().find(|e| e.0 == k) {
            Some(e) => e.1 = v,
            None => d.push((k.to_string(), v)),
        };
        for x in d.parts(&recipe, "ingredients") {
            put(&mut ing, x["name"].as_str().unwrap_or(""), x.get("amount").and_then(Value::as_f64).unwrap_or(1.0));
        }
        for x in d.parts(&recipe, "products") {
            let a = x.get("amount").or_else(|| x.get("amount_max")).and_then(Value::as_f64).unwrap_or(1.0);
            put(&mut pro, x["name"].as_str().unwrap_or(""), a);
        }
        let fl: Vec<&Value> = match m.get("fluids") {
            Some(Value::Object(o)) => o.values().collect(),
            Some(Value::Array(a)) => a.iter().collect(),
            _ => vec![],
        };
        let (mut fin, mut fout) = (Tally::new(), Tally::new());
        for f in fl {
            if let Some(name) = f.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) {
                let a = f.get("amount").and_then(Value::as_f64).unwrap_or(0.0);
                if f.get("io").and_then(Value::as_str) == Some("input") {
                    fin.add(name, a);
                } else {
                    fout.add(name, a);
                }
            }
        }
        let st = amounts(m.get("statuses"))?;
        let tot = fsum(st.iter().map(|e| e.1));
        let tot = if tot == 0.0 { 1.0 } else { tot };
        let w = st.iter().find(|e| e.0 == "working").map_or(0.0, |e| e.1) / tot;
        let (pck, nk) = (pc.get(base(&recipe)), nmach.get(base(&recipe)));
        let planned = pck / nk.max(1.0);
        let rel = if planned > 0.0 { (crafts / secs) / planned } else { 0.0 };
        let mut groups = Tally::new();
        for (k, v) in &st {
            groups.add(group(k), v / tot);
        }
        // the group it spent most time in but work (the first of equals)
        let mut most: Option<(&str, f64)> = None;
        for (k, v) in groups.iter().filter(|e| e.0 != "work") {
            if most.is_none_or(|(_, b)| v > b) {
                most = Some((k, v));
            }
        }
        let state = if w >= 0.8 { "work" } else { most.map_or("work", |e| e.0) }.to_string();
        let mut have = Tally::new();
        for (k, v) in amounts(m.get("input"))? {
            have.add(&k, v);
        }
        for (k, v) in fin.iter() {
            have.add(k, v);
        }
        let lack = ing.iter().filter(|(k, a)| have.get(k) < *a).map(|e| e.0.clone()).collect();
        let held = amounts(m.get("output"))?;
        let held_of = |k: &str| held.iter().filter(|e| e.0 == k).map(|e| e.1).sum::<f64>();
        // a product it holds at least one craft's worth of (items), or a fluid box holding a craft's worth or more
        let stuck =
            pro.iter().filter(|(k, a)| held_of(k) >= a.max(1.0) || fout.get(k) >= *a).map(|e| e.0.clone()).collect();
        out.push(Mach {
            recipe,
            crafts,
            ing,
            pro,
            groups,
            rel,
            state,
            lack,
            stuck,
            output: held.into_iter().map(|e| e.0).collect(),
            feeds: nets(m.get("feeds")),
            drops: nets(m.get("drops")),
        });
    }
    Ok(out)
}

const ORDER: [&str; 6] = ["has", "flat", "atplan", "off", "blocked", "short"];

fn name_of(k: &str) -> &'static str {
    match k {
        "has" => "a maker stands full of it (it exists, it does not arrive)",
        "flat" => "its maker works flat out",
        "atplan" => "its maker makes its plan, others take it",
        "off" => "its maker is switched off",
        "blocked" => "its maker is blocked by another product",
        "short" => "its maker is short itself",
        _ => "a raw input",
    }
}

fn over(how: &str) -> &'static str {
    match how {
        "belt" => "belts",
        "pipe" => "pipes",
        _ => "robots",
    }
}

/// Adds one to a count kept in the order its keys came.
fn bump<K: PartialEq>(v: &mut Vec<(K, usize)>, k: K) {
    match v.iter_mut().find(|e| e.0 == k) {
        Some(e) => e.1 += 1,
        None => v.push((k, 1)),
    }
}

/// Counter.most_common(): highest first, ties in the order they came.
fn most_common<K: Clone>(v: &[(K, usize)]) -> Vec<(K, usize)> {
    let mut v = v.to_vec();
    v.sort_by_key(|e| std::cmp::Reverse(e.1));
    v
}

/// Examples kept per key, at most n.
fn example<K: PartialEq>(v: &mut Vec<(K, Vec<String>)>, k: K, n: usize, e: impl FnOnce() -> String) {
    let i = match v.iter().position(|x| x.0 == k) {
        Some(i) => i,
        None => {
            v.push((k, Vec::new()));
            v.len() - 1
        }
    };
    if v[i].1.len() < n {
        v[i].1.push(e());
    }
}

fn examples<K: PartialEq>(v: &[(K, Vec<String>)], k: &K, n: usize) -> String {
    v.iter().find(|x| x.0 == *k).map_or(String::new(), |x| x.1.iter().take(n).cloned().collect::<Vec<_>>().join("; "))
}

/// `{'a': 1}` of counts in the order they came.
fn dict_repr(v: &[(String, usize)]) -> String {
    format!("{{{}}}", v.iter().map(|(k, n)| format!("{}: {}", repr_str(k), n)).collect::<Vec<_>>().join(", "))
}

pub struct Waits<'a> {
    pub ms: &'a [Mach],
    fluids: &'a std::collections::HashSet<String>,
    makers: HashMap<&'a str, Vec<usize>>,
    users: HashMap<&'a str, Vec<usize>>,
    makers_on: HashMap<(&'a str, &'a str), Vec<usize>>,
    users_on: HashMap<(&'a str, &'a str), Vec<usize>>,
}

impl<'a> Waits<'a> {
    pub fn new(ms: &'a [Mach], d: &'a GameData) -> Self {
        let mut w = Waits {
            ms,
            fluids: &d.fluids,
            makers: HashMap::new(),
            users: HashMap::new(),
            makers_on: HashMap::new(),
            users_on: HashMap::new(),
        };
        for (i, m) in ms.iter().enumerate() {
            for (p, _) in &m.pro {
                w.makers.entry(p).or_default().push(i);
                for n in &m.drops {
                    w.makers_on.entry((n, p)).or_default().push(i);
                }
            }
            for (g, _) in &m.ing {
                w.users.entry(g).or_default().push(i);
                for n in &m.feeds {
                    w.users_on.entry((n, g)).or_default().push(i);
                }
            }
        }
        w
    }

    /// Machines that supply item x to machine c: makers on its belts, else (robots, pipes) every maker.
    pub fn sup(&self, c: usize, x: &str) -> (Vec<usize>, &'static str) {
        let mut d = Vec::new();
        for n in &self.ms[c].feeds {
            d.extend(self.makers_on.get(&(n.as_str(), x)).into_iter().flatten().copied());
        }
        if !d.is_empty() {
            return (d, "belt");
        }
        (self.makers.get(x).cloned().unwrap_or_default(), if self.fluids.contains(x) { "pipe" } else { "far" })
    }

    /// Machines that take item x from machine c: users on its belts, else every user.
    pub fn takers(&self, c: usize, x: &str) -> Vec<usize> {
        let mut us = Vec::new();
        for n in &self.ms[c].drops {
            us.extend(self.users_on.get(&(n.as_str(), x)).into_iter().flatten().copied());
        }
        if us.is_empty() {
            self.users.get(x).cloned().unwrap_or_default()
        } else {
            us
        }
    }

    /// The state of the supply of x to c (the best of its makers), how it comes, and the makers in that state.
    pub fn cls(&self, c: usize, x: &str) -> (&'static str, &'static str, Vec<usize>) {
        let (ms, how) = self.sup(c, x);
        if ms.is_empty() {
            return ("raw", how, vec![]);
        }
        let k: Vec<(&'static str, usize)> = ms
            .iter()
            .map(|&i| {
                let m = &self.ms[i];
                let s = match m.state.as_str() {
                    "work" => "flat",
                    "off" => "off",
                    "full" if m.stuck.contains(x) => "has",
                    "full" => "blocked",
                    _ if m.rel >= 0.9 => "atplan",
                    _ => "short",
                };
                (s, i)
            })
            .collect();
        let best = k.iter().map(|e| e.0).min_by_key(|s| ORDER.iter().position(|o| o == s)).unwrap();
        (best, how, k.iter().filter(|e| e.0 == best).map(|e| e.1).collect())
    }

    /// (the machine c waits for, why): short, the makers of what it lacks; full, the users of what it holds.
    pub fn waits(&self, c: usize) -> Vec<(Option<usize>, String)> {
        let m = &self.ms[c];
        let mut out = Vec::new();
        if m.state == "short" {
            for x in &m.lack {
                let (s, _) = self.sup(c, x);
                if s.is_empty() {
                    out.push((None, format!("lacks raw {x}")));
                }
                out.extend(s.into_iter().map(|k| (Some(k), format!("lacks {x}"))));
            }
        } else if m.state == "full" {
            for x in m.holds() {
                out.extend(self.takers(c, x).into_iter().map(|u| (Some(u), format!("holds {x}"))));
            }
        }
        out
    }

    fn desc(&self, i: usize) -> String {
        let m = &self.ms[i];
        let mut g: Vec<(&str, f64)> = m.groups.iter().collect();
        g.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let g: Vec<String> = g.iter().take(3).map(|(k, v)| format!("{} {}%", k, ff(100.0 * v, 0))).collect();
        let lack: Vec<&str> = m.lack.iter().map(String::as_str).collect();
        let holds: Vec<&str> = m.holds().iter().map(String::as_str).collect();
        format!(
            "{} [{}] {}% of plan; lacks {}; holds {}",
            m.recipe,
            g.join(", "),
            ff(100.0 * m.rel, 0),
            if lack.is_empty() { "-".to_string() } else { lack.join(",") },
            if holds.is_empty() { "-".to_string() } else { holds.join(",") }
        )
    }
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.len() != 4 {
        bail!("usage: {USAGE}");
    }
    let plan = Plan::read(&args[0])?;
    let rep = read_json(&args[1])?;
    let d = GameData::read(&args[2])?;
    waits(&plan, &rep, &d, &args[3], out)
}

pub fn waits(plan: &Plan, rep: &Value, d: &GameData, target: &str, out: &mut dyn Write) -> Result<()> {
    let secs = measured_s(rep)?;
    let ms = machines(plan, rep, d)?;
    let w = Waits::new(&ms, d);
    let n = ms.len();
    let planned = fsum(plan.machines.iter().map(|m| m.crafts));
    writeln!(
        out,
        "machines {}; crafts {} in {}s; planned {}",
        n,
        fd(fsum(ms.iter().map(|m| m.crafts))),
        fd(secs),
        ff(planned * secs, 0)
    )?;
    let mut states: Vec<(String, usize)> = Vec::new();
    for m in &ms {
        bump(&mut states, m.state.clone());
    }
    writeln!(out, "usual state: {}", dict_repr(&states))?;
    let cnt = |f: &dyn Fn(f64) -> bool| ms.iter().filter(|m| f(m.rel)).count();
    writeln!(
        out,
        "rate against plan: >=0.9: {}, 0.5-0.9: {}, 0.1-0.5: {}, <0.1: {}, none: {}",
        cnt(&|r| r >= 0.9),
        cnt(&|r| (0.5..0.9).contains(&r)),
        cnt(&|r| (0.1..0.5).contains(&r)),
        cnt(&|r| 0.0 < r && r < 0.1),
        cnt(&|r| r == 0.0)
    )?;
    // 1. every shortage in the factory by the state of the supply
    let short: Vec<usize> = (0..n).filter(|&i| ms[i].state == "short").collect();
    let mut tally: Vec<(&str, usize)> = Vec::new();
    let mut byhow: Vec<((&str, &str), usize)> = Vec::new();
    let mut exs: Vec<((&str, &str), Vec<String>)> = Vec::new();
    for &c in &short {
        for x in &ms[c].lack {
            let (k, how, _) = w.cls(c, x);
            bump(&mut tally, k);
            bump(&mut byhow, (k, how));
            example(&mut exs, (k, how), 6, || format!("{} for {}", x, ms[c].recipe));
        }
    }
    writeln!(
        out,
        "\nmachines usually short: {}, lacking {} ingredients in all; the supply side of each:",
        short.len(),
        tally.iter().map(|e| e.1).sum::<usize>()
    )?;
    let byhow_sorted = most_common(&byhow);
    for (k, v) in most_common(&tally) {
        writeln!(out, "  {:>4}  {}", v, name_of(k))?;
        for ((kk, how), m) in &byhow_sorted {
            if *kk == k {
                writeln!(out, "          {:>4} over {:<5} e.g. {}", m, over(how), examples(&exs, &(*kk, *how), 4))?;
            }
        }
    }
    // 2. full machines: is what they hold wanted?
    let mut lackers: HashMap<&str, Vec<usize>> = HashMap::new();
    for &c in &short {
        for x in &ms[c].lack {
            lackers.entry(x).or_default().push(c);
        }
    }
    let lacked = |x: &str| lackers.get(x).is_some_and(|v| !v.is_empty());
    let on_own_belt = |m: usize, x: &str| {
        lackers.get(x).into_iter().flatten().any(|&c| ms[c].feeds.intersection(&ms[m].drops).next().is_some())
    };
    let full: Vec<usize> = (0..n).filter(|&i| ms[i].state == "full").collect();
    let mut wanted: Vec<(&str, usize)> = Vec::new();
    let mut fex: Vec<(&str, Vec<String>)> = Vec::new();
    for &m in &full {
        let st = ms[m].holds();
        let w_same = st.iter().any(|x| on_own_belt(m, x));
        let w_any = st.iter().any(|x| lacked(x));
        let other: Vec<&str> =
            ms[m].pro.iter().map(|e| e.0.as_str()).filter(|x| !st.contains(*x) && lacked(x)).collect();
        let k = if w_same {
            "holds what a machine on its own belt lacks"
        } else if w_any {
            "holds what a machine elsewhere lacks"
        } else if !other.is_empty() {
            "holds what nobody lacks, while another of its products is lacked"
        } else {
            "holds what nobody lacks (idle, as it should be)"
        };
        bump(&mut wanted, k);
        example(&mut fex, k, 8, || {
            let held: Vec<&str> = st.iter().map(String::as_str).collect();
            let tail = if !other.is_empty() && !(w_same || w_any) {
                format!(" | lacked: {}", other.join(","))
            } else {
                String::new()
            };
            format!("{} ({}{})", ms[m].recipe, held.join(","), tail)
        });
    }
    writeln!(out, "\nmachines usually standing full: {}", full.len())?;
    for (k, v) in most_common(&wanted) {
        writeln!(out, "  {:>4}  {}\n          e.g. {}", v, k, examples(&fex, &k, 6))?;
    }
    // 3. off machines: is their product lacked?
    let off: Vec<usize> = (0..n).filter(|&i| ms[i].state == "off").collect();
    let mut oc: Vec<(&str, usize)> = Vec::new();
    let mut oex: Vec<(&str, Vec<String>)> = Vec::new();
    for &m in &off {
        let same: Vec<&str> = ms[m].pro.iter().map(|e| e.0.as_str()).filter(|x| on_own_belt(m, x)).collect();
        let anyw: Vec<&str> = ms[m].pro.iter().map(|e| e.0.as_str()).filter(|x| lacked(x)).collect();
        let k = if !same.is_empty() {
            "off while a machine on its own belt lacks its product"
        } else if !anyw.is_empty() {
            "off while a machine elsewhere lacks its product"
        } else {
            "off, product not lacked"
        };
        bump(&mut oc, k);
        example(&mut oex, k, 8, || {
            format!("{} ({})", ms[m].recipe, if same.is_empty() { &anyw } else { &same }.join(","))
        });
    }
    writeln!(out, "\nmachines usually switched off: {}", off.len())?;
    for (k, v) in most_common(&oc) {
        writeln!(out, "  {:>4}  {}\n          e.g. {}", v, k, examples(&oex, &k, 6))?;
    }
    // 4. waits-for graph and its loops
    let mut g: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (c, gc) in g.iter_mut().enumerate() {
        if ms[c].state == "short" {
            for x in &ms[c].lack {
                gc.extend(w.sup(c, x).0);
            }
        } else if ms[c].state == "full" {
            for x in ms[c].holds() {
                gc.extend(w.takers(c, x));
            }
        }
        gc.sort_unstable();
        gc.dedup();
    }
    let all: Vec<usize> = (0..n).collect();
    let comps = tarjan(&all, |v| g[v].clone());
    let mut big: Vec<&Vec<usize>> = comps.comps.iter().collect();
    big.sort_by_key(|c| std::cmp::Reverse(c.len()));
    writeln!(
        out,
        "\nwaits-for loops (machines each waiting, directly or through others, for one another): sizes [{}]",
        big.iter().take(8).map(|c| c.len().to_string()).collect::<Vec<_>>().join(", ")
    )?;
    let mut inloop: Vec<usize> = big.first().filter(|c| c.len() > 1).map_or(vec![], |c| c.to_vec());
    inloop.sort_unstable();
    let mut ls: Vec<(String, usize)> = Vec::new();
    for &i in &inloop {
        bump(&mut ls, ms[i].state.clone());
    }
    writeln!(out, "  in the biggest: {}", dict_repr(&ls))?;
    // 5. from the target down: where the chains end
    let tm: Vec<usize> = (0..n).filter(|&i| ms[i].makes(target)).collect();
    let mut seen = vec![false; n];
    let mut nseen = 0;
    let mut ends: Vec<((&str, &str), usize)> = Vec::new();
    let mut eex: Vec<((&str, &str), Vec<String>)> = Vec::new();
    let mut stack = tm.clone();
    while let Some(c) = stack.pop() {
        if seen[c] {
            continue;
        }
        seen[c] = true;
        nseen += 1;
        if ms[c].state != "short" {
            continue;
        }
        for x in &ms[c].lack {
            let (k, how, m) = w.cls(c, x);
            if k == "short" {
                stack.extend(m);
            } else {
                bump(&mut ends, (k, how));
                example(&mut eex, (k, how), 8, || format!("{} for {}", x, ms[c].recipe));
            }
        }
    }
    writeln!(out, "\nfrom {target} down through what each machine lacks: {nseen} machines; the chains end at")?;
    for ((k, how), v) in most_common(&ends) {
        writeln!(
            out,
            "  {:>4}  {}, over {}\n          e.g. {}",
            v,
            name_of(k),
            over(how),
            examples(&eex, &(k, how), 5)
        )?;
    }
    // 6. root causes: from the target follow every wait; where the waits end (or go round in a loop) is a root
    let mut gg: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut gorder: Vec<usize> = Vec::new();
    let mut why: HashMap<usize, BTreeSet<String>> = HashMap::new();
    let mut stack = tm.clone();
    while let Some(i) = stack.pop() {
        if gg.contains_key(&i) {
            continue;
        }
        let mut next = Vec::new();
        for (m, wy) in w.waits(i) {
            match m {
                None => {
                    why.entry(i).or_default().insert(wy);
                }
                Some(m) => {
                    next.push(m);
                    stack.push(m);
                }
            }
        }
        next.sort_unstable();
        next.dedup();
        gg.insert(i, next);
        gorder.push(i);
    }
    let adj = |v: usize| gg.get(&v).cloned().unwrap_or_default();
    let c = tarjan(&gorder, adj);
    let (sinks, reach) = roots_and_reach(&c, adj);
    writeln!(
        out,
        "\nfollowing every wait from {}: {} machines; their waits end at {} roots",
        target,
        gorder.len(),
        sinks.len()
    )?;
    let mut order = sinks.clone();
    order.sort_by_key(|s| std::cmp::Reverse(reach.get(s).copied().unwrap_or(0)));
    let mut kinds: Vec<(String, usize)> = Vec::new();
    let mut rows: Vec<(usize, String, &Vec<usize>)> = Vec::new();
    for s in order {
        let comp = &c.comps[s];
        let kind = if comp.len() > 1 {
            bump(&mut kinds, "loop".to_string());
            format!("loop of {} machines waiting for one another", comp.len())
        } else {
            let m = &ms[comp[0]];
            let k = match m.state.as_str() {
                "short" if m.rel >= 0.9 => "makes its plan, yet users go short".to_string(),
                "short" if why.contains_key(&comp[0]) => "short of a raw input".to_string(),
                "short" => "short (nothing to wait for?)".to_string(),
                "work" => "works flat out".to_string(),
                "off" => "switched off".to_string(),
                "full" => "stands full of what nobody takes".to_string(),
                other => format!("usually {other}"),
            };
            bump(&mut kinds, k.clone());
            k
        };
        rows.push((reach.get(&s).copied().unwrap_or(0), kind, comp));
    }
    for (k, v) in most_common(&kinds) {
        writeln!(out, "  {v:>3}  {k}")?;
    }
    writeln!(out)?;
    for (r, kind, comp) in rows.iter().take(45) {
        writeln!(out, "{r:>4} machines wait on: {kind}")?;
        for &i in comp.iter().take(14) {
            let d: String = w.desc(i).chars().take(230).collect();
            let tail = why
                .get(&i)
                .map_or(String::new(), |s| format!("  <- {}", s.iter().cloned().collect::<Vec<_>>().join(";")));
            writeln!(out, "        {d}{tail}")?;
        }
    }
    Ok(())
}
