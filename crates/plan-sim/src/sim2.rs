//! Port of tools/plan-sim/sim2.py.
//!
//! The plan-level model again (see sim.rs: one pool per item, no layout), with who gets a short item decided item by
//! item, and rates that may come from a plan with margins.   `plan-sim sim2 plan.json target [key=value ...]`
//!
//! ```text
//!   caps=FILE    each machine's rate limit from margin (rates with a margin); else cap=F times its plan (0: none)
//!   scale=F      the caps file's rates times F (the whole factory slower: the target is then F of its plan at best)
//!   noise=F      every limit off by up to +-F        lo=F  every limit low by up to F (a machine that cannot keep up)
//!   share=order|small|large|prop   a short item goes to its users in a fixed random order (as positions on a belt) /
//!                smallest planned user first / largest first / in proportion
//!   rule=free|stock   machines run whenever they can / only while a pool of a product somebody uses is not full
//!   outlets=all|check|plan|none   which pools overflow when full (caps' carriers never do)
//!   sink=F  raw=F  buf=S  seedbuf=S (pools of the loops' seed items hold S seconds)  seedkeep=0|1|warm
//!   units=1 (whole crafts only; the meter is a bucket of bucket=N crafts plus bsecs=S seconds of its rate)
//!   lag=S (what is made arrives S seconds later)
//!   built=1 (no machine faster than its top speed in the plain plan: an existing layout)
//!   meter=all|outlet (outlet: only machines with an overflow on some product are metered; the others run until the
//!            pools they fill are full)
//!   fill=K:H (for the first H hours every meter runs K times faster, as far as its machine can: a fast start)
//!   boost=N (a machine runs at its own full speed, outside its meter, while a product somebody uses has less than N
//!            crafts' worth in its pool: the start-up and catch-up rule)
//!   prog0=N|auto|users (every meter starts with N crafts in hand; auto: enough to give the biggest user of its products
//!             one craft; users: enough for every user's craft at once, as the in-game check counts it)
//!   prog0f=F (auto, users: F crafts' worth instead of one)
//!   bigk=N (a pool holds at least N crafts' worth of its biggest batch; default 4)
//!   fluidk=N (a fluid's pool holds N crafts' worth of its biggest batch, a minute of its flow, or two of its makers'
//!             batches, no more: pipes without storage tanks; default: fluids as items)
//!   ringroom=F (the carriers' pools hold F times as much, starting as full as before: storage that takes any number
//!               of cages and barrels, so that a ring never stands full; default 1)
//!   reqmin=N (with tank: every item ingredient also waits in a requester chest that asks for ten minutes' worth, at
//!             least N: the robot-built factory's chests ask for at least 10)
//!   needfirst=1 (with tank: machines holding less than a craft's worth are filled to one craft first, in the order,
//!                and only what is left goes to the stocks: an inserter that works only while its machine is short)
//!   tank=K (each machine keeps its own stock of every input, K crafts' worth, and fills it before anything else, first
//!           come first served in the share order, working or not: the game's machines hold two crafts' worth)
//!   outage=F:T0:T1  hours=H  seed=N (noise and order)  runs=N (repeat with seeds seed..seed+N-1, print the spread)
//!   trace=1 (what the target waits for)  trace=2 (the first machines to fall behind)  trace=3 (where the items go)
//! ```

use crate::plan::{read_json, Plan};
use crate::py::{div, ff, ffw, fsum, int_float, int_of, parse_float, pmax, pmin, repr_str, Opts, PyRandom};
use crate::sim::{add_to, get, Ledger};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::io::Write;

pub const USAGE: &str = "plan-sim sim2 plan.json target [key=value ...]";

const DEF: &[(&str, &str)] = &[
    ("caps", ""),
    ("cap", "0"),
    ("noise", "0"),
    ("lo", "0"),
    ("share", "order"),
    ("rule", "free"),
    ("outlets", "all"),
    ("sink", "0"),
    ("raw", "0"),
    ("buf", "60"),
    ("seedbuf", "0"),
    ("seedkeep", "0"),
    ("outage", ""),
    ("hours", "8"),
    ("seed", "1"),
    ("runs", "1"),
    ("trace", "0"),
    ("dt", "5"),
    ("quiet", "0"),
    ("big", "1"),
    ("units", "0"),
    ("lag", "0"),
    ("ringseed", "0.2"),
    ("bucket", "2"),
    ("bsecs", "0"),
    ("bigk", "4"),
    ("prog0", "1"),
    ("scale", "1"),
    ("boost", "0"),
    ("meter", "all"),
    ("fill", "1:0"),
    ("built", "0"),
    ("tank", "0"),
    ("fluidk", ""),
    ("ringroom", "1"),
    ("prog0f", "1"),
    ("reqmin", "0"),
    ("needfirst", "0"),
];

/// Everything a run needs, fixed before the runs.
struct Model<'a> {
    opt: &'a Opts,
    plan: &'a Plan,
    items: Vec<String>,
    ni: usize,
    nm: usize,
    ing: Vec<Vec<(usize, f64)>>,
    pro: Vec<Vec<(usize, f64)>>,
    flow: Vec<f64>,
    is_raw: Vec<bool>,
    rawflow: Vec<f64>,
    srcrate: Vec<f64>,
    ti: usize,
    pc: Vec<f64>,
    ratio: Vec<f64>,
    exempt: HashSet<usize>,
    capf: f64,
    has_out: Vec<bool>,
    outrate: Vec<f64>,
    dt: f64,
    c0: Vec<f64>,
    seeds: HashSet<usize>,
    capv: Vec<f64>,
    seedlvl: Vec<f64>,
    ringroom: f64,
    /// per machine, per ingredient (in ing's order): what its requester chest asks for
    reqst: Vec<Vec<f64>>,
    needfirst: bool,
    mk: Vec<Vec<usize>>,
    us: Vec<Vec<usize>>,
    /// per machine, the products somebody uses, with the amount a craft makes
    wantl: Vec<Vec<(usize, f64)>>,
    stock: bool,
    rawf: f64,
    sinkf: f64,
    seedkeep: bool,
    seedwarm: bool,
    steps: i64,
    warm: i64,
    ringseed: f64,
    fillk: f64,
    fills: i64,
    boostk: f64,
    lowlvl: Vec<f64>,
    bucket: f64,
    bsecs: f64,
    prog0: f64,
    prog0f: f64,
    nz: f64,
    lo: f64,
    units: bool,
    tankk: f64,
}

