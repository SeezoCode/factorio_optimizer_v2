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
use std::fmt::Write as _;

#[derive(Default)]
pub struct Diag {
    /// (hour, item -> count in the factory) for the loop items.
    pub loop_stock: Vec<(f64, Vec<(Sig, i64)>)>,
    /// (machine, fluid) -> snapshots where it stood blocked by the fluid's temperature.
    pub temp_blocked: HashMap<(usize, Sig), (u32, f64, f64)>,
    pub loop_items: Vec<Sig>,
    /// (user cell, channel) -> (snapshots asking unheard, the item, what the makers' cells decided last)
    pub unheard: HashMap<(usize, String), (u32, String, String)>,
    /// channel -> the cells that put that product onto it (cell index, product key)
    pub makers_of: Option<HashMap<String, Vec<(usize, String)>>>,
    /// channel -> the item an ingredient's channel is for (users' side)
    pub user_item: HashMap<String, String>,
    /// item -> machines short of it, summed over the snapshots (for the leaks: ports taking what machines lack)
    pub short_of: HashMap<Sig, u32>,
    /// (machine, item) -> (snapshots short of it while it queued downstream of the machine's own pickup on its belt,
    /// the most queued there, the users that queue serves)
    pub queued_past: HashMap<(usize, Sig), (u32, i64, Vec<usize>)>,
    /// (machine, item) -> snapshots where, short, it also had the item on its own pickup belt (its inserter held)
    pub queued_at: HashMap<(usize, Sig), u32>,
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
        // and items on a loop of two or three of the factory's recipes (py2's fish -> fish-egg -> fish)
        let mut used_recipes: Vec<usize> = w.machines.iter().filter_map(|m| m.recipe).collect();
        used_recipes.sort();
        used_recipes.dedup();
        let mut next: HashMap<Sig, HashSet<Sig>> = HashMap::default();
        for &r in used_recipes.iter() {
            for ing in w.recipes[r].ingredients.iter().filter(|i| !i.fluid) {
                for p in w.recipes[r].products.iter().filter(|p| !p.fluid && p.sig != ing.sig) {
                    next.entry(ing.sig).or_default().insert(p.sig);
                }
            }
        }
        for (&a, bs) in next.iter() {
            let on_loop = bs.iter().any(|b| {
                next.get(b)
                    .map(|cs| {
                        cs.contains(&a) || cs.iter().any(|c| next.get(c).map(|ds| ds.contains(&a)).unwrap_or(false))
                    })
                    .unwrap_or(false)
            });
            if on_loop && !li.contains(&a) {
                li.push(a);
            }
        }
        li.sort_by_key(|s| w.sig.name(*s).to_string());
        Diag {
            loop_stock: vec![],
            temp_blocked: HashMap::default(),
            loop_items: li,
            unheard: HashMap::default(),
            makers_of: None,
            user_item: HashMap::default(),
            short_of: HashMap::default(),
            queued_past: HashMap::default(),
            queued_at: HashMap::default(),
        }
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

    /// Items of `sig` on a belt downstream of a point: on path `p` past position `from`, then along its exits (paths and
    /// both sides of splitters), up to `hops` paths. With the machines whose inserters pick from those paths.
    fn downstream(
        w: &World,
        p: usize,
        from: f32,
        sig: Sig,
        hops: usize,
        seen: &mut HashSet<usize>,
        users: &mut Vec<usize>,
        pick_at: &HashMap<usize, Vec<(f32, usize)>>,
    ) -> i64 {
        if hops == 0 || !seen.insert(p) {
            return 0;
        }
        let path = &w.belts.paths[p];
        let mut n = path.items.iter().filter(|x| x.0 == sig && x.1 > from).count() as i64;
        for &(at, mi) in pick_at.get(&p).map(|v| v.as_slice()).unwrap_or(&[]) {
            if at >= from && !users.contains(&mi) {
                users.push(mi);
            }
        }
        match path.exit {
            crate::belts::Exit::Path(q, off) => {
                n += Self::downstream(w, q, off - 0.01, sig, hops - 1, seen, users, pick_at)
            }
            crate::belts::Exit::Split(si, lane) => {
                for side in 0..2 {
                    if let Some(q) = w.belts.splitters[si].outs[side][lane] {
                        n += Self::downstream(w, q, -1.0, sig, hops - 1, seen, users, pick_at);
                    }
                }
            }
            _ => {}
        }
        n
    }

