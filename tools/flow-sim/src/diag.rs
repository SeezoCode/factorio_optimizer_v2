//! --diagnose: what holds a factory back, from the model's run. Hourly snapshots during the run (loop stocks,
//! machines blocked by a fluid's temperature) and a report at the end:
//!
//! - machines mostly not working: their status shares and what their flow combinator decided (mem.why counts);
//! - temperature: machines whose box holds enough of a fluid, too cold or too hot for the recipe, and the
//!   temperatures its makers put out;
//! - stranded items: belt queues no inserter picks from (items past their last user, a dead-end branch);
//! - blocked outputs: machines standing full, and what takes (or nothing takes) the product;
//! - loop stocks: carriers and catalysts in the whole factory (machines, belts, chests, hands) by hour;
//! - item balance: made, used, taken by ports, given by sources, relieved, seeded and handed in, there now.

use crate::cells::Cells;
use crate::sim::*;
use crate::world::*;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

#[derive(Default)]
pub struct Diag {
    /// (hour, item -> count in the factory) for the loop items.
    pub loop_stock: Vec<(f64, Vec<(Sig, i64)>)>,
    /// (machine, fluid) -> snapshots where it stood blocked by the fluid's temperature.
    pub temp_blocked: HashMap<(usize, Sig), (u32, f64, f64)>,
    pub loop_items: Vec<Sig>,
}

impl Diag {
    pub fn new(w: &World) -> Diag {
        // loop items: the seed carriers, and every item a recipe both takes and gives
        let mut li: Vec<Sig> = w.seed_carriers.clone();
        for r in w.recipes.iter() {
            for ing in r.ingredients.iter() {
                if !ing.fluid && r.products.iter().any(|p| p.sig == ing.sig) && !li.contains(&ing.sig) {
                    li.push(ing.sig);
                }
            }
        }
        Diag { loop_stock: vec![], temp_blocked: HashMap::new(), loop_items: li }
    }

    /// Everything of one item in the factory: machines (in, out), belts, chests, hands.
    fn total(w: &World, s: Sig) -> i64 {
        let mut n = 0;
        for m in w.machines.iter() {
            n += inv_get(&m.input, s) + inv_get(&m.output, s);
        }
        for p in w.belts.paths.iter() {
            n += p.items.iter().filter(|x| x.0 == s).count() as i64;
        }
        for c in w.containers.iter() {
            if !c.infinite {
                n += inv_get(&c.inv, s);
            }
        }
        for i in w.inserters.iter() {
            if let Some((h, k)) = i.hand {
                if h == s {
                    n += k;
                }
            }
        }
        n
    }

    pub fn snapshot(&mut self, w: &World, hour: f64) {
        let row: Vec<(Sig, i64)> = self.loop_items.iter().map(|&s| (s, Self::total(w, s))).collect();
        self.loop_stock.push((hour, row));
        // temperature: a machine short of a fluid it holds enough of, at the wrong temperature
        for (mi, m) in w.machines.iter().enumerate() {
            if m.status != Status::NoFluid {
                continue;
            }
            let r = match m.recipe {
                Some(r) => r,
                None => continue,
            };
            for ing in w.recipes[r].ingredients.iter().filter(|i| i.fluid) {
                let have: f64 = m.boxes.iter().filter(|b| b.fluid == Some(ing.sig)).map(|b| b.amount).sum();
                let ok: f64 = m
                    .boxes
                    .iter()
                    .filter(|b| b.fluid == Some(ing.sig))
                    .filter(|b| ing.min_temp.map(|t| b.temp >= t - 1e-6).unwrap_or(true) && ing.max_temp.map(|t| b.temp <= t + 1e-6).unwrap_or(true))
                    .map(|b| b.amount)
                    .sum();
                if have + 1e-6 >= ing.amount && ok + 1e-6 < ing.amount {
                    let temp = m.boxes.iter().find(|b| b.fluid == Some(ing.sig)).map(|b| b.temp).unwrap_or(0.0);
                    let e = self.temp_blocked.entry((mi, ing.sig)).or_insert((0, temp, ing.min_temp.unwrap_or(f64::NAN)));
                    e.0 += 1;
                    e.1 = temp;
                }
            }
        }
    }