/// One run of the model.
pub struct RunResult {
    /// the target taken while measuring, against its plan (1.0: the plan)
    pub target: f64,
    /// machines at 90% of their rate or more, under 10%, of those planned to run
    pub ok: usize,
    pub dead: usize,
    pub n: usize,
    /// crafts and raw input while measuring, against plan; what overflowed per second
    pub crafts: f64,
    pub raw: f64,
    pub leak: f64,
    /// the target taken in each hour
    pub hist: Vec<f64>,
    /// per machine, its crafts while measuring against its rate (1.0 for a machine planned at zero)
    pub rel: Vec<f64>,
    /// per machine at the end: the ingredients it holds less than a step's crafts of (whole crafts: one craft of)
    pub lacking: Vec<Vec<String>>,
    /// per machine at the end: its products that have no outlet and whose pool is full
    pub blocked: Vec<Vec<String>>,
    pub ledger: Ledger,
    /// the lowest a pool went and the highest it stood after overflow, against its size, at any time
    pub lowest: f64,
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

/// Runs the plan with the options given (key=value, as on the command line), printing what `sim2` prints; one result
/// per run (runs=N).
pub fn simulate(plan: &Plan, target: &str, args: &[String], out: &mut dyn Write) -> Result<Vec<RunResult>> {
    let opt = Opts::parse(DEF, args)?;
    let model = Model::new(plan, target, &opt)?;
    let name = opt
        .changed(&["trace", "quiet", "runs"])
        .map(|(k, v)| format!("{}={}", k, if k != "caps" { v } else { v.rsplit('/').next().unwrap_or(v) }))
        .collect::<Vec<_>>()
        .join(" ");
    let name = if name.is_empty() { "as built".to_string() } else { name };
    let runs = opt.int("runs")?;
    let s0 = opt.int("seed")?;
    let mut rs = Vec::new();
    for k in 0..runs.max(0) {
        rs.push(model.run(s0 + k, k == 0, out)?);
    }
    if rs.is_empty() {
        bail!("runs={runs}: at least one run");
    }
    let mut t: Vec<f64> = rs.iter().map(|r| r.target).collect();
    t.sort_by(|a, b| a.partial_cmp(b).unwrap());
    if runs == 1 {
        let r = &rs[0];
        writeln!(
            out,
            "{:<64} target {}% | at rate (>=90%) {:>3}, dead {:>3} of {} | crafts {}% | raw {}% | leaving {}/s",
            name,
            ffw(100.0 * r.target, 3, 0),
            r.ok,
            r.dead,
            r.n,
            ffw(100.0 * r.crafts, 3, 0),
            ffw(100.0 * r.raw, 3, 0),
            ffw(r.leak, 4, 0)
        )?;
        if opt.get("quiet") != "1" {
            let flow = model.flow[model.ti];
            let byhour: Vec<String> = r.hist.iter().map(|&h| ff(div(100.0 * h, flow * 3600.0), 0)).collect();
            writeln!(out, "   target by hour: {}", byhour.join(" "))?;
        }
    } else {
        let n = rs.len();
        let mut dead: Vec<usize> = rs.iter().map(|r| r.dead).collect();
        dead.sort();
        let mut raw: Vec<f64> = rs.iter().map(|r| r.raw).collect();
        raw.sort_by(|a, b| a.partial_cmp(b).unwrap());
        writeln!(
            out,
            "{:<64} target over {} runs: min {}%, median {}%, max {}%; runs at 95% or more: {}; dead machines, median {}; raw {}%",
            name,
            runs,
            ffw(100.0 * t[0], 3, 0),
            ffw(100.0 * t[t.len() / 2], 3, 0),
            ffw(100.0 * t[t.len() - 1], 3, 0),
            t.iter().filter(|&&v| v >= 0.95).count(),
            dead[n / 2],
            ffw(100.0 * raw[n / 2], 3, 0)
        )?;
    }
    Ok(rs)
}

impl<'a> Model<'a> {
    fn new(plan: &'a Plan, target: &str, opt: &'a Opts) -> Result<Model<'a>> {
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
        let mut srcrate = vec![0.0; ni];
        for t in tt {
            let i = ix[t.item.as_str()];
            if t.role == "CONSUMER" && t.machine.is_some() && is_raw[i] {
                rawflow[i] += t.rate;
            }
            if t.role == "SOURCE" && !is_raw[i] {
                srcrate[i] += t.rate;
            }
        }
        let ti =
            *ix.get(target).ok_or_else(|| anyhow!("the target {} is not an item of the plan", repr_str(target)))?;
        used[ti] = true;
        let pc: Vec<f64> = mm.iter().map(|m| m.crafts).collect();
        let mut ratio = vec![1.0; nm];
        let mut exempt: HashSet<usize> = HashSet::new();
        if !opt.get("caps").is_empty() {
            let cf = read_json(opt.get("caps"))?;
            let r = cf.get("ratio").and_then(|v| v.as_array()).ok_or_else(|| anyhow!("caps file: no ratio list"))?;
            let mut rr = Vec::new();
            for v in r {
                rr.push(crate::plan::num(v, "caps ratio")? * opt.float("scale")?);
            }
            ratio = rr;
            let ex = cf.get("exempt").and_then(|v| v.as_array()).ok_or_else(|| anyhow!("caps file: no exempt list"))?;
            for v in ex {
                if let Some(&i) = v.as_str().and_then(|s| ix.get(s)) {
                    exempt.insert(i);
                }
            }
        }
        let capf = opt.float("cap")?;
        // (a plan the planner solved with a margin names its own carriers)
        for r in &plan.rings {
            if let Some(&i) = ix.get(r.as_str()) {
                exempt.insert(i);
            }
        }
        let om = opt.get("outlets");
        let mut outrate = vec![0.0; ni];
        let mut has_out: Vec<bool> = if om == "check" {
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
                "none" => vec![false; ni],
                _ if ni == 0 => vec![],
                _ => bail!("outlets={}: it is all, check, plan or none", om),
            }
        };
        for &i in &exempt {
            has_out[i] = false;
        }
        let dt = opt.float("dt")?;
        if !(dt > 0.0 && dt <= 3600.0) {
            bail!("dt={dt}: a step is more than 0 and at most an hour");
        }
        let buf = opt.float("buf")?;
        if ratio.len() < nm {
            bail!("the caps file has {} rates for {} machines", ratio.len(), nm);
        }
        // the rate each machine is meant to run at
        let c0: Vec<f64> = (0..nm).map(|m| pc[m] * ratio[m]).collect();
        let mut cflow = vec![0.0; ni];
        for m in 0..nm {
            for &(i, a) in &ing[m] {
                cflow[i] += a * c0[m];
            }
        }
        let mut big = vec![0.0; ni];
        for m in 0..nm {
            for &(i, a) in ing[m].iter().chain(pro[m].iter()) {
                big[i] = pmax(big[i], a);
            }
        }
        let mut seeds: HashSet<usize> = HashSet::new();
        for s in &plan.seeds {
            if let Some(&i) = ix.get(s.as_str()) {
                seeds.insert(i);
            }
        }
        for q in &plan.ports {
            if q.priming {
                if let Some(&i) = ix.get(q.item.as_str()) {
                    seeds.insert(i);
                }
            }
        }
        for m in 0..nm {
            for &(i, _) in &ing[m] {
                if get(&pro[m], i).is_some() {
                    seeds.insert(i);
                }
            }
        }
        seeds.extend(exempt.iter().copied());
        let sb = opt.float("seedbuf")?;
        let bigk = opt.float("bigk")?;
        let mut capv: Vec<f64> = (0..ni)
            .map(|i| {
                let secs = if sb > 0.0 && seeds.contains(&i) { sb } else { buf };
                pmax(pmax(secs * pmax(pmax(cflow[i], flow[i]), rawflow[i]), bigk * big[i]), 1.0)
            })
            .collect();
        let mut isfluid = vec![false; ni];
        for t in tt {
            if t.fluid {
                isfluid[ix[t.item.as_str()]] = true;
            }
        }
        let reqmin = opt.float("reqmin")?;
        let needfirst = opt.get("needfirst") == "1";
        let reqst: Vec<Vec<f64>> = (0..nm)
            .map(|m| {
                ing[m]
                    .iter()
                    .map(|&(i, a)| if reqmin > 0.0 && !isfluid[i] { pmax(reqmin, 600.0 * a * c0[m]) } else { 0.0 })
                    .collect()
            })
            .collect();
        let mut bigmake = vec![0.0; ni];
        for m in 0..nm {
            for &(i, a) in &pro[m] {
                bigmake[i] = pmax(bigmake[i], a);
            }
        }
        if !opt.get("fluidk").is_empty() {
            let fluidk = opt.float("fluidk")?;
            for i in 0..ni {
                // (never less than two of its makers' biggest batch: their own output boxes)
                if isfluid[i] && !exempt.contains(&i) {
                    capv[i] = pmax(
                        pmax(pmax(60.0 * pmax(pmax(cflow[i], flow[i]), rawflow[i]), fluidk * big[i]), 2.0 * bigmake[i]),
                        1.0,
                    );
                }
            }
        }
        let ringroom = opt.float("ringroom")?;
        let seedlvl = capv.clone();
        for &i in &exempt {
            capv[i] *= ringroom;
        }
        let mut mk: Vec<Vec<usize>> = vec![Vec::new(); ni];
        let mut us: Vec<Vec<usize>> = vec![Vec::new(); ni];
        for m in 0..nm {
            if c0[m] <= 0.0 {
                continue;
            }
            for &(j, _) in &pro[m] {
                mk[j].push(m);
            }
            for &(i, _) in &ing[m] {
                us[i].push(m);
            }
        }
        let wantl: Vec<Vec<(usize, f64)>> =
            pro.iter().map(|d| d.iter().filter(|e| used[e.0]).copied().collect()).collect();
        let stock = opt.get("rule") == "stock";
        let rawf = opt.float("raw")?;
        let sinkf = opt.float("sink")?;
        let seedkeep = matches!(opt.get("seedkeep"), "1" | "warm");
        let seedwarm = opt.get("seedkeep") == "warm";
        let steps = int_of(opt.float("hours")? * 3600.0 / dt)?;
        let warm = (steps * 3).div_euclid(4);
        let ringseed = opt.float("ringseed")?;
        let fill: Vec<&str> = opt.get("fill").split(':').collect();
        let [fk, fh] = fill[..] else {
            bail!("fill={} is not K:H", opt.get("fill"));
        };
        let fillk = parse_float(fk)?;
        let fillh = parse_float(fh)?;
        let fills = int_of(fillh * 3600.0 / dt)?;
        let boostk = opt.float("boost")?;
        let lowlvl: Vec<f64> = (0..ni).map(|i| boostk * big[i]).collect();
        let bucket = opt.float("bucket")?;
        let bsecs = opt.float("bsecs")?;
        let prog0 = if matches!(opt.get("prog0"), "auto" | "users") { 1.0 } else { opt.float("prog0")? };
        let prog0f = opt.float("prog0f")?;
        let nz = opt.float("noise")?;
        let lo = opt.float("lo")?;
        let units = opt.get("units") == "1";
        let tankk = opt.float("tank")?;
        Ok(Model {
            opt,
            plan,
            items,
            ni,
            nm,
            ing,
            pro,
            flow,
            is_raw,
            rawflow,
            srcrate,
            ti,
            pc,
            ratio,
            exempt,
            capf,
            has_out,
            outrate,
            dt,
            c0,
            seeds,
            capv,
            seedlvl,
            ringroom,
            reqst,
            needfirst,
            mk,
            us,
            wantl,
            stock,
            rawf,
            sinkf,
            seedkeep,
            seedwarm,
            steps,
            warm,
            ringseed,
            fillk,
            fills,
            boostk,
            lowlvl,
            bucket,
            bsecs,
            prog0,
            prog0f,
            nz,
            lo,
            units,
            tankk,
        })
    }

    fn run(&self, seed: i128, verbose: bool, out: &mut dyn Write) -> Result<RunResult> {
        let (ni, nm, dt) = (self.ni, self.nm, self.dt);
        let opt = self.opt;
        let mm = &self.plan.machines;
        let (ing, pro, c0, pc) = (&self.ing, &self.pro, &self.c0, &self.pc);
        let (capv, has_out, mk, us) = (&self.capv, &self.has_out, &self.mk, &self.us);
        let caps = !opt.get("caps").is_empty();
        let mut rng = PyRandom::new(seed);
        let capm: Vec<f64> = (0..nm)
            .map(|m| {
                let base = if !caps {
                    if self.capf > 0.0 {
                        self.capf
                    } else {
                        0.0
                    }
                } else {
                    self.ratio[m]
                };
                let a = rng.uniform(-self.nz, self.nz);
                let b = rng.uniform(0.0, self.lo);
                base * (1.0 + a) * (1.0 - b)
            })
            .collect();
        let mut lim: Vec<f64> = (0..nm)
            .map(|m| if self.capf > 0.0 || caps { capm[m] * pc[m] } else { pmax(mm[m].max_crafts, pc[m]) })
            .collect();
        if opt.get("built") == "1" {
            // the machines as they stand in a layout built for the plain plan: none faster than its top speed
            lim = (0..nm).map(|m| pmin(lim[m], mm[m].max_crafts)).collect();
        }
        if opt.get("meter") == "outlet" {
            // only machines that an overflow keeps from ever standing full are metered; the rest run until their pools
            // are full
            for m in 0..nm {
                if c0[m] > 0.0 && !pro[m].iter().any(|e| has_out[e.0]) {
                    lim[m] = pmax(mm[m].max_crafts, lim[m]);
                }
            }
        }
        // per item, its users in the order they are served, each with the place of the item among its ingredients
        let share = opt.get("share");
        let mut order: Vec<Vec<(usize, usize)>> = Vec::with_capacity(ni);
        for i in 0..ni {
            let mut u: Vec<usize> = us[i].clone();
            let amount = |m: usize| get(&ing[m], i).unwrap();
            match share {
                "order" => rng.shuffle(&mut u),
                "small" => u.sort_by(|&a, &b| (amount(a) * c0[a]).partial_cmp(&(amount(b) * c0[b])).unwrap()),
                "large" => u.sort_by(|&a, &b| (-amount(a) * c0[a]).partial_cmp(&(-amount(b) * c0[b])).unwrap()),
                _ => {}
            }
            order.push(u.into_iter().map(|m| (m, ing[m].iter().position(|e| e.0 == i).unwrap())).collect());
        }
        let prop = share == "prop";
        let mut pool = vec![0.0; ni];
        // (carriers that only go round start low: a ring whose whole stock fits one pool cannot lock up)
        for &i in &self.seeds {
            pool[i] = capv[i] * (if self.exempt.contains(&i) { div(self.ringseed, self.ringroom) } else { 0.5 });
        }
        let mut book = Ledger::new(ni);
        book.start = pool.clone();
        let (mut lowest, mut highest) = (0.0f64, 0.0f64);
        let mut down: HashSet<usize> = HashSet::new();
        let (mut o0, mut o1) = (-1i64, -1i64);
        if !opt.get("outage").is_empty() {
            let parts: Vec<&str> = opt.get("outage").split(':').collect();
            let [f, a, b] = parts[..] else {
                bail!("outage={} is not F:T0:T1", opt.get("outage"));
            };
            o0 = int_of(parse_float(a)? * 3600.0 / dt)?;
            o1 = int_of(parse_float(b)? * 3600.0 / dt)?;
            // (a share of the machines that run: sim2.py took it of all machines, more than there are to stop when
            // some are planned at zero)
            let population: Vec<usize> = (0..nm).filter(|&m| c0[m] > 0.0).collect();
            let share = parse_float(f)?;
            if !(0.0..=1.0).contains(&share) {
                bail!("outage={}: the share of machines is from 0 to 1", opt.get("outage"));
            }
            let k = int_of(share * population.len() as f64)?;
            down = rng.sample(&population, k as usize)?.into_iter().collect();
        }
        let mut donem = vec![0.0; nm];
        let mut leak = 0.0;
        let mut rawin = 0.0;
        let mut sci = 0.0;
        let mut hist: Vec<f64> = Vec::new();
        let mut bprog = vec![0.0; nm];
        let mut boosted = vec![false; nm];
        let full: Vec<f64> = (0..nm).map(|m| pmax(mm[m].max_crafts, lim[m])).collect();
        let mut prog = vec![self.prog0; nm];
        if matches!(opt.get("prog0"), "auto" | "users") {
            // each meter starts with enough crafts in hand to give every user of its products one craft's worth
            let every = opt.get("prog0") == "users";
            for m in (0..nm).filter(|&k| c0[k] > 0.0) {
                let mut need = self.prog0f;
                for &(j, p) in &pro[m] {
                    if every {
                        let s = fsum(us[j].iter().map(|&u| get(&ing[u], j).unwrap()));
                        need = pmax(need, div(self.prog0f * s, p));
                    } else {
                        for &u in &us[j] {
                            need = pmax(need, div(self.prog0f * get(&ing[u], j).unwrap(), p));
                        }
                    }
                }
                prog[m] = int_float(need + 0.999);
            }
        }
        let lagn = int_of(div(opt.float("lag")?, dt))?.max(0) as usize;
        let mut lagq: Vec<Vec<f64>> = vec![vec![0.0; ni]; lagn];
        let mut x = vec![0.0; nm];
        let mut want = vec![0.0; nm];
        let tr2 = verbose && opt.get("trace") == "2";
        let mut win = vec![0.0; nm];
        let mut was = vec![false; nm];
        let mut fell: Vec<(usize, f64, Vec<String>)> = Vec::new();
        let mut fellset: HashSet<usize> = HashSet::new();
        let active: Vec<usize> = (0..nm).filter(|&m| c0[m] > 0.0).collect();
        let mut mach_order = active.clone();
        rng.shuffle(&mut mach_order);
        // per machine, per ingredient (in ing's order): what it holds
        let mut have: Vec<Vec<f64>> = ing.iter().map(|d| vec![0.0; d.len()]).collect();
        let mut leaki = vec![0.0; ni];
        let hour = int_of(div(3600.0, dt))?;
        if hour == 0 {
            bail!("dt is over an hour");
        }
        let (stock, units, tankk) = (self.stock, self.units, self.tankk);
        for s in 0..self.steps {
            for i in 0..ni {
                if self.is_raw[i] {
                    let add = if self.rawf > 0.0 {
                        pmin(self.rawf * self.rawflow[i] * dt, capv[i] - pool[i])
                    } else {
                        capv[i] - pool[i]
                    };
                    pool[i] += add;
                    book.added[i] += add;
                    if s >= self.warm {
                        rawin += add;
                    }
                }
                if self.srcrate[i] > 0.0 {
                    let add = if self.rawf > 0.0 {
                        pmin(self.rawf * self.srcrate[i] * dt, capv[i] - pool[i])
                    } else {
                        capv[i] - pool[i]
                    };
                    pool[i] += add;
                    book.added[i] += add;
                }
                if self.outrate[i] > 0.0 {
                    let gone = pmin(pool[i], self.outrate[i] * dt);
                    pool[i] -= gone;
                    book.removed[i] += gone;
                }
            }
            if self.seedkeep && !(self.seedwarm && s >= self.warm) {
                for &i in &self.seeds {
                    if pool[i] < 0.1 * self.seedlvl[i] {
                        book.added[i] += 0.1 * self.seedlvl[i] - pool[i];
                        pool[i] = 0.1 * self.seedlvl[i];
                    }
                }
            }
            let ti = self.ti;
            let take = if self.sinkf > 0.0 { pmin(pool[ti], self.sinkf * self.flow[ti] * dt) } else { pool[ti] };
            pool[ti] -= take;
            book.removed[ti] += take;
            if s >= self.warm {
                sci += take;
            }
            if s % hour == 0 {
                hist.push(0.0);
            }
            *hist.last_mut().unwrap() += take;
            let out_now = o0 <= s && s < o1;
            // what each machine would make if it had everything
            for &m in &active {
                if out_now && down.contains(&m) {
                    x[m] = 0.0;
                    want[m] = 0.0;
                    continue;
                }
                let mut v = (if s < self.fills { pmin(lim[m] * self.fillk, full[m]) } else { lim[m] }) * dt;
                let mut fast = false;
                if self.boostk > 0.0 {
                    for &(j, _) in &self.wantl[m] {
                        if pool[j] < self.lowlvl[j] {
                            fast = true;
                            break;
                        }
                    }
                    if fast {
                        v = full[m] * dt;
                    }
                }
                if stock {
                    let mut room = 0.0;
                    for &(j, p) in &self.wantl[m] {
                        let r = div(capv[j] - pool[j], p);
                        if r > room {
                            room = r;
                        }
                    }
                    if room < v {
                        v = room;
                    }
                }
                for &(j, p) in &pro[m] {
                    if !has_out[j] && !stock {
                        let r = div(capv[j] - pool[j], p);
                        if r < v {
                            v = r;
                        }
                    }
                }
                if units && fast {
                    // (boosted: whole crafts at the machine's own speed, outside the meter)
                    bprog[m] = pmin(bprog[m] + full[m] * dt, 1.0 + full[m] * dt);
                    v = if v > 0.0 { int_float(bprog[m] + 1e-9) } else { 0.0 };
                } else if units {
                    // whole crafts only: the meter's bucket fills at the machine's rate and holds two crafts at most
                    let rate_now = div(v, dt);
                    prog[m] = pmin(
                        prog[m] + rate_now * dt,
                        pmax(prog[m], self.bucket + self.bsecs * rate_now + rate_now * dt),
                    );
                    v = if v >= 1e-12 { pmin(if v > 0.0 { v } else { 0.0 }, 1e18) } else { 0.0 };
                    v = if v > 0.0 { int_float(prog[m] + 1e-9) } else { 0.0 };
                }
                x[m] = if v > 0.0 { v } else { 0.0 };
                want[m] = x[m];
                boosted[m] = fast;
            }
            if tankk > 0.0 {
                // every machine fills its own stock of each input first, whoever comes first in the item's order
                // taking all there is; then crafts from what it holds
                for i in 0..ni {
                    let u = &order[i];
                    let mut left = pool[i];
                    if u.is_empty() || left <= 0.0 {
                        continue;
                    }
                    if self.needfirst {
                        for &(m, k) in u {
                            let mut w = (1.0 + lim[m] * dt) * ing[m][k].1 - have[m][k];
                            if w <= 0.0 {
                                continue;
                            }
                            if w > left {
                                w = left;
                            }
                            have[m][k] += w;
                            left -= w;
                            if left <= 0.0 {
                                break;
                            }
                        }
                        if left <= 0.0 {
                            pool[i] = 0.0;
                            continue;
                        }
                    }
                    for &(m, k) in u {
                        // (its stock also covers what it crafts in one step: a fast machine is fed all the time)
                        let mut w = (tankk + lim[m] * dt) * ing[m][k].1 + self.reqst[m][k] - have[m][k];
                        if w <= 0.0 {
                            continue;
                        }
                        if w > left {
                            w = left;
                        }
                        have[m][k] += w;
                        left -= w;
                        if left <= 0.0 {
                            break;
                        }
                    }
                    pool[i] = left;
                }
                for &m in &active {
                    let mut v = x[m];
                    if v <= 0.0 {
                        continue;
                    }
                    let h = &mut have[m];
                    for (k, &(_, a)) in ing[m].iter().enumerate() {
                        let r = div(h[k], a);
                        if r < v {
                            v = r;
                        }
                    }
                    if units {
                        v = int_float(v + 1e-9);
                    }
                    x[m] = v;
                    if v > 0.0 {
                        for (k, &(i, a)) in ing[m].iter().enumerate() {
                            h[k] -= a * v;
                            book.used[i] += a * v;
                        }
                    }
                }
            }
            // share out what is short, twice (the second time with what the first freed)
            for _ in 0..(if tankk > 0.0 { 0 } else { 2 }) {
                for i in 0..ni {
                    let u = &order[i];
                    if u.is_empty() {
                        continue;
                    }
                    let mut need = 0.0;
                    for &(m, k) in u {
                        need += ing[m][k].1 * x[m];
                    }
                    if need <= pool[i] + 1e-12 {
                        continue;
                    }
                    if prop {
                        let f = if need > 0.0 { div(pool[i], need) } else { 0.0 };
                        for &(m, _) in u {
                            x[m] *= f;
                        }
                    } else {
                        let mut left = pool[i];
                        for &(m, k) in u {
                            let a = ing[m][k].1;
                            let n = a * x[m];
                            if n > left {
                                x[m] = if left > 0.0 { div(left, a) } else { 0.0 };
                                left = 0.0;
                            } else {
                                left -= n;
                            }
                        }
                    }
                }
            }
            if units {
                for &m in &active {
                    x[m] = int_float(x[m] + 1e-9);
                }
            }
            // take; then whoever was cut back picks up what the sharing left unused
            if tankk <= 0.0 {
                for &m in &active {
                    let v = x[m];
                    if v <= 0.0 {
                        continue;
                    }
                    for &(i, a) in &ing[m] {
                        pool[i] -= a * v;
                        book.used[i] += a * v;
                        if pool[i] < 0.0 {
                            // (rounding only: the sharing gave out no more than the pool held)
                            lowest = lowest.min(pool[i] / capv[i]);
                            book.added[i] -= pool[i];
                            pool[i] = 0.0;
                        }
                    }
                }
                for &m in &mach_order {
                    let mut more = want[m] - x[m];
                    if more <= 1e-12 {
                        continue;
                    }
                    for &(i, a) in &ing[m] {
                        let r = div(pool[i], a);
                        if r < more {
                            more = r;
                        }
                    }
                    if units {
                        more = int_float(more + 1e-9);
                    }
                    if more <= 1e-12 {
                        continue;
                    }
                    for &(i, a) in &ing[m] {
                        pool[i] -= a * more;
                        book.used[i] += a * more;
                        lowest = lowest.min(pool[i] / capv[i]);
                    }
                    x[m] += more;
                }
            }
            if lagn > 0 {
                let late = &mut lagq[(s as usize) % lagn];
                for j in 0..ni {
                    if late[j] != 0.0 {
                        pool[j] += late[j];
                        late[j] = 0.0;
                    }
                }
            }
            for &m in &active {
                let v = x[m];
                if units && v > 0.0 {
                    if boosted[m] {
                        bprog[m] -= v;
                    } else {
                        prog[m] -= v;
                    }
                }
                if tr2 {
                    win[m] += v;
                    if s % 120 == 119 {
                        let r = div(win[m], 120.0 * dt * c0[m]);
                        win[m] = 0.0;
                        if r >= 0.9 {
                            was[m] = true;
                        } else if r < 0.5 && was[m] && !fellset.contains(&m) {
                            let short: Vec<String> = ing[m]
                                .iter()
                                .enumerate()
                                .filter(
                                    |&(k, &(i, a))| {
                                        if tankk > 0.0 {
                                            have[m][k] < a
                                        } else {
                                            pool[i] < a * lim[m] * dt
                                        }
                                    },
                                )
                                .map(|(_, &(i, _))| self.items[i].clone())
                                .collect();
                            fellset.insert(m);
                            fell.push((m, s as f64 * dt / 3600.0, short));
                        }
                    }
                }
                if v <= 0.0 {
                    continue;
                }
                if lagn > 0 {
                    let late = &mut lagq[(s as usize) % lagn];
                    for &(j, p) in &pro[m] {
                        late[j] += p * v;
                        book.made[j] += p * v;
                    }
                } else {
                    for &(j, p) in &pro[m] {
                        pool[j] += p * v;
                        book.made[j] += p * v;
                    }
                }
                if s >= self.warm {
                    donem[m] += v;
                }
            }
            for i in 0..ni {
                if pool[i] > capv[i] {
                    if s >= self.warm {
                        leak += pool[i] - capv[i];
                        leaki[i] += pool[i] - capv[i];
                    }
                    book.removed[i] += pool[i] - capv[i];
                    pool[i] = capv[i];
                }
                highest = highest.max(pool[i] / capv[i]);
            }
        }
        // at the end: in the pools, on the way (lag) and in the machines' own stocks (tank)
        book.end = pool.clone();
        for late in &lagq {
            for (e, &v) in book.end.iter_mut().zip(late) {
                *e += v;
            }
        }
        for m in 0..nm {
            for (k, &(i, _)) in ing[m].iter().enumerate() {
                book.end[i] += have[m][k];
            }
        }
        let lacks = |m: usize| -> Vec<usize> {
            ing[m]
                .iter()
                .enumerate()
                .filter(|&(k, &(i, a))| {
                    let h = if tankk > 0.0 { have[m][k] } else { pool[i] };
                    h < a * (if units { 1.0 } else { lim[m] * dt }) - 1e-12
                })
                .map(|(_, e)| e.0)
                .collect()
        };
        let names = |v: Vec<usize>| -> Vec<String> { v.into_iter().map(|i| self.items[i].clone()).collect() };
        let lacking: Vec<Vec<String>> = (0..nm).map(|m| if c0[m] > 0.0 { names(lacks(m)) } else { vec![] }).collect();
        let blocked: Vec<Vec<String>> = (0..nm)
            .map(|m| {
                let b =
                    pro[m].iter().filter(|&&(j, _)| !has_out[j] && pool[j] >= capv[j] - 1e-9).map(|e| e.0).collect();
                if c0[m] > 0.0 {
                    names(b)
                } else {
                    vec![]
                }
            })
            .collect();
        let span = (self.steps - self.warm) as f64 * dt;
        let rel: Vec<f64> = active.iter().map(|&m| div(div(donem[m], span), c0[m])).collect();
        let res = RunResult {
            target: div(div(sci, span), self.flow[self.ti]),
            ok: rel.iter().filter(|&&r| r >= 0.9).count(),
            dead: rel.iter().filter(|&&r| r < 0.1).count(),
            n: active.len(),
            crafts: div(div(fsum(donem.iter().copied()), span), fsum(pc.iter().copied())),
            raw: div(div(rawin, span), pmax(1e-9, fsum(self.rawflow.iter().copied()))),
            leak: div(leak, span),
            hist,
            rel: (0..nm).map(|m| if c0[m] > 0.0 { div(div(donem[m], span), c0[m]) } else { 1.0 }).collect(),
            lacking,
            blocked,
            ledger: book,
            lowest,
            highest,
        };
        let items = &self.items;
        if tr2 {
            writeln!(
                out,
                "   first machines to fall under half their rate after running at it (hour, what they were short of):"
            )?;
            let mut f = fell.clone();
            f.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap());
            for (m, h, short) in f.iter().take(22) {
                let s = if short.is_empty() { "-".to_string() } else { short.join(", ") };
                writeln!(out, "     {} h  {:<40} short of {}", ff(*h, 2), mm[*m].recipe, s)?;
            }
        }
        if verbose && opt.get("trace") == "3" {
            // where the items go that machines far behind wait for: made, used and lost while measured, against the
            // plan
            let relm: HashMap<usize, f64> = active.iter().map(|&m| (m, div(div(donem[m], span), c0[m]))).collect();
            let mut short: Vec<(usize, usize)> = Vec::new();
            let mut shortix: HashMap<usize, usize> = HashMap::new();
            for &m in &active {
                if relm[&m] < 0.5 {
                    for (k, &(i, a)) in ing[m].iter().enumerate() {
                        let h = if tankk > 0.0 { have[m][k] } else { pool[i] };
                        if h < a {
                            let e = *shortix.entry(i).or_insert_with(|| {
                                short.push((i, 0));
                                short.len() - 1
                            });
                            short[e].1 += 1;
                        }
                    }
                }
            }
            writeln!(
                out,
                "   {} machines under half their rate; the items they hold less than a craft of:",
                active.iter().filter(|m| relm[m] < 0.5).count()
            )?;
            struct Row {
                slowest: f64,
                item: String,
                n: usize,
                made: f64,
                used: f64,
                lost: f64,
                held: f64,
                pool: f64,
                makers: usize,
                users: usize,
                raw: bool,
            }
            let mut rows: Vec<Row> = Vec::new();
            for &(i, n) in &short {
                let made = fsum(mk[i].iter().map(|&m| donem[m] * get(&pro[m], i).unwrap()));
                let used = fsum(us[i].iter().map(|&m| donem[m] * get(&ing[m], i).unwrap()));
                let pl = fsum(mk[i].iter().map(|&m| c0[m] * get(&pro[m], i).unwrap())) * span;
                let plu = fsum(us[i].iter().map(|&m| c0[m] * get(&ing[m], i).unwrap())) * span;
                let held = if tankk > 0.0 {
                    fsum(us[i].iter().map(|&m| have[m][ing[m].iter().position(|e| e.0 == i).unwrap()]))
                } else {
                    0.0
                };
                let mrel: Vec<f64> = mk[i].iter().map(|m| relm[m]).collect();
                let slowest = if mrel.is_empty() { -1.0 } else { mrel.iter().copied().fold(mrel[0], pmin) };
                rows.push(Row {
                    slowest,
                    item: items[i].clone(),
                    n,
                    made: if pl != 0.0 { div(made, pl) } else { 0.0 },
                    used: if plu != 0.0 { div(used, plu) } else { 0.0 },
                    lost: if pl != 0.0 { div(leaki[i], pl) } else { 0.0 },
                    held,
                    pool: pool[i],
                    makers: mk[i].len(),
                    users: us[i].len(),
                    raw: self.is_raw[i],
                });
            }
            rows.sort_by(|a, b| (-a.slowest).partial_cmp(&-b.slowest).unwrap());
            for r in rows.iter().take(24) {
                let name: String = r.item.chars().take(28).collect();
                writeln!(
                    out,
                    "     {:<28} {:>2} wait; makers {} (slowest at {}%), made {}% of plan, used {}%, lost {}%; users {} hold {}, pool {}{}",
                    name,
                    r.n,
                    r.makers,
                    ffw(100.0 * r.slowest, 3, 0),
                    ffw(100.0 * r.made, 3, 0),
                    ffw(100.0 * r.used, 3, 0),
                    ffw(100.0 * r.lost, 3, 0),
                    r.users,
                    ff(r.held, 0),
                    ff(r.pool, 0),
                    if r.raw { " RAW" } else { "" }
                )?;
            }
        }
        if verbose && opt.get("trace") == "1" {
            // from the target up: a machine lacking a craft's worth of something waits for its makers; where that
            // ends
            let mut seen: HashSet<usize> = HashSet::new();
            let mut stack: Vec<usize> = mk[self.ti].clone();
            let mut info: Vec<(usize, String)> = Vec::new();
            while let Some(m) = stack.pop() {
                if !seen.insert(m) {
                    continue;
                }
                let lack = lacks(m);
                if !lack.is_empty() {
                    for &i in &lack {
                        stack.extend(mk[i].iter().copied());
                    }
                } else {
                    info.push((
                        m,
                        format!(
                            "made {}% of its rate, bucket {} crafts, rate {}/s",
                            ff(div(div(100.0 * donem[m], span), c0[m]), 0),
                            ff(prog[m], 2),
                            ff(lim[m], 5)
                        ),
                    ));
                }
            }
            writeln!(
                out,
                "   waits from the target: {} machines; they end at {} machines that lack nothing:",
                seen.len(),
                info.len()
            )?;
            let mut si = info.clone();
            si.sort_by(|a, b| div(donem[a.0], c0[a.0]).partial_cmp(&div(donem[b.0], c0[b.0])).unwrap());
            for (m, t) in si.iter().take(16) {
                let makes: String = pro[*m]
                    .iter()
                    .map(|e| items[e.0].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
                    .chars()
                    .take(60)
                    .collect();
                writeln!(out, "      {:<36} {}; makes {}", mm[*m].recipe, t, makes)?;
            }
            let relm: HashMap<usize, f64> = active.iter().map(|&m| (m, div(div(donem[m], span), c0[m]))).collect();
            let mut low: Vec<(f64, &str)> = active.iter().map(|&m| (relm[&m], mm[m].recipe.as_str())).collect();
            low.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then_with(|| a.1.cmp(b.1)));
            low.truncate(12);
            writeln!(
                out,
                "   furthest behind: {}",
                low.iter().map(|(v, r)| format!("{} {}%", r, ff(100.0 * v, 0))).collect::<Vec<_>>().join(", ")
            )?;
            let mut ex: Vec<(f64, &str, usize, usize)> = (0..ni)
                .filter(|&i| !has_out[i] && !mk[i].is_empty())
                .map(|i| (div(pool[i], capv[i]), items[i].as_str(), mk[i].len(), us[i].len()))
                .collect();
            ex.sort_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap()
                    .then_with(|| a.1.cmp(b.1))
                    .then_with(|| a.2.cmp(&b.2))
                    .then_with(|| a.3.cmp(&b.3))
            });
            writeln!(
                out,
                "   pools that cannot overflow: {}",
                ex.iter()
                    .map(|(v, n, a, b)| format!("{} {}% ({} makers, {} users)", n, ff(100.0 * v, 0), a, b))
                    .collect::<Vec<_>>()
                    .join(", ")
            )?;
            let blocked: Vec<&str> = active
                .iter()
                .filter(|&&m| pro[m].iter().any(|&(j, _)| !has_out[j] && pool[j] >= capv[j] - 1e-9))
                .map(|&m| mm[m].recipe.as_str())
                .collect();
            writeln!(
                out,
                "   machines blocked by a full one: {} {}",
                blocked.len(),
                blocked.iter().take(12).copied().collect::<Vec<_>>().join(", ")
            )?;
            let mut emp: Vec<(f64, &str)> = (0..ni)
                .filter(|&i| !us[i].is_empty() && !self.is_raw[i])
                .map(|i| (div(pool[i], capv[i]), items[i].as_str()))
                .collect();
            emp.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then_with(|| a.1.cmp(b.1)));
            emp.truncate(14);
            writeln!(
                out,
                "   emptiest pools: {}",
                emp.iter().map(|(v, n)| format!("{} {}%", n, ff(100.0 * v, 0))).collect::<Vec<_>>().join(", ")
            )?;
        }
        Ok(res)
    }
}