    /// A machine short of an item (enabled, lacking a craft's worth) while that item queues on its own belt past the
    /// point its inserter picks at, for users further down: py3's hot-air maker picked gas bladders at hop 18 of 26 of
    /// their belt while 292 queued at the end for the acetylene maker; the queue must reach back to it first.
    fn snap_queued_past(&mut self, w: &World) {
        // (each path: where inserters into machines pick on it)
        let mut pick_at: HashMap<usize, Vec<(f32, usize)>> = HashMap::default();
        let mut picks_of: HashMap<usize, Vec<usize>> = HashMap::default(); // machine -> belt entities its inserters pick from
        for ins in w.inserters.iter() {
            if let (&Target::Belt(b), &Target::Machine(mi)) = (&ins.pickup, &ins.drop) {
                picks_of.entry(mi).or_default().push(b);
                for l in w.belts.ents[b].lanes.iter().flatten() {
                    pick_at.entry(l.0).or_default().push((l.1, mi));
                }
            }
        }
        for (mi, m) in w.machines.iter().enumerate() {
            if m.disabled_cb || m.status != Status::NoIngredients {
                continue;
            }
            let Some(r) = m.recipe else { continue };
            let Some(bs) = picks_of.get(&mi) else { continue };
            for ing in w.recipes[r].ingredients.iter().filter(|i| !i.fluid) {
                if inv_get(&m.input, ing.sig) as f64 >= ing.amount {
                    continue;
                }
                let mut n = 0;
                let mut at = 0;
                let mut users = vec![];
                let mut seen = HashSet::default();
                for &b in bs.iter() {
                    for l in w.belts.ents[b].lanes.iter().flatten() {
                        at += w.belts.paths[l.0]
                            .items
                            .iter()
                            .filter(|x| x.0 == ing.sig && x.1 >= l.1 && x.1 <= l.1 + l.2)
                            .count();
                        n += Self::downstream(w, l.0, l.1 + l.2, ing.sig, 64, &mut seen, &mut users, &pick_at);
                    }
                }
                if at > 0 {
                    *self.queued_at.entry((mi, ing.sig)).or_insert(0) += 1;
                }
                users.retain(|&u| u != mi);
                if n as f64 >= (4.0 * ing.amount).max(8.0) {
                    let e = self.queued_past.entry((mi, ing.sig)).or_insert((0, 0, vec![]));
                    e.0 += 1;
                    e.1 = e.1.max(n);
                    for u in users {
                        if !e.2.contains(&u) {
                            e.2.push(u);
                        }
                    }
                }
            }
        }
    }