    pub fn report(&self, w: &World, cells: &Cells, total_ticks: f64) -> (String, serde_json::Value) {
        let mut out = String::new();
        let mut js = serde_json::Map::new();
        let name = |s: Sig| w.sig.bare(s).to_string();
        let rname = |m: &Machine| m.recipe.map(|r| w.recipes[r].name.clone()).unwrap_or_else(|| "-".into());

        // 0. what the model could not resolve from the export
        let _ = writeln!(out, "== model gaps (what the loader could not resolve)");
        let mut gaps: HashMap<String, Vec<u64>> = HashMap::new();
        for (id, what) in w.unresolved.iter() {
            gaps.entry(what.clone()).or_default().push(*id);
        }
        let mut gv: Vec<(&String, &Vec<u64>)> = gaps.iter().collect();
        gv.sort_by(|a, b| b.1.len().cmp(&a.1.len()));
        for (what, ids) in gv.iter().take(20) {
            let _ = writeln!(out, "  {} x{} (e.g. #{:?})", what, ids.len(), &ids[..ids.len().min(4)]);
        }
        js.insert("gaps".into(), serde_json::json!(gv.iter().map(|(k, v)| serde_json::json!({"what": k, "ids": v})).collect::<Vec<_>>()));
        // 1. machines mostly not working, and why their cells decided so
        let mut cell_of: HashMap<usize, usize> = HashMap::new();
        for (ci, c) in cells.rt.iter().enumerate() {
            if c.program.as_deref() != Some("flow") {
                continue;
            }
            let red = w.combinators[c.comb].conn.in_red;
            if red.is_none() {
                continue;
            }
            for (mi, m) in w.machines.iter().enumerate() {
                if m.conn.red == red {
                    cell_of.insert(mi, ci);
                }
            }
        }
        let _ = writeln!(out, "== machines working under 20% of the time (status shares; what the cell decided)");
        let mut idle = vec![];
        for (mi, m) in w.machines.iter().enumerate() {
            let tot: f64 = m.status_ticks.iter().sum::<f64>().max(1e-9);
            let work = m.status_ticks[Status::Working.index()] / tot;
            if work < 0.2 && m.plan_crafts.unwrap_or(0.0) > 0.0 {
                idle.push((work, mi));
            }
        }
        idle.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let mut jidle = vec![];
        for &(work, mi) in idle.iter().take(60) {
            let m = &w.machines[mi];
            let tot: f64 = m.status_ticks.iter().sum::<f64>().max(1e-9);
            let st: Vec<String> = (0..8).filter(|&k| m.status_ticks[k] / tot >= 0.05).map(|k| format!("{} {:.0}%", STATUSES[k].name(), 100.0 * m.status_ticks[k] / tot)).collect();
            let why: String = match cell_of.get(&mi) {
                Some(&ci) => {
                    let c = &cells.rt[ci];
                    let n: u32 = c.why.values().sum::<u32>().max(1);
                    let mut v: Vec<(&String, &u32)> = c.why.iter().collect();
                    v.sort_by(|a, b| b.1.cmp(a.1));
                    v.iter().take(4).map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64)).collect::<Vec<_>>().join(", ")
                }
                None => "no cell".into(),
            };
            let short: Vec<String> = match m.recipe {
                Some(r) => w.recipes[r]
                    .ingredients
                    .iter()
                    .filter(|i| {
                        let have = if i.fluid { m.boxes.iter().filter(|b| b.fluid == Some(i.sig)).map(|b| b.amount).sum::<f64>() } else { inv_get(&m.input, i.sig) as f64 };
                        have + 1e-6 < i.amount
                    })
                    .map(|i| name(i.sig))
                    .collect(),
                None => vec![],
            };
            let _ = writeln!(out, "  #{} {} [{}] crafts {} working {:.0}% | {} | cell: {} | short now: {:?}", m.id, m.name, rname(m), m.finished, 100.0 * work, st.join(", "), why, short);
            jidle.push(serde_json::json!({"id": m.id, "recipe": rname(m), "crafts": m.finished, "working": work, "status": st, "cell": why, "short": short}));
        }
        js.insert("idle".into(), serde_json::Value::Array(jidle));

        // 1b. stalls: machines planned to craft that stopped more than an hour before the end, earliest first (the
        // first link of a chain or loop to fail is at the top)
        let _ = writeln!(out, "== stalled: last craft over an hour before the end, earliest first");
        let now = w.tick;
        let mut stalls = vec![];
        for (mi, m) in w.machines.iter().enumerate() {
            if m.plan_crafts.unwrap_or(0.0) <= 0.0 {
                continue;
            }
            if now.saturating_sub(m.last_craft) > 216000 {
                stalls.push((m.last_craft, mi));
            }
        }
        stalls.sort();
        let mut jstall = vec![];
        for &(lc, mi) in stalls.iter().take(40) {
            let m = &w.machines[mi];
            let why: String = match cell_of.get(&mi) {
                Some(&ci) => {
                    let c = &cells.rt[ci];
                    let n: u32 = c.why.values().sum::<u32>().max(1);
                    let mut v: Vec<(&String, &u32)> = c.why.iter().collect();
                    v.sort_by(|a, b| b.1.cmp(a.1));
                    v.iter().take(3).map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64)).collect::<Vec<_>>().join(", ")
                }
                None => "no cell".into(),
            };
            let short: Vec<String> = match m.recipe {
                Some(r) => w.recipes[r]
                    .ingredients
                    .iter()
                    .filter(|i| {
                        let have = if i.fluid { m.boxes.iter().filter(|b| b.fluid == Some(i.sig)).map(|b| b.amount).sum::<f64>() } else { inv_get(&m.input, i.sig) as f64 };
                        have + 1e-6 < i.amount
                    })
                    .map(|i| name(i.sig))
                    .collect(),
                None => vec![],
            };
            let last = if lc == 0 { "never".to_string() } else { format!("h {:.2}", (lc.saturating_sub(w.t0)) as f64 / 216000.0) };
            let _ = writeln!(out, "  last {} #{} [{}] crafts {} now {:?} short {:?} | cell: {}", last, m.id, rname(m), m.finished, m.status, short, why);
            jstall.push(serde_json::json!({"id": m.id, "recipe": rname(m), "last_h": if lc == 0 { serde_json::Value::Null } else { serde_json::json!((lc.saturating_sub(w.t0)) as f64 / 216000.0) }, "crafts": m.finished, "short": short, "cell": why}));
        }
        js.insert("stalled".into(), serde_json::Value::Array(jstall));
        // 2. temperature
        let _ = writeln!(out, "== fluid at the wrong temperature (machine holds enough, too cold or hot)");
        let mut jt = vec![];
        let mut tb: Vec<(&(usize, Sig), &(u32, f64, f64))> = self.temp_blocked.iter().collect();
        tb.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
        for ((mi, s), (n, temp, need)) in tb.iter().take(30) {
            let m = &w.machines[*mi];
            // the temperatures its makers put out
            let mut makers: Vec<String> = vec![];
            for (oi, o) in w.machines.iter().enumerate() {
                if let Some(r) = o.recipe {
                    for p in w.recipes[r].products.iter() {
                        if p.sig == *s && p.fluid {
                            makers.push(format!("{}@{:.0}", w.recipes[r].name, p.temperature.unwrap_or(15.0)));
                        }
                    }
                }
                let _ = oi;
            }
            makers.sort();
            makers.dedup();
            let _ = writeln!(out, "  #{} [{}] {} at {:.0} needs {:.0}+ ({} of {} snapshots); makers {:?}", m.id, rname(m), name(*s), temp, need, n, self.loop_stock.len(), makers);
            jt.push(serde_json::json!({"id": m.id, "recipe": rname(m), "fluid": name(*s), "temp": temp, "min": need, "snapshots": n, "makers": makers}));
        }
        js.insert("temperature".into(), serde_json::Value::Array(jt));

        // 3. stranded items: queues on belts no inserter picks from
        let _ = writeln!(out, "== stranded on belts (queued where no inserter picks; dead ends, past the last user)");
        let mut pick_paths: HashMap<usize, Vec<(f32, f32)>> = HashMap::new();
        for ins in w.inserters.iter() {
            if let Target::Belt(b) = ins.pickup {
                for l in 0..2 {
                    if let Some((p, a, z)) = w.belts.lane_range(b, l) {
                        pick_paths.entry(p).or_default().push((a, z));
                    }
                }
            }
        }
        // a path's downstream: following Path exits until a sink, splitter, none or a cycle
        let mut st = vec![];
        for (pi, p) in w.belts.paths.iter().enumerate() {
            if p.items.len() < 12 {
                continue;
            }
            // queued: the items from the front back while spaced at GAP
            let mut q = 0;
            let mut prev: Option<f32> = None;
            for &(_, x) in p.items.iter() {
                if let Some(px) = prev {
                    if px - x > crate::belts::GAP + 0.05 {
                        break;
                    }
                }
                q += 1;
                prev = Some(x);
            }
            if q < 12 {
                continue;
            }
            let tail = prev.unwrap_or(0.0);
            let picked_here = pick_paths.get(&pi).map(|v| v.iter().any(|&(a, z)| z > tail && a < p.len)).unwrap_or(false);
            if picked_here {
                continue;
            }
            // downstream users or a port
            let mut cur = p.exit.clone();
            let mut seen = HashSet::new();
            let mut end = "dead end".to_string();
            loop {
                match cur {
                    crate::belts::Exit::Path(n, _) => {
                        if !seen.insert(n) {
                            end = "loop".into();
                            break;
                        }
                        if pick_paths.contains_key(&n) {
                            end = "users downstream".into();
                            break;
                        }
                        cur = w.belts.paths[n].exit.clone();
                    }
                    crate::belts::Exit::Sink(_) => {
                        end = "a port".into();
                        break;
                    }
                    crate::belts::Exit::Split(_, _) => {
                        end = "a splitter".into();
                        break;
                    }
                    crate::belts::Exit::None => break,
                }
            }
            if end == "users downstream" {
                continue;
            }
            let mut what: HashMap<Sig, i64> = HashMap::new();
            for &(s, _) in p.items.iter() {
                *what.entry(s).or_insert(0) += 1;
            }
            let ents: Vec<u64> = w.belts.ents.iter().filter(|b| b.lanes.iter().any(|l| l.map(|x| x.0 == pi).unwrap_or(false))).map(|b| b.id).collect();
            st.push((q, pi, end, what, ents.first().cloned(), ents.last().cloned()));
        }
        st.sort_by(|a, b| b.0.cmp(&a.0));
        let mut js_st = vec![];
        for (q, pi, end, what, a, z) in st.iter().take(25) {
            let items: Vec<String> = what.iter().map(|(&s, &n)| format!("{} {}", name(s), n)).collect();
            let _ = writeln!(out, "  path P{} ({} queued) belts #{:?}..#{:?} ends in {}: {}", pi, q, a, z, end, items.join(", "));
            js_st.push(serde_json::json!({"path": pi, "queued": q, "from": a, "to": z, "end": end, "items": items}));
        }
        js.insert("stranded".into(), serde_json::Value::Array(js_st));

        // 4. blocked outputs
        let _ = writeln!(out, "== standing full over 30% of the time (and who takes the product)");
        let mut jb = vec![];
        for (mi, m) in w.machines.iter().enumerate() {
            let tot: f64 = m.status_ticks.iter().sum::<f64>().max(1e-9);
            let full = (m.status_ticks[Status::FullOutput.index()] + m.status_ticks[Status::FullBurnt.index()]) / tot;
            if full < 0.3 {
                continue;
            }
            let takers: Vec<String> = w
                .inserters
                .iter()
                .filter(|i| i.pickup == Target::Machine(mi))
                .map(|i| match &i.drop {
                    Target::Belt(b) => format!("belt #{}{}", w.belts.ents[*b].id, if i.disabled_cb { " (held)" } else { "" }),
                    Target::Machine(t) => format!("machine #{}", w.machines[*t].id),
                    Target::Container(c) => format!("chest #{}", w.containers[*c].id),
                    Target::None => "-".into(),
                })
                .collect();
            let outv: Vec<String> = m.output.iter().map(|(&s, &n)| format!("{} {}", name(s), n)).collect();
            let _ = writeln!(out, "  #{} [{}] full {:.0}% out {:?} takers {:?}", m.id, rname(m), 100.0 * full, outv, takers);
            jb.push(serde_json::json!({"id": m.id, "recipe": rname(m), "full": full, "out": outv, "takers": takers}));
        }
        js.insert("blocked".into(), serde_json::Value::Array(jb));

        // 5. loop stocks by hour
        let _ = writeln!(out, "== loop items in the whole factory, by hour (carriers, catalysts)");
        let mut jl = serde_json::Map::new();
        for (k, &s) in self.loop_items.iter().enumerate() {
            let row: Vec<i64> = self.loop_stock.iter().map(|(_, r)| r[k].1).collect();
            if row.iter().all(|&x| x == 0) {
                continue;
            }
            let _ = writeln!(out, "  {:32} {:?}", name(s), row);
            jl.insert(name(s), serde_json::json!(row));
        }
        js.insert("loop_stock".into(), serde_json::Value::Object(jl));

        // 6. item balance
        let _ = writeln!(out, "== item balance over the run (made, used, ports took, sources gave, relieved, seeded+kit, now)");
        let mut made: HashMap<Sig, f64> = HashMap::new();
        let mut used: HashMap<Sig, f64> = HashMap::new();
        for m in w.machines.iter() {
            if let Some(r) = m.recipe {
                let n = m.finished as f64;
                for p in w.recipes[r].products.iter() {
                    *made.entry(p.sig).or_insert(0.0) += n * p.mean() * (1.0 + m.prod);
                }
                for i in w.recipes[r].ingredients.iter() {
                    *used.entry(i.sig).or_insert(0.0) += n * i.amount;
                }
            }
        }
        let mut taken = Inv::new();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken.iter() {
                inv_add(&mut taken, a, b);
            }
        }
        let mut keys: Vec<Sig> = made.keys().chain(used.keys()).cloned().collect::<HashSet<_>>().into_iter().filter(|s| !w.sig.name(*s).starts_with("fluid/")).collect();
        keys.sort_by(|a, b| {
            let fa = (made.get(a).unwrap_or(&0.0) - used.get(a).unwrap_or(&0.0)).abs();
            let fb = (made.get(b).unwrap_or(&0.0) - used.get(b).unwrap_or(&0.0)).abs();
            fb.partial_cmp(&fa).unwrap()
        });
        let mut jbal = vec![];
        for s in keys.iter().take(40) {
            let now = Self::total(w, *s);
            let row = (
                *made.get(s).unwrap_or(&0.0),
                *used.get(s).unwrap_or(&0.0),
                inv_get(&taken, *s),
                inv_get(&w.given, *s),
                inv_get(&w.relieved, *s),
                inv_get(&w.seeded, *s) + inv_get(&w.bootstrapped, *s),
                now,
            );
            let _ = writeln!(out, "  {:32} made {:8.0} used {:8.0} ports {:6} sources {:6} relieved {:6} seeded {:5} now {:6}", name(*s), row.0, row.1, row.2, row.3, row.4, row.5, row.6);
            jbal.push(serde_json::json!({"item": name(*s), "made": row.0, "used": row.1, "ports": row.2, "sources": row.3, "relieved": row.4, "seeded": row.5, "now": row.6}));
        }
        js.insert("balance".into(), serde_json::Value::Array(jbal));
        let _ = total_ticks;
        (out, serde_json::Value::Object(js))
    }
}

