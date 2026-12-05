//! Port of tools/plan-sim/sim.py.
//!
//! A plan run as a factory with ideal transport: one pool per item that every maker fills and every user draws from,
//! machines at their real speed, pools of finite size, and the rules named on the command line. No layout at all:
//! whatever goes wrong here goes wrong whatever the layout.   `plan-sim sim plan.json target [key=value ...]`
//!
//! ```text
//!   rule=free     machines run whenever they have ingredients and room (as built; the default)
//!   rule=stock    a machine runs only while a pool of a product somebody uses is not full (pull); full products overflow
//!   cap=F         a meter: no machine faster than F x its plan      meter=all|brakeless|multi|shared  which machines
//!   noise=F       every meter off by up to +-F (seeded)             head=F  every recipe can run at least F x plan
//!   outlets=plan  every planned output and overflow leaves when its pool is full (default)
//!   outlets=check as the in-game check: what the factory also uses leaves when its pool is full, a pure surplus is
//!                 taken at its planned rate (its makers stand when it backs up), mixed leftovers always leave
//!   outlets=all|surplus|none
//!   sink=F        the target is taken at F x plan (0 = all of it)   raw=F  raw inputs arrive at F x plan (0 = any)
//!   seedkeep=0|1|warm  the loops' seeds (plan.json "seeds", catalysts) are put in once / kept topped up / kept until
//!                 measuring starts (as the check does)
//!   order=fixed|fair   who draws first from a pool: a fixed order (as positions on a belt) / shuffled every step
//!   outage=F:T0:T1     a share F of machines stands still from hour T0 to T1
//!   hours=H (measured over the last quarter)  seed=N  buf=S (a pool holds S seconds of planned flow)  trace=1  quiet=1
//!   Tried and not kept as answers (see docs/WHY_NO_SCIENCE.md): reserve=F, rule=kanban, tight=FILE:THRESHOLD.
//! ```
//!
//! Prints the target's rate against plan, how many machines made 90% of their plan and how many under 10%, crafts and
//! raw input against plan, and what left. trace=1 follows what each machine waits for from the target to where it ends.

use crate::graph::{roots_and_reach, tarjan};
use crate::plan::{read_json, Plan};
use crate::py::{div, ff, ffw, fsum, int_of, parse_float, pmax, pmin, repr_str, Opts, PyJson, PyRandom};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::io::Write;

pub const USAGE: &str = "plan-sim sim plan.json target [key=value ...]";

const DEF: &[(&str, &str)] = &[
    ("rule", "free"),
    ("cap", "0"),
    ("outlets", "plan"),
    ("reserve", "0"),
    ("sink", "0"),
    ("raw", "0"),
    ("head", "0"),
    ("order", "fixed"),
    ("buf", "60"),
    ("outage", ""),
    ("hours", "8"),
    ("seed", "1"),
    ("seedkeep", "0"),
    ("trace", "0"),
    ("dt", "5"),
    ("hops", "3"),
    ("quiet", "0"),
    ("meter", "all"),
    ("noise", "0"),
    ("noise1", "0"),
    ("hi", "0.8"),
    ("dump", ""),
    ("tight", ""),
    ("tcap", "1"),
    ("tnoise", "0"),
];

/// Adds v to the entry of item i (a dict kept in insertion order).
pub(crate) fn add_to(d: &mut Vec<(usize, f64)>, i: usize, v: f64) {
    match d.iter_mut().find(|e| e.0 == i) {
        Some(e) => e.1 += v,
        None => d.push((i, 0.0 + v)),
    }
}

pub(crate) fn get(d: &[(usize, f64)], i: usize) -> Option<f64> {
    d.iter().find(|e| e.0 == i).map(|e| e.1)
}