    pub fn snapshot(&mut self, w: &World, cells: &Cells, hour: f64) {
        self.snap_queued_past(w);
        // unheard waits: a cell posting "waiting" on a channel no maker answers
        if self.makers_of.is_none() {
            let mut mk: HashMap<String, Vec<(usize, String)>> = HashMap::default();
            for (ci, c) in w.cells.iter().enumerate() {
                let p = match c.cfg.get("params") {
                    Some(p) => p,
                    None => continue,
                };
                for q in crate::load::arr(p.get("prods")) {
                    let k = q.get("k").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    for o in crate::load::arr(q.get("outs")) {
                        if let Some(ch) = o.get("ch").and_then(|x| x.as_str()) {
                            mk.entry(ch.to_string()).or_default().push((ci, k.clone()));
                        }
                    }
                    for h in crate::load::arr(q.get("hands")) {
                        if let Some(ch) = h.as_str() {
                            mk.entry(ch.to_string()).or_default().push((ci, k.clone()));
                        }
                    }
                }
                for g in crate::load::arr(p.get("ings")) {
                    let k = g.get("k").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    for ch in crate::load::arr(g.get("ch")) {
                        if let Some(ch) = ch.as_str() {
                            self.user_item.insert(ch.to_string(), k.clone());
                        }
                    }
                }
            }
            self.makers_of = Some(mk);
        }
        let mk = self.makers_of.as_ref().unwrap();
        for (ci, rt) in cells.rt.iter().enumerate() {
            if rt.program.as_deref() != Some("flow") {
                continue;
            }
            for (ch, &v) in rt.last_green.iter() {
                if v <= 0 || v % 1024 == 0 {
                    continue; // (field 0, users waiting, is the low 10 bits)
                }
                let item = match self.user_item.get(ch) {
                    Some(i) => i.clone(),
                    None => continue, // (an aggregate or a product's own channel)
                };
                let makers = mk.get(ch).cloned().unwrap_or_default();
                let mut heard = false;
                let mut whys = vec![];
                for (mci, _) in makers.iter() {
                    if cells.mem_bool(*mci, "on").unwrap_or(false) {
                        heard = true;
                        break;
                    }
                    whys.push(cells.mem_str(*mci, "why").unwrap_or_else(|| "?".into()));
                }
                if !heard {
                    let raw = w.sources.iter().any(|src| src.keep.iter().any(|(k, _)| w.sig.name(*k) == item.as_str()));
                    if makers.is_empty() && raw {
                        continue; // (a raw input: the sources bring it, no cell makes it)
                    }
                    // (The asker's own recipe gives the item back: a loop of its own, nobody else makes it there.)
                    let own = makers.is_empty()
                        && w.combinators[rt.comb]
                            .conn
                            .in_red
                            .and_then(|red| w.machines.iter().find(|m| m.conn.red == Some(red)))
                            .and_then(|m| m.recipe)
                            .map(|r| w.recipes[r].products.iter().any(|p| w.sig.name(p.sig) == item.as_str()))
                            .unwrap_or(false);
                    let why = if own {
                        "its own return only (a loop of its own)".to_string()
                    } else if makers.is_empty() {
                        "no maker on this channel (a wiring gap?)".to_string()
                    } else {
                        whys.join(", ")
                    };
                    let e = self.unheard.entry((ci, ch.clone())).or_insert((0, item, String::new()));
                    e.0 += 1;
                    e.2 = why;
                }
            }
        }
        let row: Vec<(Sig, i64)> = self.loop_items.iter().map(|&s| (s, Self::total(w, s))).collect();
        self.loop_stock.push((hour, row));
        // machines short of each item now
        for m in w.machines.iter() {
            if m.status != Status::NoIngredients && m.status != Status::NoFluid {
                continue;
            }
            if let Some(r) = m.recipe {
                for i in w.recipes[r].ingredients.iter() {
                    let have = if i.fluid {
                        m.boxes.iter().filter(|b| b.fluid == Some(i.sig)).map(|b| b.amount).sum::<f64>()
                    } else {
                        inv_get(&m.input, i.sig) as f64
                    };
                    if have + 1e-6 < i.amount {
                        *self.short_of.entry(i.sig).or_insert(0) += 1;
                    }
                }
            }
        }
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
                    .filter(|b| {
                        ing.min_temp.map(|t| b.temp >= t - 1e-6).unwrap_or(true)
                            && ing.max_temp.map(|t| b.temp <= t + 1e-6).unwrap_or(true)
                    })
                    .map(|b| b.amount)
                    .sum();
                if have + 1e-6 >= ing.amount && ok + 1e-6 < ing.amount {
                    let temp = m.boxes.iter().find(|b| b.fluid == Some(ing.sig)).map(|b| b.temp).unwrap_or(0.0);
                    let e =
                        self.temp_blocked.entry((mi, ing.sig)).or_insert((0, temp, ing.min_temp.unwrap_or(f64::NAN)));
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
        let mut gaps: HashMap<String, Vec<u64>> = HashMap::default();
        for (id, what) in w.unresolved.iter() {
            gaps.entry(what.clone()).or_default().push(*id);
        }
        let mut gv: Vec<(&String, &Vec<u64>)> = gaps.iter().collect();
        gv.sort_by_key(|a| std::cmp::Reverse(a.1.len()));
        for (what, ids) in gv.iter().take(20) {
            let _ = writeln!(out, "  {} x{} (e.g. #{:?})", what, ids.len(), &ids[..ids.len().min(4)]);
        }
        js.insert(
            "gaps".into(),
            serde_json::json!(gv.iter().map(|(k, v)| serde_json::json!({"what": k, "ids": v})).collect::<Vec<_>>()),
        );
        // 1. machines mostly not working, and why their cells decided so
        let mut cell_of: HashMap<usize, usize> = HashMap::default();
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
            let st: Vec<String> = (0..8)
                .filter(|&k| m.status_ticks[k] / tot >= 0.05)
                .map(|k| format!("{} {:.0}%", STATUSES[k].name(), 100.0 * m.status_ticks[k] / tot))
                .collect();
            let why: String = match cell_of.get(&mi) {
                Some(&ci) => {
                    let c = &cells.rt[ci];
                    let n: u32 = c.why.values().sum::<u32>().max(1);
                    let mut v: Vec<(&String, &u32)> = c.why.iter().collect();
                    v.sort_by(|a, b| b.1.cmp(a.1));
                    v.iter()
                        .take(4)
                        .map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
                None => "no cell".into(),
            };
            let short: Vec<String> = match m.recipe {
                Some(r) => w.recipes[r]
                    .ingredients
                    .iter()
                    .filter(|i| {
                        let have = if i.fluid {
                            m.boxes.iter().filter(|b| b.fluid == Some(i.sig)).map(|b| b.amount).sum::<f64>()
                        } else {
                            inv_get(&m.input, i.sig) as f64
                        };
                        have + 1e-6 < i.amount
                    })
                    .map(|i| name(i.sig))
                    .collect(),
                None => vec![],
            };
            let _ = writeln!(
                out,
                "  #{} {} [{}] crafts {} working {:.0}% | {} | cell: {} | short now: {:?}",
                m.id,
                m.name,
                rname(m),
                m.finished,
                100.0 * work,
                st.join(", "),
                why,
                short
            );
            jidle.push(serde_json::json!({"id": m.id, "recipe": rname(m), "crafts": m.finished, "working": work, "status": st, "cell": why, "short": short}));
        }
        js.insert("idle".into(), serde_json::Value::Array(jidle));

        // 1a. inserter-bound: a machine starved (or standing full) a good share of the time while the inserters
        // bringing (or taking) its items swing nearly all the time: too few or too slow inserters, a layout fault;
        // while they mostly wait to pick, the supply is short instead (upstream), and while they wait to drop, the
        // belt past them is full.
        let _ = writeln!(
            out,
            "== inserter-bound machines (behind plan, starved or full 10%+ of the time, its inserters swinging 85%+)"
        );
        let share = |i: &Inserter| -> (f64, f64, f64) {
            let t = (i.t_ready + i.t_swing + i.t_drop + i.t_off).max(1e-9);
            (i.t_swing / t, i.t_ready / t, i.t_drop / t)
        };
        let mut ins_in: HashMap<usize, Vec<usize>> = HashMap::default();
        let mut ins_out: HashMap<usize, Vec<usize>> = HashMap::default();
        for (ii, i) in w.inserters.iter().enumerate() {
            if let Target::Machine(m) = i.drop {
                ins_in.entry(m).or_default().push(ii);
            }
            if let Target::Machine(m) = i.pickup {
                ins_out.entry(m).or_default().push(ii);
            }
        }
        let mut jib = vec![];
        let mut n_sat = 0;
        for i in w.inserters.iter() {
            if share(i).0 >= 0.95 {
                n_sat += 1;
            }
        }
        let hours_run = (w.tick.saturating_sub(w.t0)) as f64 / 216000.0;
        for (mi, m) in w.machines.iter().enumerate() {
            if m.plan_crafts.unwrap_or(0.0) <= 0.0 {
                continue;
            }
            // (Only machines behind their plan: one asked for more than planned keeps its inserters busy by design.)
            let planned = m.plan_crafts.unwrap_or(0.0) * hours_run * 3600.0;
            if planned > 0.0 && m.finished as f64 >= planned {
                continue;
            }
            let tot: f64 = m.status_ticks.iter().sum::<f64>().max(1e-9);
            let starve = m.status_ticks[Status::NoIngredients.index()] / tot;
            let full = m.status_ticks[Status::FullOutput.index()] / tot;
            for (side, frac, list) in [("in", starve, ins_in.get(&mi)), ("out", full, ins_out.get(&mi))] {
                let list = match list {
                    Some(l) if frac >= 0.1 => l,
                    _ => continue,
                };
                let busy: Vec<&usize> = list.iter().filter(|&&ii| share(&w.inserters[ii]).0 >= 0.85).collect();
                if busy.is_empty() {
                    continue;
                }
                let desc: Vec<String> = busy
                    .iter()
                    .map(|&&ii| {
                        let i = &w.inserters[ii];
                        let (sw, rd, dr) = share(i);
                        format!("#{} swing {:.0}% wait-pick {:.0}% wait-drop {:.0}% moved {} (hand {}, {:.0} ticks a half turn)", i.id, 100.0 * sw, 100.0 * rd, 100.0 * dr, i.picked, i.stack, i.half)
                    })
                    .collect();
                let what = if side == "in" { "starved" } else { "full" };
                let _ = writeln!(
                    out,
                    "  #{} [{}] {} {:.0}%: {} of its {} {} inserters busy: {}",
                    m.id,
                    rname(m),
                    what,
                    100.0 * frac,
                    busy.len(),
                    list.len(),
                    side,
                    desc.join("; ")
                );
                jib.push(serde_json::json!({"id": m.id, "recipe": rname(m), "side": side, "share": frac, "busy": busy.len(), "of": list.len()}));
            }
        }
        let _ = writeln!(out, "  ({} inserters in the factory swing 95%+ of the time)", n_sat);
        js.insert("inserter_bound".into(), serde_json::Value::Array(jib));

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
                    v.iter()
                        .take(3)
                        .map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
                None => "no cell".into(),
            };
            let short: Vec<String> = match m.recipe {
                Some(r) => w.recipes[r]
                    .ingredients
                    .iter()
                    .filter(|i| {
                        let have = if i.fluid {
                            m.boxes.iter().filter(|b| b.fluid == Some(i.sig)).map(|b| b.amount).sum::<f64>()
                        } else {
                            inv_get(&m.input, i.sig) as f64
                        };
                        have + 1e-6 < i.amount
                    })
                    .map(|i| name(i.sig))
                    .collect(),
                None => vec![],
            };
            let last = if lc == 0 {
                "never".to_string()
            } else {
                format!("h {:.2}", (lc.saturating_sub(w.t0)) as f64 / 216000.0)
            };
            let _ = writeln!(
                out,
                "  last {} #{} [{}] crafts {} now {:?} short {:?} | cell: {}",
                last,
                m.id,
                rname(m),
                m.finished,
                m.status,
                short,
                why
            );
            jstall.push(serde_json::json!({"id": m.id, "recipe": rname(m), "last_h": if lc == 0 { serde_json::Value::Null } else { serde_json::json!((lc.saturating_sub(w.t0)) as f64 / 216000.0) }, "crafts": m.finished, "short": short, "cell": why}));
        }
        js.insert("stalled".into(), serde_json::Value::Array(jstall));
        // 1c. unheard waits
        let _ = writeln!(out, "== waits no maker answers (a user asks on a channel; every maker's cell stays off)");
        let mut uh: Vec<(&(usize, String), &(u32, String, String))> = self.unheard.iter().collect();
        uh.sort_by_key(|a| std::cmp::Reverse(a.1 .0));
        let mut juh = vec![];
        let mach_of_cell = |ci: usize| -> Option<&Machine> {
            let red = w.combinators[cells.rt[ci].comb].conn.in_red?;
            w.machines.iter().find(|m| m.conn.red == Some(red))
        };
        // (Makers off by their rate cap while the user is within its own plan: the rule as meant; counted only.)
        let n_cap = uh.iter().filter(|x| x.1 .2.split(", ").all(|w| w == "cap")).count();
        if n_cap > 0 {
            let _ = writeln!(
                out,
                "  ({} waits answered by makers at their rate cap only, the users within their plan: not listed)",
                n_cap
            );
        }
        uh.retain(|x| !x.1 .2.split(", ").all(|w| w == "cap"));
        for ((ci, ch), (n, item, why)) in uh.iter().take(30) {
            let m = mach_of_cell(*ci);
            let (mid, mr) = m.map(|m| (m.id, rname(m))).unwrap_or((0, "-".into()));
            let _ = writeln!(
                out,
                "  #{} [{}] asks {} ({}) in {} of {} snapshots; makers: {}",
                mid,
                mr,
                item,
                ch,
                n,
                self.loop_stock.len(),
                why
            );
            juh.push(serde_json::json!({"id": mid, "recipe": mr, "item": item, "channel": ch, "snapshots": n, "makers": why}));
        }
        js.insert("unheard".into(), serde_json::Value::Array(juh));
        // 2. temperature
        let _ = writeln!(out, "== fluid at the wrong temperature (machine holds enough, too cold or hot)");
        let mut jt = vec![];
        let mut tb: Vec<(&(usize, Sig), &(u32, f64, f64))> = self.temp_blocked.iter().collect();
        tb.sort_by_key(|a| std::cmp::Reverse(a.1 .0));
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
            let _ = writeln!(
                out,
                "  #{} [{}] {} at {:.0} needs {:.0}+ ({} of {} snapshots); makers {:?}",
                m.id,
                rname(m),
                name(*s),
                temp,
                need,
                n,
                self.loop_stock.len(),
                makers
            );
            jt.push(serde_json::json!({"id": m.id, "recipe": rname(m), "fluid": name(*s), "temp": temp, "min": need, "snapshots": n, "makers": makers}));
        }
        js.insert("temperature".into(), serde_json::Value::Array(jt));

        // 3. stranded items: queues on belts no inserter picks from
        let _ = writeln!(out, "== stranded on belts (queued where no inserter picks; dead ends, past the last user)");
        let mut pick_paths: HashMap<usize, Vec<(f32, f32)>> = HashMap::default();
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
            let picked_here =
                pick_paths.get(&pi).map(|v| v.iter().any(|&(a, z)| z > tail && a < p.len)).unwrap_or(false);
            if picked_here {
                continue;
            }
            // downstream users or a port (through splitters: users past either side count)
            let mut todo = vec![p.exit.clone()];
            let mut seen = HashSet::default();
            let mut ends: HashSet<&'static str> = HashSet::default();
            while let Some(cur) = todo.pop() {
                match cur {
                    crate::belts::Exit::Path(n, _) => {
                        if !seen.insert(n) {
                            ends.insert("loop");
                            continue;
                        }
                        if pick_paths.contains_key(&n) {
                            ends.insert("users downstream");
                            continue;
                        }
                        todo.push(w.belts.paths[n].exit.clone());
                    }
                    crate::belts::Exit::Sink(_) => {
                        ends.insert("a port");
                    }
                    crate::belts::Exit::Split(si, _) => {
                        let mut any = false;
                        for side in w.belts.splitters[si].outs.iter() {
                            for o in side.iter().flatten() {
                                any = true;
                                todo.push(crate::belts::Exit::Path(*o, 0.0));
                            }
                        }
                        if !any {
                            ends.insert("a splitter");
                        }
                    }
                    crate::belts::Exit::None => {
                        ends.insert("dead end");
                    }
                }
            }
            let end = ["users downstream", "a port", "a splitter", "loop", "dead end"]
                .iter()
                .find(|e| ends.contains(**e))
                .unwrap_or(&"dead end")
                .to_string();
            if end == "users downstream" {
                continue;
            }
            let mut what: HashMap<Sig, i64> = HashMap::default();
            for &(s, _) in p.items.iter() {
                *what.entry(s).or_insert(0) += 1;
            }
            let ents: Vec<u64> = w
                .belts
                .ents
                .iter()
                .filter(|b| b.lanes.iter().any(|l| l.map(|x| x.0 == pi).unwrap_or(false)))
                .map(|b| b.id)
                .collect();
            st.push((q, pi, end, what, ents.first().cloned(), ents.last().cloned()));
        }
        st.sort_by_key(|a| std::cmp::Reverse(a.0));
        // (A queue in front of a port's closed gate is the normal case: counted, not listed.)
        let (ports, n_port): (i64, usize) =
            st.iter().filter(|x| x.2 == "a port").fold((0, 0), |(a, n), x| (a + x.0 as i64, n + 1));
        if n_port > 0 {
            let _ =
                writeln!(out, "  ({} queues at ports' closed gates hold {} items: normal, not listed)", n_port, ports);
        }
        st.retain(|x| x.2 != "a port");
        let mut js_st = vec![];
        for (q, pi, end, what, a, z) in st.iter().take(25) {
            let items: Vec<String> = what.iter().map(|(&s, &n)| format!("{} {}", name(s), n)).collect();
            let _ = writeln!(
                out,
                "  path P{} ({} queued) belts #{:?}..#{:?} ends in {}: {}",
                pi,
                q,
                a,
                z,
                end,
                items.join(", ")
            );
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
                    Target::Belt(b) => {
                        format!("belt #{}{}", w.belts.ents[*b].id, if i.disabled_cb { " (held)" } else { "" })
                    }
                    Target::Machine(t) => format!("machine #{}", w.machines[*t].id),
                    Target::Container(c) => format!("chest #{}", w.containers[*c].id),
                    Target::None => "-".into(),
                })
                .collect();
            let outv: Vec<String> = m.output.iter().map(|(&s, &n)| format!("{} {}", name(s), n)).collect();
            let _ = writeln!(
                out,
                "  #{} [{}] full {:.0}% out {:?} takers {:?}",
                m.id,
                rname(m),
                100.0 * full,
                outv,
                takers
            );
            jb.push(serde_json::json!({"id": m.id, "recipe": rname(m), "full": full, "out": outv, "takers": takers}));
        }
        js.insert("blocked".into(), serde_json::Value::Array(jb));

        // 5. loop stocks by hour
        let _ = writeln!(out, "== loop items in the whole factory, by hour (carriers, catalysts)");
        let mut jl = serde_json::Map::new();
        // (Those that ran dry first: a loop emptied in the factory, with the snapshot it first stood empty at.)
        let mut rows: Vec<(Option<f64>, Sig, Vec<i64>)> = vec![];
        for (k, &s) in self.loop_items.iter().enumerate() {
            let row: Vec<i64> = self.loop_stock.iter().map(|(_, r)| r[k].1).collect();
            if row.iter().all(|&x| x == 0) {
                continue;
            }
            let first_full = row.iter().position(|&x| x > 0).unwrap_or(0);
            let dry = if *row.last().unwrap_or(&1) == 0 {
                row.iter()
                    .enumerate()
                    .skip(first_full)
                    .find(|(i, _)| row[*i..].iter().all(|&x| x == 0))
                    .map(|(i, _)| self.loop_stock[i].0)
            } else {
                None
            };
            rows.push((dry, s, row));
        }
        rows.sort_by(|a, b| {
            b.0.is_some().cmp(&a.0.is_some()).then(a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
        });
        for (dry, s, row) in rows.iter() {
            let tag = dry.map(|h| format!("  RAN DRY at h {:.1}", h)).unwrap_or_default();
            let _ = writeln!(out, "  {:32} {:?}{}", name(*s), row, tag);
            jl.insert(name(*s), serde_json::json!(row));
        }
        js.insert("loop_stock".into(), serde_json::Value::Object(jl));

        // 6. item balance
        let _ = writeln!(
            out,
            "== item balance over the run (made, used, ports took, sources gave, relieved, seeded+kit, now)"
        );
        let mut made: HashMap<Sig, f64> = HashMap::default();
        let mut used: HashMap<Sig, f64> = HashMap::default();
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
        let mut taken = Inv::default();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken.iter() {
                inv_add(&mut taken, a, b);
            }
        }
        let mut keys: Vec<Sig> = made
            .keys()
            .chain(used.keys())
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .filter(|s| !w.sig.name(*s).starts_with("fluid/"))
            .collect();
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
            let _ = writeln!(
                out,
                "  {:32} made {:8.0} used {:8.0} ports {:6} sources {:6} relieved {:6} seeded {:5} now {:6}",
                name(*s),
                row.0,
                row.1,
                row.2,
                row.3,
                row.4,
                row.5,
                row.6
            );
            jbal.push(serde_json::json!({"item": name(*s), "made": row.0, "used": row.1, "ports": row.2, "sources": row.3, "relieved": row.4, "seeded": row.5, "now": row.6}));
        }
        js.insert("balance".into(), serde_json::Value::Array(jbal));

        // 7. leaks: what ports and relief exits took of an item while machines stood short of it
        let _ = writeln!(out, "== leaks: items ports or relief took while machines stood short of them (machines short, a snapshot's mean)");
        let targets: HashSet<Sig> = w
            .machines
            .iter()
            .filter(|m| m.target)
            .filter_map(|m| m.recipe)
            .flat_map(|r| w.recipes[r].products.iter().map(|p| p.sig))
            .collect();
        let n_snap = self.loop_stock.len().max(1) as f64;
        let mut lk: Vec<(i64, Sig)> = vec![];
        for (&sg, &n) in self.short_of.iter() {
            if targets.contains(&sg) || n == 0 {
                continue;
            }
            let gone = inv_get(&taken, sg) + inv_get(&w.relieved, sg);
            if gone > 0 {
                lk.push((gone, sg));
            }
        }
        lk.sort_by_key(|a| std::cmp::Reverse(a.0));
        let mut jlk = vec![];
        for &(_, sg) in lk.iter().take(25) {
            let short = *self.short_of.get(&sg).unwrap_or(&0) as f64 / n_snap;
            let _ = writeln!(
                out,
                "  {:32} ports {:6} relieved {:6} made {:8.0} machines short {:.1}",
                name(sg),
                inv_get(&taken, sg),
                inv_get(&w.relieved, sg),
                made.get(&sg).unwrap_or(&0.0),
                short
            );
            jlk.push(serde_json::json!({"item": name(sg), "ports": inv_get(&taken, sg), "relieved": inv_get(&w.relieved, sg), "made": made.get(&sg).unwrap_or(&0.0), "short": short}));
        }
        js.insert("leaks".into(), serde_json::Value::Array(jlk));

        // 8. short while its item queues past it: a machine starved of an item that stands on its own belt further on
        let _ = writeln!(out, "== queued past a short machine (an item queues on its belt past the point the machine picks at; snapshots)");
        let mut qp: Vec<(&(usize, Sig), &(u32, i64, Vec<usize>))> = self.queued_past.iter().collect();
        qp.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(b.1 .1.cmp(&a.1 .1)).then(a.0.cmp(b.0)));
        let mut jqp = vec![];
        for (&(mi, sg), (k, most, users)) in qp.iter().take(25) {
            let m = &w.machines[mi];
            let us: Vec<String> =
                users.iter().take(4).map(|&u| format!("#{} [{}]", w.machines[u].id, rname(&w.machines[u]))).collect();
            let held = *self.queued_at.get(&(mi, sg)).unwrap_or(&0);
            let note = if held > 0 {
                format!(" (in {} of them on its own pickup belt too: its inserter held)", held)
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "  #{} [{}] short of {} in {} snapshots, up to {} queued past it{}; further users {}",
                m.id,
                rname(m),
                name(sg),
                k,
                most,
                note,
                us.join(", ")
            );
            jqp.push(serde_json::json!({"id": m.id, "recipe": rname(m), "item": name(sg), "snapshots": k, "most": most, "users": users.iter().map(|&u| w.machines[u].id).collect::<Vec<_>>()}));
        }
        js.insert("queued_past".into(), serde_json::Value::Array(jqp));
        let _ = total_ticks;
        (out, serde_json::Value::Object(js))
    }
}

