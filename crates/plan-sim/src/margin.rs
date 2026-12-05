//! Port of tools/plan-sim/margin.py and margin.sh.
//!
//! Rates with a margin: for a plan's own recipes, the rates at which every item the factory uses is still in surplus
//! when every machine's rate is off by up to delta either way (makers slow, users fast), at the least machines and raw
//! input. `plan-sim margin plan.json target out_prefix delta [keep=1]` does what margin.sh did in one command: the
//! first stage (the least total shortfall; an item still short joins the carriers, up to eight rounds), then the
//! second (only the carriers may fall short, by no more; the least machines and raw input), solved with HiGHS, and
//! writes `<prefix>_<delta>.caps.json` (each machine's rate against its plan, for `sim2 caps=`). The programs and
//! their solutions are left beside it as margin.sh left them (`<prefix>_<delta>.json`, `.json.allowed.json`,
//! `.json.sol.json`, `.2.json`, `.2.json.sol.json`); `plan-sim lp-solve` solves such a file again.
//!
//! An item that cannot be in surplus (a carrier that only goes round: barrels, heat bricks) is found in the first stage
//! and allowed that shortfall in the second. keep=1: no recipe below its plan.

use crate::lp_file::{Con, Lp, LpSolution, Var};
use crate::plan::Plan;
use crate::py::{div, ff, fsum, int_of, parse_float, pmax, repr_str, Num, PyJson};
use anyhow::{anyhow, bail, Result};
use std::collections::{HashMap, HashSet};
use std::io::Write;

pub const USAGE: &str = "plan-sim margin plan.json target out_prefix delta [keep=1]";

/// The plan as the margin programs see it: per recipe its planned crafts, speed and net amounts per craft.
pub struct Margin {
    pub rec: Vec<String>,
    rix: HashMap<String, usize>,
    /// planned crafts per second of each recipe (in rec's order)
    x: Vec<f64>,
    /// a machine's top speed (crafts per second; the last machine of the recipe in the plan)
    speed: Vec<f64>,
    nmach: Vec<i64>,
    /// recipe -> item -> per craft, net of what it gives back itself (in the order the plan names them)
    net: Vec<Vec<(String, f64)>>,
    /// items the factory makes and uses (one row each)
    pub items: Vec<String>,
    raw: HashSet<String>,
    flow: HashMap<String, f64>,
    keep: bool,
    pub delta: f64,
    target: String,
    /// each machine's recipe (None: a machine that does not craft)
    machines: Vec<Option<usize>>,
}

/// The carriers found so far, with their shortfall (a dict in the order they were found).
pub type Allowed = Vec<(String, f64)>;

fn net_get(net: &[(String, f64)], i: &str) -> Option<f64> {
    net.iter().find(|e| e.0 == i).map(|e| e.1)
}