/// Where every item went over a whole run: what the pools held at the start and the end, what came in from outside
/// (raw inputs, sources, seeds topped up, and anything put back to keep a pool from going below empty), what the
/// machines made and used, and what was taken away (the target, outlets, overflow). Per item.
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub start: Vec<f64>,
    pub added: Vec<f64>,
    pub made: Vec<f64>,
    pub used: Vec<f64>,
    pub removed: Vec<f64>,
    /// at the end: in the pools, and (sim2) on the way or in the machines' own stocks
    pub end: Vec<f64>,
}

impl Ledger {
    pub fn new(n: usize) -> Self {
        let z = vec![0.0; n];
        Ledger { start: z.clone(), added: z.clone(), made: z.clone(), used: z.clone(), removed: z.clone(), end: z }
    }

    /// What the books miss for item i: 0 when every item is accounted for.
    pub fn imbalance(&self, i: usize) -> f64 {
        self.start[i] + self.added[i] + self.made[i] - self.used[i] - self.removed[i] - self.end[i]
    }

    /// The biggest amount item i moved by in a run, at least 1 (to judge an imbalance against).
    pub fn scale(&self, i: usize) -> f64 {
        [self.start[i], self.added[i], self.made[i], self.used[i], self.removed[i], self.end[i]]
            .into_iter()
            .fold(1.0, f64::max)
    }
}

/// A machine's state at the end of a run, as trace=1 reads it: stocked (rule=stock: every pool it fills for somebody
/// is full), short (of these ingredients, and under 90% of its plan), blocked (by these full products), running.
#[derive(Clone, Debug, PartialEq)]
pub struct MachineState {
    pub kind: &'static str,
    pub items: Vec<String>,
}

pub struct SimResult {
    pub items: Vec<String>,
    /// the target taken while measuring, against its plan (1.0: the plan)
    pub target: f64,
    /// per machine, its crafts while measuring against its plan (1.0 for a machine planned at zero)
    pub rel: Vec<f64>,
    pub state: Vec<MachineState>,
    pub ledger: Ledger,
    /// the lowest a pool went, against its size, at any time (below 0: a machine took what was not there)
    pub lowest: f64,
    /// the highest a pool stood after overflow, against its size (above 1: a pool held more than it can)
    pub highest: f64,
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.len() < 2 {
        bail!("usage: {USAGE}");
    }
    let plan = Plan::read(&args[0])?;
    simulate(&plan, &args[1], &args[2..], out)?;
    Ok(())
}