/// From the target makers down: what each machine stands short of now, and that item's makers (depth-limited).
pub fn chain(w: &World, max_depth: usize) -> String {
    let mut out = String::new();
    let mut makers: HashMap<Sig, Vec<usize>> = HashMap::new();
    for (mi, m) in w.machines.iter().enumerate() {
        if let Some(r) = m.recipe {
            for p in w.recipes[r].products.iter() {
                makers.entry(p.sig).or_default().push(mi);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut stack: Vec<(usize, usize)> = w.machines.iter().enumerate().filter(|(_, m)| m.target).map(|(i, _)| (i, 0)).collect();
    stack.reverse();
    while let Some((mi, d)) = stack.pop() {
        if d > max_depth || !seen.insert(mi) {
            continue;
        }
        let m = &w.machines[mi];
        let r = match m.recipe {
            Some(r) => r,
            None => continue,
        };
        let mut short = vec![];
        for ing in w.recipes[r].ingredients.iter() {
            let have = if ing.fluid { m.boxes.iter().filter(|b| b.fluid == Some(ing.sig)).map(|b| b.amount).sum::<f64>() } else { inv_get(&m.input, ing.sig) as f64 };
            if have < ing.amount {
                short.push((ing.sig, have));
            }
        }
        let fuel = m.burner.as_ref().map(|b| if b.fuel.is_empty() && b.remaining <= 0.0 { " NO FUEL" } else { "" }).unwrap_or("");
        let _ = writeln!(
            out,
            "{}#{} [{}] {:?}{} crafts {} short {:?}",
            "  ".repeat(d),
            m.id,
            w.recipes[r].name,
            m.status,
            fuel,
            m.finished,
            short.iter().map(|(s, h)| format!("{}={:.0}", w.sig.bare(*s), h)).collect::<Vec<_>>()
        );
        for (sg, _) in short.iter().rev() {
            for &mk in makers.get(sg).map(|v| v.as_slice()).unwrap_or(&[]).iter().rev() {
                stack.push((mk, d + 1));
            }
        }
    }
    out
}