impl Margin {
    pub fn new(plan: &Plan, target: &str, delta: f64, keep: bool) -> Result<Margin> {
        let mm = &plan.machines;
        let mut rec: Vec<String> = mm
            .iter()
            .filter(|m| m.crafts > 0.0)
            .map(|m| m.recipe.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        rec.sort();
        let rix: HashMap<String, usize> = rec.iter().enumerate().map(|(k, r)| (r.clone(), k)).collect();
        let nr = rec.len();
        let mut x = vec![0.0; nr];
        let mut speed = vec![0.0; nr];
        let mut nmach = vec![0i64; nr];
        for m in mm {
            if m.crafts > 0.0 {
                let k = rix[&m.recipe];
                x[k] += m.crafts;
                speed[k] = pmax(m.max_crafts, 1e-9);
                nmach[k] += 1;
            }
        }
        let mut pro: Vec<Vec<(String, f64)>> = vec![Vec::new(); nr];
        let mut ing: Vec<Vec<(String, f64)>> = vec![Vec::new(); nr];
        let add = |d: &mut Vec<(String, f64)>, i: &str, v: f64| match d.iter_mut().find(|e| e.0 == i) {
            Some(e) => e.1 += v,
            None => d.push((i.to_string(), 0.0 + v)),
        };
        for t in &plan.terminals {
            let Some(m) = t.machine else { continue };
            if mm[m].crafts <= 0.0 {
                continue;
            }
            let r = rix[&mm[m].recipe];
            if t.role == "PRODUCER" {
                add(&mut pro[r], &t.item, t.rate);
            } else if t.role == "CONSUMER" {
                add(&mut ing[r], &t.item, t.rate);
            }
        }
        let mut net = Vec::with_capacity(nr);
        for r in 0..nr {
            let mut d: Vec<(String, f64)> = Vec::new();
            for (i, v) in &pro[r] {
                add(&mut d, i, div(*v, x[r]));
            }
            for (i, v) in &ing[r] {
                add(&mut d, i, -div(*v, x[r]));
            }
            // (d[i] -= y on a new key is 0 - y: the same as adding -y but for a zero, which the filter drops)
            net.push(d.into_iter().filter(|e| e.1.abs() > 1e-12).collect::<Vec<_>>());
        }
        let made: HashSet<&str> = net.iter().flatten().filter(|e| e.1 > 0.0).map(|e| e.0.as_str()).collect();
        let used: HashSet<&str> = net.iter().flatten().filter(|e| e.1 < 0.0).map(|e| e.0.as_str()).collect();
        // (not a 0/s priming port) also brought in from outside: as good as raw
        let brought: HashSet<&str> =
            plan.terminals.iter().filter(|t| t.role == "SOURCE" && t.rate > 1e-9).map(|t| t.item.as_str()).collect();
        let mut items: Vec<String> =
            made.intersection(&used).filter(|i| !brought.contains(*i)).map(|i| i.to_string()).collect();
        items.sort();
        let raw: HashSet<String> =
            used.iter().filter(|i| !made.contains(*i) || brought.contains(*i)).map(|i| i.to_string()).collect();
        let mut flow: HashMap<String, f64> = HashMap::new();
        for r in 0..nr {
            for (i, v) in &net[r] {
                if *v < 0.0 {
                    *flow.entry(i.clone()).or_insert(0.0) += -v * x[r];
                }
            }
        }
        let machines = mm.iter().map(|m| (m.crafts > 0.0).then(|| rix[&m.recipe])).collect();
        Ok(Margin {
            rec,
            rix,
            x,
            speed,
            nmach,
            net,
            items,
            raw,
            flow,
            keep,
            delta,
            target: target.to_string(),
            machines,
        })
    }

    /// Variables are rates against plan; rows are divided by the item's planned flow. Stage 1: the least total
    /// shortfall (which items cannot be in surplus). Stage 2: only those may fall short, by no more; the least machines
    /// and raw input. Also returns the items whose shortfall each slack variable after the recipes' stands for.
    pub fn write(&self, stage: u8, allowed: &Allowed) -> (Lp, Vec<String>) {
        let nr = self.rec.len();
        let delta = self.delta;
        let mut vars: Vec<Var> = (0..nr)
            .map(|r| Var {
                lb: Some(if self.keep { Num::F(1.0) } else { Num::I(0) }),
                ub: None,
                obj: if stage == 1 { 0.0 } else { div(self.x[r], self.speed[r]) },
            })
            .collect();
        if stage == 2 {
            for r in 0..nr {
                for (i, v) in &self.net[r] {
                    if *v < 0.0 && self.raw.contains(i) {
                        vars[r].obj += 0.01 * -v * self.x[r];
                    }
                }
            }
        }
        let mut cons = Vec::new();
        let mut slackof = Vec::new();
        for i in &self.items {
            let f = pmax(self.flow.get(i).copied().unwrap_or(0.0), 1e-12);
            // (An item that cannot be in surplus only goes round, cages and bricks: its ring runs at its slowest stage
            // and loses nothing, so in the second stage it is balanced at the rates as they are meant, without the
            // errors.)
            let ring = allowed.iter().any(|e| &e.0 == i);
            let mut terms: Vec<(usize, f64)> = (0..nr)
                .filter_map(|r| {
                    let v = net_get(&self.net[r], i)?;
                    let k = if ring {
                        1.0
                    } else if v > 0.0 {
                        1.0 - delta
                    } else {
                        1.0 + delta
                    };
                    Some((r, div(v * self.x[r], f) * k))
                })
                .collect();
            if stage == 1 && !ring {
                let s = vars.len();
                vars.push(Var { lb: Some(Num::I(0)), ub: None, obj: 1.0 });
                slackof.push(i.clone());
                terms.push((s, 1.0));
            }
            cons.push(Con { lb: Some(Num::I(0)), ub: if ring { Some(Num::I(0)) } else { None }, terms });
        }
        let tt = fsum((0..nr).map(|r| pmax(0.0, net_get(&self.net[r], &self.target).unwrap_or(0.0)) * self.x[r]));
        let terms = (0..nr)
            .filter_map(|r| {
                let v = net_get(&self.net[r], &self.target)?;
                (v > 0.0).then(|| (r, div(v * self.x[r], tt) * (1.0 - delta)))
            })
            .collect();
        cons.push(Con { lb: Some(Num::F(1.0)), ub: None, terms });
        (Lp { vars, cons, maximize: false }, slackof)
    }

    /// What collect did after a first-stage solve: the items still short (slack over 1e-6), with their shortfall.
    pub fn short_items(&self, slackof: &[String], sol: &LpSolution) -> Allowed {
        let nr = self.rec.len();
        slackof
            .iter()
            .enumerate()
            .filter(|&(k, _)| sol.x[nr + k] > 1e-6)
            .map(|(k, i)| (i.clone(), sol.x[nr + k]))
            .collect()
    }

    /// The line read printed, and the caps file (each machine's rate against its plan, the carriers, delta).
    pub fn read(&self, sol: &LpSolution, allowed: &Allowed) -> Result<(String, PyJson)> {
        let nr = self.rec.len();
        if nr == 0 {
            bail!("no recipe of the plan crafts anything");
        }
        let c: Vec<f64> = (0..nr).map(|r| sol.x[r] * self.x[r]).collect();
        let mut ratio: Vec<f64> = (0..nr).map(|r| div(c[r], self.x[r])).collect();
        ratio.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let q = |f: f64| -> Result<f64> { Ok(ratio[(ratio.len() - 1).min(int_of(f * ratio.len() as f64)? as usize)]) };
        let rawsum = |per: &[f64]| {
            fsum((0..nr).flat_map(|r| {
                self.net[r].iter().filter(|(i, v)| *v < 0.0 && self.raw.contains(i)).map(move |(_, v)| -v * per[r])
            }))
        };
        let rawp = rawsum(&self.x);
        let rawm = rawsum(&c);
        let mp: i64 = self.nmach.iter().sum();
        let mut mm = 0i64;
        for r in 0..nr {
            let a = if c[r] > 1e-12 { self.nmach[r] } else { 0 };
            let v = div(c[r] * (1.0 + self.delta), self.speed[r]) - 1e-9;
            if !v.is_finite() {
                bail!("cannot convert float {} to integer", crate::py::repr_f64(v));
            }
            mm += a.max(v.ceil() as i64);
        }
        let line = format!(
            "delta {}: {}; rates against plan: min {}, median {}, p90 {}, max {}; recipes off: {}; raw input {}x; machines {} -> {}; cannot be in surplus: {}",
            ff(self.delta, 2),
            sol.status,
            ff(ratio[0], 2),
            ff(q(0.5)?, 2),
            ff(q(0.9)?, 2),
            ff(ratio[nr - 1], 2),
            ratio.iter().filter(|&&v| v < 1e-9).count(),
            ff(div(rawm, rawp), 2),
            mp,
            mm,
            allowed.len()
        );
        let mut exempt: Vec<String> = allowed.iter().map(|e| e.0.clone()).collect();
        exempt.sort();
        let caps = PyJson::Dict(vec![
            (
                "ratio".into(),
                PyJson::List(
                    self.machines
                        .iter()
                        .map(|m| match m {
                            Some(r) => PyJson::Float(div(c[*r], self.x[*r])),
                            None => PyJson::Int(1),
                        })
                        .collect(),
                ),
            ),
            ("exempt".into(), PyJson::List(exempt.into_iter().map(PyJson::Str).collect())),
            ("delta".into(), PyJson::Float(self.delta)),
        ]);
        Ok((line, caps))
    }

    /// The line write2 printed (margin.sh cut it to 500 characters).
    pub fn carriers_line(&self, allowed: &Allowed) -> String {
        let mut names: Vec<&str> = allowed.iter().map(|e| e.0.as_str()).collect();
        names.sort();
        let line = format!(
            "delta {}: {} items only go round (balanced exactly, no overflow): {}",
            ff(self.delta, 2),
            allowed.len(),
            names.iter().take(24).copied().collect::<Vec<_>>().join(", ")
        );
        line.chars().take(500).collect()
    }

    /// Index of a recipe in the variables.
    pub fn recipe_index(&self, r: &str) -> Option<usize> {
        self.rix.get(r).copied()
    }
}

fn allowed_json(a: &Allowed) -> String {
    PyJson::Dict(a.iter().map(|(k, v)| (k.clone(), PyJson::Float(*v))).collect()).dump()
}

/// margin.sh's line for a solve that did not end OPTIMAL (`grep -v OPTIMAL`, then everything up to the last "lp/"
/// taken off).
fn status_line(sol: &LpSolution, path: &str) -> Option<String> {
    let line = sol.line(path);
    if line.contains("OPTIMAL") {
        return None;
    }
    Some(match line.rfind("lp/") {
        Some(k) => line[k + 3..].to_string(),
        None => line,
    })
}

/// What one whole margin run found: the rounds of the first stage, the carriers allowed to fall short, the second
/// stage with its program, the lines printed and the caps.
pub struct MarginRun {
    pub margin: Margin,
    /// per first-stage round: its objective and the items it found short
    pub rounds: Vec<(f64, Allowed)>,
    pub allowed: Allowed,
    pub stage2: LpSolution,
    pub lp2: Lp,
    pub lines: Vec<String>,
    pub caps: PyJson,
}

/// margin.sh: write1 (fresh), up to eight rounds of solve and collect, write2, solve, read. Writes the files margin.sh
/// left. `None` for out_prefix: nothing written.
pub fn margin_run(
    plan: &Plan,
    target: &str,
    delta_text: &str,
    out_prefix: Option<&str>,
    keep: bool,
) -> Result<MarginRun> {
    let delta = parse_float(delta_text)?;
    let m = Margin::new(plan, target, delta, keep)?;
    let lpf = out_prefix.map(|p| format!("{p}_{delta_text}.json"));
    let lp2f = out_prefix.map(|p| format!("{p}_{delta_text}.2.json"));
    let write = |path: &Option<String>, text: &str| -> Result<()> {
        if let Some(p) = path {
            std::fs::write(p, text)?;
        }
        Ok(())
    };
    let af = lpf.as_ref().map(|p| format!("{p}.allowed.json"));
    let sf = lpf.as_ref().map(|p| format!("{p}.sol.json"));
    let mut lines = Vec::new();
    let mut allowed: Allowed = Vec::new();
    write(&af, &allowed_json(&allowed))?;
    let (mut lp, mut slackof) = m.write(1, &allowed);
    write(&lpf, &lp.to_json())?;
    let mut rounds = Vec::new();
    for _ in 0..8 {
        let sol = lp.solve();
        write(&sf, &sol.to_json())?;
        if let Some(l) = status_line(&sol, lpf.as_deref().unwrap_or("margin.json")) {
            lines.push(l);
        }
        if sol.status != "OPTIMAL" {
            bail!("the first stage ended {}, not OPTIMAL", sol.status);
        }
        let new = m.short_items(&slackof, &sol);
        rounds.push((sol.objective, new.clone()));
        for (k, v) in &new {
            match allowed.iter_mut().find(|e| &e.0 == k) {
                Some(e) => e.1 = *v,
                None => allowed.push((k.clone(), *v)),
            }
        }
        write(&af, &allowed_json(&allowed))?;
        if new.is_empty() {
            break;
        }
        (lp, slackof) = m.write(1, &allowed);
        write(&lpf, &lp.to_json())?;
    }
    let (lp2, _) = m.write(2, &allowed);
    write(&lp2f, &lp2.to_json())?;
    lines.push(m.carriers_line(&allowed));
    let sol2 = lp2.solve();
    write(&lp2f.as_ref().map(|p| format!("{p}.sol.json")), &sol2.to_json())?;
    if let Some(l) = status_line(&sol2, lp2f.as_deref().unwrap_or("margin.2.json")) {
        lines.push(l);
    }
    let (line, caps) = m.read(&sol2, &allowed)?;
    lines.push(line);
    if let Some(p) = out_prefix {
        std::fs::write(format!("{p}_{delta_text}.caps.json"), caps.dump())?;
    }
    Ok(MarginRun { margin: m, rounds, allowed, stage2: sol2, lp2, lines, caps })
}

pub fn run(args: &[String], out: &mut dyn Write) -> Result<()> {
    if args.len() < 4 {
        bail!("usage: {USAGE}");
    }
    let plan = Plan::read(&args[0])?;
    let mut keep = false;
    for a in &args[4..] {
        let Some((k, v)) = a.split_once('=') else { continue };
        match k {
            "keep" => keep = v == "1",
            "fresh" => {}
            _ => bail!("unknown option {} (margin takes keep=1)", repr_str(k)),
        }
    }
    let r = margin_run(&plan, &args[1], &args[3], Some(&args[2]), keep).map_err(|e| anyhow!("{e:#}"))?;
    for l in &r.lines {
        writeln!(out, "{l}")?;
    }
    Ok(())
}