/// Runs the plan with the options given (key=value, as on the command line), printing what `sim` prints.
pub fn simulate(plan: &Plan, target: &str, args: &[String], out: &mut dyn Write) -> Result<SimResult> {
    let opt = Opts::parse(DEF, args)?;
    let mm = &plan.machines;
    let tt = &plan.terminals;
    let mut items: Vec<String> = tt.iter().map(|t| t.item.clone()).collect::<HashSet<_>>().into_iter().collect();
    items.sort();
    let ix: HashMap<&str, usize> = items.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
    let ni = items.len();
    let nm = mm.len();
    let mut ing: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nm];
    let mut pro: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nm];
    let mut flow = vec![0.0; ni];
    let mut planout = vec![false; ni];
    let mut is_raw = vec![true; ni];
    let mut used = vec![false; ni];
    for t in tt {
        let i = ix[t.item.as_str()];
        if t.role == "OUTPUT" {
            planout[i] = true;
        }
        let Some(m) = t.machine else { continue };
        let c = mm[m].crafts;
        if c <= 0.0 {
            continue;
        }
        if t.role == "PRODUCER" {
            add_to(&mut pro[m], i, div(t.rate, c));
            flow[i] += t.rate;
            is_raw[i] = false;
        } else if t.role == "CONSUMER" {
            add_to(&mut ing[m], i, div(t.rate, c));
            used[i] = true;
        }
    }
    let mut rawflow = vec![0.0; ni];
    for t in tt {
        let i = ix[t.item.as_str()];
        if t.role == "CONSUMER" && t.machine.is_some() && is_raw[i] {
            rawflow[i] += t.rate;
        }
    }
    let mut srcrate = vec![0.0; ni];
    for t in tt {
        let i = ix[t.item.as_str()];
        if t.role == "SOURCE" && !is_raw[i] {
            srcrate[i] += t.rate;
        }
    }
    let mut surplus = vec![false; ni];
    for (k, v) in &plan.outputs {
        if let Some(&i) = ix.get(k.as_str()) {
            if *v > 1e-9 {
                surplus[i] = true;
            }
        }
    }
    let ti = *ix.get(target).ok_or_else(|| anyhow!("the target {} is not an item of the plan", repr_str(target)))?;
    used[ti] = true;
    let om = opt.get("outlets");
    let mut outrate = vec![0.0; ni];
    let has_out: Vec<bool> = if om == "check" {
        // as the in-game check: what the factory also uses leaves only when its pool is full; a pure surplus is taken
        // at its planned rate (its makers stand when it backs up); mixed leftovers always leave
        let h = (0..ni).map(|i| planout[i] && (used[i] && i != ti || items[i].starts_with("mixed-"))).collect();
        for (k, v) in &plan.outputs {
            if let Some(&i) = ix.get(k.as_str()) {
                if !used[i] && !k.starts_with("mixed-") {
                    outrate[i] = *v;
                }
            }
        }
        h
    } else {
        match om {
            "plan" => planout.clone(),
            "all" => vec![true; ni],
            "surplus" => (0..ni).map(|i| surplus[i] || !used[i]).collect(),
            "none" => vec![false; ni],
            _ if ni == 0 => vec![],
            _ => bail!("outlets={}: it is plan, check, all, surplus or none", om),
        }
    };
    let pc: Vec<f64> = mm.iter().map(|m| m.crafts).collect();
    let mut speed: Vec<f64> = mm.iter().map(|m| pmax(m.max_crafts, m.crafts)).collect();
    let head = opt.float("head")?;
    if head > 0.0 {
        speed = speed.iter().zip(&pc).map(|(&s, &p)| pmax(s, head * p)).collect();
    }
    let dt = opt.float("dt")?;
    if !(dt > 0.0 && dt <= 3600.0) {
        bail!("dt={dt}: a step is more than 0 and at most an hour");
    }
    let buf = opt.float("buf")?;
    let mut big = vec![0.0; ni];
    for m in 0..nm {
        for &(i, a) in ing[m].iter().chain(pro[m].iter()) {
            big[i] = pmax(big[i], a);
        }
    }
    let capv: Vec<f64> = (0..ni).map(|i| pmax(pmax(buf * pmax(flow[i], rawflow[i]), 4.0 * big[i]), 1.0)).collect();
    let mut pool = vec![0.0; ni];
    // the loops' seeds: named in the plan, primed ports, and catalysts (an ingredient its machine also makes)
    let mut seeds: Vec<usize> = Vec::new();
    for s in &plan.seeds {
        if let Some(&i) = ix.get(s.as_str()) {
            seeds.push(i);
        }
    }
    for q in &plan.ports {
        if q.priming {
            if let Some(&i) = ix.get(q.item.as_str()) {
                seeds.push(i);
            }
        }
    }
    for m in 0..nm {
        for &(i, _) in &ing[m] {
            if get(&pro[m], i).is_some() {
                seeds.push(i);
            }
        }
    }
    seeds.sort_unstable();
    seeds.dedup();
    for &i in &seeds {
        pool[i] = capv[i] * 0.5;
    }
    let mut book = Ledger::new(ni);
    book.start = pool.clone();
    let (mut lowest, mut highest) = (0.0f64, 0.0f64);
    let seed = opt.int("seed")?;
    let mut rng = PyRandom::new(seed);
    let mut order: Vec<usize> = (0..nm).collect();
    rng.shuffle(&mut order);
    let mut mk: Vec<Vec<usize>> = vec![Vec::new(); ni];
    let mut us: Vec<Vec<usize>> = vec![Vec::new(); ni];
    for m in 0..nm {
        for &(j, _) in &pro[m] {
            mk[j].push(m);
        }
        for &(i, _) in &ing[m] {
            us[i].push(m);
        }
    }
    let rf = opt.float("reserve")?;
    // machine -> item -> the stock it leaves in the pool for the loop's own users
    let mut res: Vec<Vec<(usize, f64)>> = vec![Vec::new(); nm];
    let mut nres = 0usize;
    if rf > 0.0 {
        let mut nxt: Vec<HashSet<usize>> = vec![HashSet::new(); nm];
        for m in 0..nm {
            for &(j, _) in &pro[m] {
                nxt[m].extend(us[j].iter().copied());
            }
        }
        let hops = opt.int("hops")?;
        for i in 0..ni {
            if mk[i].is_empty() || us[i].len() < 2 {
                continue;
            }
            let tgt: HashSet<usize> = mk[i].iter().copied().collect();
            let mut inloop = Vec::new();
            for &u in &us[i] {
                let mut cur: HashSet<usize> = HashSet::from([u]);
                let mut seenu = cur.clone();
                let mut hit = tgt.contains(&u);
                for _ in 0..hops.max(0) {
                    if hit {
                        break;
                    }
                    cur = cur.iter().flat_map(|&v| nxt[v].iter().copied()).filter(|w| !seenu.contains(w)).collect();
                    seenu.extend(cur.iter().copied());
                    hit = cur.iter().any(|w| tgt.contains(w));
                }
                if hit {
                    inloop.push(u);
                }
            }
            if !inloop.is_empty() && inloop.len() < us[i].len() {
                nres += 1;
                for &u in &us[i] {
                    if !inloop.contains(&u) {
                        let r = rf * capv[i];
                        match res[u].iter_mut().find(|e| e.0 == i) {
                            Some(e) => e.1 = r,
                            None => res[u].push((i, r)),
                        }
                    }
                }
            }
        }
    }
    let mut wantl: Vec<Vec<usize>> =
        pro.iter().map(|d| d.iter().filter(|e| used[e.0]).map(|e| e.0).collect()).collect();
    // machine -> ingredients it only recycles (takes the surplus of)
    let mut recyc: Vec<Vec<usize>> = vec![Vec::new(); nm];
    if opt.get("rule") == "kanban" {
        // walk from the target up through suppliers; a supplier met while it is still on the path is downstream of
        // the machine asking: that draw is a loop closing. Where the item has another maker off the path the loop is
        // recycling.
        let mut state: HashMap<usize, u8> = HashMap::new();
        let mut fb: Vec<((usize, usize), HashSet<usize>)> = Vec::new();
        let mut fbix: HashMap<(usize, usize), usize> = HashMap::new();
        for &m0 in &mk[ti] {
            if state.contains_key(&m0) {
                continue;
            }
            // walk(m0), with the recursion as a stack of (machine, ingredient, maker) positions
            state.insert(m0, 1);
            let mut frames: Vec<(usize, usize, usize)> = vec![(m0, 0, 0)];
            while let Some(top) = frames.last_mut() {
                let (u, ii, mi) = *top;
                if ii >= ing[u].len() {
                    state.insert(u, 2);
                    frames.pop();
                    continue;
                }
                let i = ing[u][ii].0;
                if mi >= mk[i].len() {
                    top.1 += 1;
                    top.2 = 0;
                    continue;
                }
                top.2 += 1;
                let m = mk[i][mi];
                match state.get(&m) {
                    Some(1) => {
                        let k = *fbix.entry((i, u)).or_insert_with(|| {
                            fb.push(((i, u), HashSet::new()));
                            fb.len() - 1
                        });
                        fb[k].1.insert(m);
                    }
                    None => {
                        state.insert(m, 1);
                        frames.push((m, 0, 0));
                    }
                    _ => {}
                }
            }
        }
        let (mut nrec, mut ness) = (0usize, 0usize);
        for ((i, u), ms) in &fb {
            if mk[*i].iter().any(|m| !ms.contains(m)) {
                if !recyc[*u].contains(i) {
                    recyc[*u].push(*i);
                }
                nrec += 1;
            } else {
                ness += 1;
            }
        }
        let fwd: Vec<bool> = (0..ni).map(|i| i == ti || us[i].iter().any(|&u| !recyc[u].contains(&i))).collect();
        wantl = pro.iter().map(|d| d.iter().filter(|e| fwd[e.0]).map(|e| e.0).collect()).collect();
        writeln!(
            out,
            "   kanban: {} loop-closing draws, {} of them recycling (surplus only), {} essential; machines with no product that counts as demand: {}",
            fb.len(),
            nrec,
            ness,
            (0..nm).filter(|&m| pc[m] > 0.0 && wantl[m].is_empty()).count()
        )?;
    }
    let hi = opt.float("hi")?;
    let rule = opt.get("rule");
    let stock = rule == "stock" || rule == "kanban";
    let capf = opt.float("cap")?;
    let rawf = opt.float("raw")?;
    let sinkf = opt.float("sink")?;
    let seedkeep = matches!(opt.get("seedkeep"), "1" | "warm");
    let seedwarm = opt.get("seedkeep") == "warm";
    let mt = opt.get("meter");
    let nusers: Vec<usize> = us.iter().map(Vec::len).collect();
    let nz = opt.float("noise")?;
    let nz1 = opt.float("noise1")?;
    let mut r2 = PyRandom::new(seed + 77);
    let mut capm: Vec<f64> = (0..nm)
        .map(|_| {
            let a = r2.uniform(-nz, nz);
            let b = r2.uniform(0.0, nz1);
            capf * (1.0 + a + b)
        })
        .collect();
    let metered: Vec<bool> = (0..nm)
        .map(|m| {
            mt == "all"
                || (mt == "brakeless" && pro[m].iter().all(|e| has_out[e.0]))
                || (mt == "multi" && pro[m].len() > 1)
                || (mt == "outlet" && pro[m].iter().any(|e| has_out[e.0]))
                || (mt == "shared" && ing[m].iter().any(|e| nusers[e.0] > 1))
                || (mt == "sharednotraw" && ing[m].iter().any(|e| nusers[e.0] > 1 && !is_raw[e.0]))
        })
        .collect();
    if capf > 0.0 && mt != "all" {
        writeln!(out, "   metered machines: {} of {}", metered.iter().filter(|&&b| b).count(), nm)?;
    }
    if !opt.get("tight").is_empty() {
        let parts: Vec<&str> = opt.get("tight").split(':').collect();
        let [f, thr] = parts[..] else {
            bail!("tight={} is not FILE:THRESHOLD", opt.get("tight"));
        };
        let prev = read_json(f)?;
        let prev = prev.as_array().ok_or_else(|| anyhow!("{f}: not a list"))?;
        let tn = opt.float("tnoise")?;
        let mut ntight = 0;
        for m in 0..nm {
            let p = prev.get(m).ok_or_else(|| anyhow!("{f} has no rate for machine {m}"))?;
            if crate::plan::num(p, f)? >= parse_float(thr)? {
                capm[m] = opt.float("tcap")? * (1.0 + r2.uniform(-tn, tn));
                ntight += 1;
            }
        }
        writeln!(out, "   tightly metered machines: {ntight} of {nm}")?;
    }
    let steps = int_of(opt.float("hours")? * 3600.0 / dt)?;
    let warm = (steps * 3).div_euclid(4);
    let mut down: HashSet<usize> = HashSet::new();
    let (mut o0, mut o1) = (-1i64, -1i64);
    if !opt.get("outage").is_empty() {
        let parts: Vec<&str> = opt.get("outage").split(':').collect();
        let [f, a, b] = parts[..] else {
            bail!("outage={} is not F:T0:T1", opt.get("outage"));
        };
        o0 = int_of(parse_float(a)? * 3600.0 / dt)?;
        o1 = int_of(parse_float(b)? * 3600.0 / dt)?;
        let share = parse_float(f)?;
        if !(0.0..=1.0).contains(&share) {
            bail!("outage={}: the share of machines is from 0 to 1", opt.get("outage"));
        }
        let k = int_of(share * nm as f64)?;
        let population: Vec<usize> = (0..nm).collect();
        down = rng.sample(&population, k as usize)?.into_iter().collect();
    }
    let fair = opt.get("order") == "fair";
    let wantp: Vec<Vec<(usize, f64)>> =
        wantl.iter().enumerate().map(|(m, w)| w.iter().map(|&j| (j, get(&pro[m], j).unwrap())).collect()).collect();
    let mut done = vec![0.0; nm];
    let mut donem = vec![0.0; nm];
    let mut leak = vec![0.0; ni];
    let mut rawin = vec![0.0; ni];
    let mut sci = 0.0;
    let mut seeded: Vec<(usize, f64)> = Vec::new();
    let mut seededix: HashMap<usize, usize> = HashMap::new();
    let mut hist: Vec<f64> = Vec::new();
    // steps in an hour (sim.py counted 720, an hour only at dt=5)
    let hour = int_of(3600.0 / dt)?;
    if hour < 1 {
        bail!("dt is over an hour");
    }
    for s in 0..steps {
        for i in 0..ni {
            if is_raw[i] {
                let add = if rawf > 0.0 { pmin(rawf * rawflow[i] * dt, capv[i] - pool[i]) } else { capv[i] - pool[i] };
                pool[i] += add;
                book.added[i] += add;
                if s >= warm {
                    rawin[i] += add;
                }
            }
        }
        for i in 0..ni {
            if srcrate[i] > 0.0 {
                let add = pmin((if rawf > 0.0 { rawf } else { 1.5 }) * srcrate[i] * dt, capv[i] - pool[i]);
                pool[i] += add;
                book.added[i] += add;
            }
            if outrate[i] > 0.0 {
                let gone = pmin(pool[i], outrate[i] * dt);
                pool[i] -= gone;
                book.removed[i] += gone;
            }
        }
        if seedkeep && !(seedwarm && s >= warm) {
            for &i in &seeds {
                if pool[i] < 0.1 * capv[i] {
                    if s >= warm {
                        let k = *seededix.entry(i).or_insert_with(|| {
                            seeded.push((i, 0.0));
                            seeded.len() - 1
                        });
                        seeded[k].1 += 0.1 * capv[i] - pool[i];
                    }
                    book.added[i] += 0.1 * capv[i] - pool[i];
                    pool[i] = 0.1 * capv[i];
                }
            }
        }
        let take = if sinkf > 0.0 { pmin(pool[ti], sinkf * flow[ti] * dt) } else { pool[ti] };
        pool[ti] -= take;
        book.removed[ti] += take;
        if s >= warm {
            sci += take;
        }
        if s % hour == 0 {
            hist.push(0.0);
        }
        *hist.last_mut().unwrap() += take;
        if fair {
            rng.shuffle(&mut order);
        }
        let out_now = o0 <= s && s < o1;
        for &m in &order {
            if pc[m] <= 0.0 || (out_now && down.contains(&m)) {
                continue;
            }
            let mut x = speed[m] * dt;
            if capf > 0.0 && metered[m] {
                x = pmin(x, capm[m] * pc[m] * dt);
            }
            if stock {
                let mut room = 0.0;
                for &(j, p) in &wantp[m] {
                    let v = div(capv[j] - pool[j], p);
                    if v > room {
                        room = v;
                    }
                }
                if room < x {
                    x = room;
                }
                if x <= 1e-12 {
                    continue;
                }
            }
            let rm = &res[m];
            let rc = &recyc[m];
            for &(i, a) in &ing[m] {
                let have = if let Some(r) = get(rm, i) {
                    pool[i] - r
                } else if rc.contains(&i) {
                    pool[i] - hi * capv[i]
                } else {
                    pool[i]
                };
                let v = div(have, a);
                if v < x {
                    x = v;
                }
            }
            if x <= 1e-12 {
                continue;
            }
            if !stock {
                for &(j, p) in &pro[m] {
                    if has_out[j] {
                        continue;
                    }
                    let v = div(capv[j] - pool[j], p);
                    if v < x {
                        x = v;
                    }
                }
                if x <= 1e-12 {
                    continue;
                }
            }
            for &(i, a) in &ing[m] {
                pool[i] -= a * x;
                book.used[i] += a * x;
                lowest = lowest.min(pool[i] / capv[i]);
            }
            for &(j, p) in &pro[m] {
                pool[j] += p * x;
                book.made[j] += p * x;
            }
            done[m] += x;
            if s >= warm {
                donem[m] += x;
            }
        }
        for i in 0..ni {
            if pool[i] > capv[i] {
                if s >= warm {
                    leak[i] += pool[i] - capv[i];
                }
                book.removed[i] += pool[i] - capv[i];
                pool[i] = capv[i];
            }
            highest = highest.max(pool[i] / capv[i]);
        }
    }
    book.end = pool.clone();
    let span = (steps - warm) as f64 * dt;
    let rel: Vec<f64> = (0..nm).map(|m| if pc[m] > 0.0 { div(div(donem[m], span), pc[m]) } else { 1.0 }).collect();
    let name = opt.changed(&["trace", "quiet"]).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ");
    let name = if name.is_empty() { "rule=free (as built)".to_string() } else { name };
    if !opt.get("dump").is_empty() {
        let list =
            PyJson::List((0..nm).map(|m| if pc[m] > 0.0 { PyJson::Float(rel[m]) } else { PyJson::Int(1) }).collect());
        std::fs::write(opt.get("dump"), list.dump())?;
    }
    let planleak = fsum(plan.outputs.iter().map(|(_, v)| *v));
    writeln!(
        out,
        "{:<58} target {}% | at plan (>=90%) {:>3}, dead (<10%) {:>3} of {} | crafts {}% | raw {}% | leaving {}/s (plan {})",
        name,
        ffw(div(div(100.0 * sci, span), flow[ti]), 3, 0),
        rel.iter().filter(|&&r| r >= 0.9).count(),
        rel.iter().filter(|&&r| r < 0.1).count(),
        nm,
        ffw(div(div(100.0 * fsum(donem.iter().copied()), span), fsum(pc.iter().copied())), 3, 0),
        ffw(div(div(100.0 * fsum(rawin.iter().copied()), span), pmax(1e-9, fsum(rawflow.iter().copied()))), 3, 0),
        ffw(div(fsum(leak.iter().copied()), span), 4, 0),
        ff(planleak, 0)
    )?;
    if opt.get("quiet") != "1" {
        let byhour: Vec<String> = hist.iter().map(|&h| ff(div(100.0 * h, flow[ti] * 3600.0), 0)).collect();
        writeln!(out, "   target by hour, % of plan: {}", byhour.join(" "))?;
        if nres > 0 {
            writeln!(out, "   {nres} loop items keep a reserve")?;
        }
        if seedkeep {
            let mut most = seeded.clone();
            most.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            most.truncate(6);
            writeln!(
                out,
                "   seeds topped up: {} items, {}/s; most: {}",
                seeded.len(),
                ff(div(fsum(seeded.iter().map(|e| e.1)), span), 2),
                most.iter()
                    .map(|&(i, v)| format!("{} {}/s", items[i], ff(div(v, span), 3)))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
        }
        let mut over: Vec<(f64, &str)> = (0..nm).map(|m| (rel[m], mm[m].recipe.as_str())).collect();
        over.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then_with(|| b.1.cmp(a.1)));
        over.truncate(5);
        writeln!(
            out,
            "   furthest over plan: {}",
            over.iter().map(|(v, r)| format!("{} {}x", r, ff(*v, 1))).collect::<Vec<_>>().join(", ")
        )?;
    }
    let status = |m: usize| -> (&'static str, Vec<usize>) {
        if stock && !wantl[m].iter().any(|&j| pool[j] < capv[j] - 1e-9) {
            return ("stocked", vec![]);
        }
        let lim = if capf > 0.0 && metered[m] { capm[m] * pc[m] * dt } else { speed[m] * dt };
        let sh: Vec<usize> = ing[m]
            .iter()
            .filter(|&&(i, a)| {
                let r = get(&res[m], i).unwrap_or(0.0);
                let h = if recyc[m].contains(&i) { hi * capv[i] } else { 0.0 };
                div(pool[i] - r - h, a) < 0.5 * lim
            })
            .map(|e| e.0)
            .collect();
        if !sh.is_empty() && rel[m] < 0.9 {
            return ("short", sh);
        }
        let bl: Vec<usize> = pro[m]
            .iter()
            .filter(|&&(j, p)| !stock && !has_out[j] && div(capv[j] - pool[j], p) < 1e-9)
            .map(|e| e.0)
            .collect();
        if !bl.is_empty() {
            return ("blocked", bl);
        }
        ("running", vec![])
    };
    let states: Vec<(&'static str, Vec<usize>)> = (0..nm).map(status).collect();
    if opt.get("trace") == "1" {
        let mut g_order: Vec<usize> = Vec::new();
        let mut g: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut st: HashMap<usize, (&'static str, Vec<usize>)> = HashMap::new();
        let mut stack: Vec<usize> = (0..nm).filter(|&m| get(&pro[m], ti).is_some()).collect();
        let mut seen: HashSet<usize> = HashSet::new();
        while let Some(m) = stack.pop() {
            if !seen.insert(m) {
                continue;
            }
            let s_ = states[m].clone();
            let mut set: Vec<usize> = Vec::new();
            if s_.0 == "short" {
                for &i in &s_.1 {
                    for &k in &mk[i] {
                        set.push(k);
                        stack.push(k);
                    }
                }
            } else if s_.0 == "blocked" {
                for &j in &s_.1 {
                    for &k in &us[j] {
                        set.push(k);
                        stack.push(k);
                    }
                }
            }
            set.sort_unstable();
            set.dedup();
            st.insert(m, s_);
            g_order.push(m);
            g.insert(m, set);
        }
        let adj = |v: usize| g.get(&v).cloned().unwrap_or_default();
        let c = tarjan(&g_order, adj);
        let (sinks, reach) = roots_and_reach(&c, adj);
        let d = |m: usize| {
            let (k, v) = &st[&m];
            let what = if v.is_empty() {
                String::new()
            } else {
                format!(" {}", v.iter().map(|&i| items[i].as_str()).collect::<Vec<_>>().join(","))
            };
            format!("{} [{}{}] {}%", mm[m].recipe, k, what, ff(100.0 * rel[m], 0))
        };
        writeln!(out, "   waits from the target: {} machines, ending at {} roots", seen.len(), sinks.len())?;
        let mut order_s = sinks.clone();
        order_s.sort_by_key(|k| std::cmp::Reverse(reach.get(k).copied().unwrap_or(0)));
        for &k in order_s.iter().take(14) {
            let comp = &c.comps[k];
            let head = if comp.len() > 1 { format!("a loop of {}: ", comp.len()) } else { String::new() };
            writeln!(
                out,
                "     {:>4} wait on {}{}",
                reach.get(&k).copied().unwrap_or(0),
                head,
                comp.iter().take(6).map(|&m| d(m)).collect::<Vec<_>>().join(" | ")
            )?;
        }
    }
    Ok(SimResult {
        target: div(div(sci, span), flow[ti]),
        rel,
        state: states
            .into_iter()
            .map(|(kind, v)| MachineState { kind, items: v.into_iter().map(|i| items[i].clone()).collect() })
            .collect(),
        items,
        ledger: book,
        lowest,
        highest,
    })
}