/// From the target makers down: what each machine stands short of now, and that item's makers (depth-limited).
pub fn chain(w: &World, cells: &Cells, max_depth: usize) -> String {
    let mut out = String::new();
    // (each machine's flow cell: its current decision is printed beside the status)
    let cell_of: HashMap<usize, usize> = w
        .machines
        .iter()
        .enumerate()
        .filter_map(|(mi, m)| {
            cells
                .rt
                .iter()
                .position(|c| {
                    m.conn.red.is_some()
                        && w.combinators[c.comb].conn.in_red == m.conn.red
                        && c.program.as_deref() == Some("flow")
                })
                .map(|ci| (mi, ci))
        })
        .collect();
    let mut makers: HashMap<Sig, Vec<usize>> = HashMap::default();
    for (mi, m) in w.machines.iter().enumerate() {
        if let Some(r) = m.recipe {
            for p in w.recipes[r].products.iter() {
                makers.entry(p.sig).or_default().push(mi);
            }
        }
    }
    let mut seen = HashSet::default();
    let mut stack: Vec<(usize, usize)> =
        w.machines.iter().enumerate().filter(|(_, m)| m.target).map(|(i, _)| (i, 0)).collect();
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
            let have = if ing.fluid {
                m.boxes.iter().filter(|b| b.fluid == Some(ing.sig)).map(|b| b.amount).sum::<f64>()
            } else {
                inv_get(&m.input, ing.sig) as f64
            };
            if have < ing.amount {
                short.push((ing.sig, have));
            }
        }
        let fuel = m
            .burner
            .as_ref()
            .map(|b| if b.fuel.is_empty() && b.remaining <= 0.0 { " NO FUEL" } else { "" })
            .unwrap_or("");
        let why =
            cell_of.get(&mi).and_then(|&ci| cells.mem_str(ci, "why")).map(|x| format!(" ({})", x)).unwrap_or_default();
        let _ = writeln!(
            out,
            "{}#{} [{}] {:?}{}{} crafts {} short {:?}",
            "  ".repeat(d),
            m.id,
            w.recipes[r].name,
            m.status,
            why,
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
