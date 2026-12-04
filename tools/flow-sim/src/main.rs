//! flow-sim: a fast model of a Factorio factory's item flow, from the in-game check's export.
//!
//!     flow-sim <model.json> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet]
//!
//! The model is written by tools/factorio-verify (verify.py --export-model / --export-only, or live with
//! tools/flow-sim/export_live.py). It runs from the export's tick to the end of the check's measured window (or for H
//! game hours) and reports pack crafts by game hour, the measured rate at the ports against the plan, and each
//! recipe's crafts against its plan with the statuses its machines spent their time in.

mod belts;
mod cells;
mod diag;
mod load;
mod native;
mod sim;
mod step;
mod world;

use std::time::Instant;
use world::*;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: flow-sim <model.json> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet]");
        std::process::exit(2);
    }
    let path = args[1].clone();
    let mut hours: Option<f64> = None;
    let mut dt: u64 = 10;
    let mut programs = String::new();
    let mut report: Option<String> = None;
    let mut quiet = false;
    let mut trace_seg: Option<i64> = None;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--hours" => {
                hours = args.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            "--dt" => {
                dt = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(10);
                i += 1;
            }
            "--programs" => {
                programs = args.get(i + 1).cloned().unwrap_or_default();
                i += 1;
            }
            "--report" => {
                report = args.get(i + 1).cloned();
                i += 1;
            }
            "--quiet" => quiet = true,
            "--trace-seg" => {
                trace_seg = args.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if programs.is_empty() {
        // the repository's programs, next to this tool
        let exe = std::env::current_exe().unwrap();
        let mut d = exe.parent().unwrap().to_path_buf();
        for _ in 0..6 {
            let cand = d.join("tools/flow-combinator/programs");
            if cand.exists() {
                programs = cand.to_string_lossy().to_string();
                break;
            }
            let cand2 = d.join("../flow-combinator/programs");
            if cand2.exists() {
                programs = cand2.to_string_lossy().to_string();
                break;
            }
            if !d.pop() {
                break;
            }
        }
    }
    let t_load = Instant::now();
    let mut w = load::load(&path, &programs);
    // (--seed N: the inserters' shuffle and random products start from N; runs of one model with other seeds show
    // how much a result is luck)
    if let Some(sd) = args.iter().position(|a| a == "--seed").and_then(|i| args.get(i + 1)).and_then(|x| x.parse::<u64>().ok()) {
        w.rng = sd.wrapping_mul(0x9E3779B97F4A7C15).max(1);
    }
    let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let t0 = raw.get("t0").and_then(|x| x.as_u64()).unwrap_or(w.tick0);
    let warm = raw.get("warmup").and_then(|x| x.as_u64()).unwrap_or(7200 * 60);
    let meas = raw.get("measure").and_then(|x| x.as_u64()).unwrap_or(36000 * 60);
    let m_from = t0 + warm;
    let m_to = m_from + meas;
    let end = match hours {
        Some(h) => w.tick0 + (h * 216000.0) as u64,
        None => m_to,
    };
    // targets and their planned rates
    let mut targets: Vec<Sig> = vec![];
    let mut target_rate: HashMap<Sig, f64> = HashMap::default();
    for t in load::arr(w.params.get("targets")) {
        if let Some(n) = t.as_str() {
            let s = w.sig.item(n);
            targets.push(s);
            if let Some(r) = w.params.get("sink_rates").and_then(|x| x.get(n)).and_then(|x| x.as_f64()) {
                target_rate.insert(s, r);
            }
        }
    }
    for m in w.machines.iter_mut() {
        if let Some(r) = m.recipe {
            if w.recipes[r].products.iter().any(|p| targets.contains(&p.sig)) {
                m.target = true;
            }
        }
    }
    w.target_items = targets.clone();
    // (--set k=v[,k=v...]: settings of every flow cell, as the check's --circuit-set gives them: true/false or a number)
    if let Some(i) = args.iter().position(|a| a == "--set") {
        for kv in args.get(i + 1).map(|x| x.as_str()).unwrap_or("").split(',').filter(|x| !x.is_empty()) {
            let (k, v) = kv.split_once('=').expect("--set k=v");
            let val = match v {
                "true" => serde_json::Value::Bool(true),
                "false" => serde_json::Value::Bool(false),
                _ => serde_json::json!(v.parse::<f64>().expect("--set: true, false or a number")),
            };
            for c in w.cells.iter_mut() {
                if c.cfg.get("program").and_then(|x| x.as_str()) == Some("flow") {
                    if let Some(serde_json::Value::Object(p)) = c.cfg.get_mut("params") {
                        p.insert(k.to_string(), val.clone());
                    }
                }
            }
        }
    }
    if args.iter().any(|a| a == "--seed-through") {
        w.seed_through = true;
        w.seed_stop = u64::MAX / 4;
        if !quiet {
            eprintln!("seed-through: loop starters while measuring too, no seed-stop");
        }
    }
    // (--seed-stop=S: loop starters in the first S game seconds only, as a check run with --seed-stop S and without
    // --seed-through: runs the export of a check at level L1s as level L1c)
    if let Some(s) = args.iter().find_map(|a| a.strip_prefix("--seed-stop=")) {
        w.seed_through = false;
        w.seed_stop = (s.parse::<f64>().expect("--seed-stop=seconds") * 60.0) as u64;
        if !quiet {
            eprintln!("seed-stop: loop starters in the first {s} s only");
        }
    }
    // (--seed-stop=S runs an L1s export as L1c, whose carrier kit is the warm-up's only: the kit through the run then
    // only with --kit-through)
    let as_l1c = args.iter().any(|a| a.starts_with("--seed-stop="));
    if args.iter().any(|a| a == "--kit-through") || (!as_l1c && w.params.get("carrier_kit").and_then(|v| v.as_str()) == Some("run")) {
        w.kit_through = true;
        if !quiet {
            eprintln!("kit-through: the carrier kit through the run");
        }
    }
    // (--kit-after=S, or the check's params.kit_after_s: the kit hands in after a machine stood short of a carrier S
    // seconds, not 120)
    if let Some(s) = args.iter().find_map(|a| a.strip_prefix("--kit-after=")).map(|s| s.parse::<f64>().expect("--kit-after=seconds"))
        .or_else(|| w.params.get("kit_after_s").and_then(|v| v.as_f64()))
    {
        w.kit_after = Some((s * 60.0) as u64);
        if !quiet {
            eprintln!("kit-after: the kit hands in after {s} s short");
        }
    }
    // (--tank neutron=25000,...: model experiment, a storage tank of that capacity on each pipe segment of the fluid)
    if let Some(i) = args.iter().position(|a| a == "--tank") {
        for kv in args.get(i + 1).cloned().unwrap_or_default().split(',') {
            let Some((name, cap)) = kv.split_once('=') else { continue };
            let cap: f64 = cap.parse().expect("--tank fluid=capacity");
            let sig = w.sig.fluid(name);
            let mut segs: Vec<usize> = (0..w.segments.len()).filter(|&k| w.segments[k].fluid == Some(sig)).collect();
            for m in w.machines.iter() {
                for b in m.boxes.iter() {
                    if b.filter == Some(sig) || b.fluid == Some(sig) {
                        if let Some(k) = b.member {
                            segs.push(k);
                        }
                        for l in b.links.iter() {
                            if let world::FLink::Segment(k) = l {
                                segs.push(*k);
                            }
                        }
                    }
                }
            }
            segs.sort();
            segs.dedup();
            for &k in segs.iter() {
                w.segments[k].cap += cap;
            }
            if !quiet {
                eprintln!("tank: {} on {} {} segments", cap, segs.len(), name);
            }
        }
    }
    let lbox = args.iter().find_map(|a| a.strip_prefix("--loop-belts-box=")).map(|v| {
        let f: Vec<f64> = v.split(',').map(|x| x.parse().expect("--loop-belts-box=x0,y0,x1,y1")).collect();
        (f[0], f[1], f[2], f[3])
    });
    if args.iter().any(|a| a == "--loop-belts") || lbox.is_some() {
        let k = w.belts.loop_dead_ends_in(lbox);
        if !quiet {
            eprintln!("loop-belts: {} belt ends closed into loops", k);
        }
    }
    let native = args.iter().any(|a| a == "--native");
    let mut cells = cells::Cells::new(&mut w, &programs, native);
    if native && !quiet {
        eprintln!("native flow program: {} of {} cells", cells.native_cells, cells.rt.len());
    }
    if let Some(i) = args.iter().position(|a| a == "--trace-until") {
        cells.trace_until = (args.get(i + 1).and_then(|x| x.parse::<f64>().ok()).unwrap_or(1.0) * 216000.0) as u64;
    }
    if let Some(i) = args.iter().position(|a| a == "--trace-signal") {
        cells.trace_sig = args.get(i + 1).cloned();
    }
    if let Some(i) = args.iter().position(|a| a == "--trace-machine") {
        // the combinator of machine index N: the cell whose red network is the machine's
        // (a machine's index, or its entity id in the model)
        let n: usize = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(0);
        let mi = w.machines.iter().position(|m| m.id == n as u64).unwrap_or(n);
        let red = w.machines[mi].conn.red;
        cells.trace = cells.rt.iter().find(|c| w.combinators[c.comb].conn.in_red == red && red.is_some() && c.program.as_deref() == Some("flow")).map(|c| c.comb);
        eprintln!("tracing machine {} cell {:?}", mi, cells.trace);
    }
    if !quiet {
        eprintln!(
            "loaded {} in {:.1}s: {} machines, {} inserters, {} belts in {} paths, {} splitters, {} loaders, {} containers, {} segments, {} valves, {} combinators ({} cells), {} networks; from tick {} to {} (measure {}..{})",
            path,
            t_load.elapsed().as_secs_f64(),
            w.machines.len(),
            w.inserters.len(),
            w.belts.ents.len(),
            w.belts.paths.len(),
            w.belts.splitters.len(),
            w.belts.loaders.len(),
            w.containers.len(),
            w.segments.len(),
            w.valves.len(),
            w.combinators.len(),
            cells.rt.len(),
            w.nets.len(),
            w.tick0,
            end,
            m_from,
            m_to
        );
    }
    let t_run = Instant::now();
    let mut by_hour: Vec<u64> = vec![];
    let mut last_report = Instant::now();
    let dtf = dt as f64;
    let mut measured_start_crafts: Option<Vec<u64>> = None;
    let mut prof = [0f64; 6];
    let mut timeline: Vec<serde_json::Value> = vec![];
    let mut next_hour = t0 + ((w.tick.saturating_sub(t0)) / 216000 + 1) * 216000;
    // (--diagnose: hourly snapshots and a report at the end; --diagnose-every H for denser snapshots)
    let diagnose = args.iter().any(|a| a == "--diagnose");
    let mut dg = if diagnose { Some(diag::Diag::new(&w)) } else { None };
    cells.keep_strings = diagnose;
    let diag_every: u64 = args.iter().position(|a| a == "--diagnose-every").and_then(|i| args.get(i + 1)).and_then(|x| x.parse::<f64>().ok()).map(|h| (h * 216000.0) as u64).unwrap_or(216000).max(600);
    let mut next_diag = t0 + diag_every;
    // (--chain-every H: the target's chain of shortages every H game hours)
    let chain_every: u64 = args.iter().position(|a| a == "--chain-every").and_then(|i| args.get(i + 1)).and_then(|x| x.parse::<f64>().ok()).map(|h| (h * 216000.0) as u64).unwrap_or(u64::MAX / 4).max(600);
    let mut next_chain = t0.saturating_add(chain_every);
    // (--series N: crafts by recipe every N game seconds, for series.py against a sampled game)
    let series_every: Option<u64> = args.iter().position(|a| a == "--series").and_then(|i| args.get(i + 1)).and_then(|x| x.parse::<u64>().ok()).map(|x| x * 60);
    let mut series: Vec<serde_json::Value> = vec![];
    let mut next_series = series_every.map(|e| t0 + e).unwrap_or(u64::MAX);
    // (--mseries N: every machine's crafts, status and its cell's decision every N ticks, for the first 6000 ticks:
    // tools/flow-sim/mseries.py against the game's recall_start.lua)
    let mseries_every: Option<u64> = args.iter().position(|a| a == "--mseries").and_then(|i| args.get(i + 1)).and_then(|x| x.parse::<u64>().ok());
    let mut mseries: Vec<String> = vec![];
    let mut next_ms = mseries_every.map(|e| t0 + e).unwrap_or(u64::MAX);
    let cell_of_machine: Vec<Option<usize>> = w.machines.iter().map(|m| {
        cells.rt.iter().position(|c| m.conn.red.is_some() && w.combinators[c.comb].conn.in_red == m.conn.red && c.program.as_deref() == Some("flow"))
    }).collect();
    while w.tick < end {
        if w.tick >= next_chain {
            println!("-- chain at game hour {:.2}", (w.tick - t0) as f64 / 216000.0);
            print!("{}", diag::chain(&w, &cells, 7));
            next_chain += chain_every;
        }
        if w.tick >= next_diag {
            if let Some(d) = dg.as_mut() {
                cells.sync_why();
                d.snapshot(&w, &cells, (w.tick - t0) as f64 / 216000.0);
            }
            next_diag += diag_every;
        }
        if w.tick >= next_ms && w.tick <= t0 + 6000 {
            let mut row = vec![format!("{}", w.tick - t0)];
            for (mi, m) in w.machines.iter().enumerate() {
                let on = match cell_of_machine[mi] {
                    Some(ci) => if cells.mem_bool(ci, "on").unwrap_or(false) { "1" } else { "0" },
                    None => "-",
                };
                row.push(format!("{}:{}:{}:{}", m.id, m.finished, m.status.name(), on));
            }
            mseries.push(row.join(" "));
            next_ms += mseries_every.unwrap();
        }
        if w.tick >= next_series {
            let mut pf = serde_json::Map::new();
            for m in w.machines.iter() {
                if let Some(r) = m.recipe {
                    let e = pf.entry(w.recipes[r].name.clone()).or_insert(serde_json::json!(0));
                    *e = serde_json::json!(e.as_u64().unwrap_or(0) + m.finished);
                }
            }
            series.push(serde_json::json!({"t": w.tick - t0, "pf": pf}));
            next_series += series_every.unwrap();
        }
        if w.tick >= next_hour {
            let mut pf = serde_json::Map::new();
            for m in w.machines.iter() {
                if let Some(r) = m.recipe {
                    let e = pf.entry(w.recipes[r].name.clone()).or_insert(serde_json::json!(0));
                    *e = serde_json::json!(e.as_u64().unwrap_or(0) + m.finished);
                }
            }
            timeline.push(serde_json::json!({"h": (w.tick - t0) as f64 / 216000.0, "pf": pf}));
            next_hour += 216000;
        }
        w.measuring = w.tick >= m_from && w.tick < m_to;
        if w.measuring && measured_start_crafts.is_none() {
            measured_start_crafts = Some(w.machines.iter().map(|m| m.finished).collect());
            for k in w.sinks.iter_mut() {
                k.taken_measure.clear();
            }
        }
        let t_a = Instant::now();
        w.compute_nets(dtf);
        prof[0] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        cells.count(&w, dtf);
        w.apply_conditions();
        prof[1] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        cells.run(&mut w, dt);
        prof[2] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.run_deciders();
        w.step_ports(dtf);
        if w.params.get("relief").and_then(|x| x.as_bool()).unwrap_or(false) {
            w.step_relief(w.tick.saturating_sub(dt), w.tick);
        }
        w.step_seeds(w.tick.saturating_sub(dt), w.tick);
        w.step_kit(w.tick.saturating_sub(dt), w.tick);
        w.step_fluids(dtf);
        if let Some(tid) = trace_seg {
            if let Some(si) = w.segments.iter().position(|x| x.id == tid) {
                if w.tick - w.tick0 < 3000 {
                    let mach: Vec<String> = w.machines.iter().enumerate().filter(|(_, m)| m.boxes.iter().any(|b| b.links.iter().any(|l| matches!(l, world::FLink::Segment(x) if *x == si)))).map(|(i, m)| format!("M{}:{:?}", i, m.boxes.iter().map(|b| (b.amount as i64)).collect::<Vec<_>>())).collect();
                    eprintln!("t{} seg {} {:.0} {:?}", w.tick - w.tick0, tid, w.segments[si].amount, mach);
                }
            }
        }
        let before = w.hour_crafts;
        w.step_machines(dtf);
        let made = w.hour_crafts - before;
        if trace_seg.is_some() && w.tick - w.tick0 < 3000 {
            let m = &w.machines[53];
            eprintln!("  after machines t{}: M53 {:?} crafting {} prog {:.2} fin {} boxes {:?}", w.tick - w.tick0, m.status, m.crafting, m.progress, m.finished, m.boxes.iter().map(|b| (b.amount as i64, b.fluid.map(|f| w.sig.bare(f).to_string()))).collect::<Vec<_>>());
        }
        let h = ((w.tick.saturating_sub(t0)) / 216000) as usize;
        while by_hour.len() <= h {
            by_hour.push(0);
        }
        by_hour[h] += made;
        prof[3] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.step_inserters(dtf);
        prof[4] += t_a.elapsed().as_secs_f64();
        let t_a = Instant::now();
        w.step_belts(dtf);
        prof[5] += t_a.elapsed().as_secs_f64();
        w.tick += dt;
        if !quiet && last_report.elapsed().as_secs_f64() > 10.0 {
            last_report = Instant::now();
            let gh = (w.tick - t0) as f64 / 216000.0;
            eprintln!("  game hour {:.2}: pack crafts by hour {:?} ({:.1}x real time)", gh, by_hour, ((w.tick - w.tick0) as f64 / 60.0) / t_run.elapsed().as_secs_f64());
        }
    }
    let secs = t_run.elapsed().as_secs_f64();
    cells.sync_why();
    if !quiet {
        eprintln!("time: nets {:.1}s, count+conditions {:.1}s, cells {:.1}s, deciders+ports+relief+fluids+machines {:.1}s, inserters {:.1}s, belts {:.1}s", prof[0], prof[1], prof[2], prof[3], prof[4], prof[5]);
    }
    if args.iter().any(|a| a == "--chain") {
        print!("{}", diag::chain(&w, &cells, 9));
    }
    if let Some(i) = args.iter().position(|a| a == "--where") {
        // where an item is at the end: machines, belts (by path, with the belt entity at each path's end), chests,
        // inserter hands
        // (several items: --where fish,fish-egg)
        for name in args.get(i + 1).cloned().unwrap_or_default().split(',').map(|x| x.to_string()).collect::<Vec<_>>() {
        let sig = w.sig.item(&name);
        let mut rows: Vec<(i64, String)> = vec![];
        for (mi, m) in w.machines.iter().enumerate() {
            let n = inv_get(&m.input, sig) + inv_get(&m.output, sig);
            if n > 0 {
                rows.push((n, format!("machine M{} #{} {} [{}] in {} out {}", mi, m.id, m.name, m.recipe.map(|r| w.recipes[r].name.clone()).unwrap_or_default(), inv_get(&m.input, sig), inv_get(&m.output, sig))));
            }
        }
        for (pi, p) in w.belts.paths.iter().enumerate() {
            let n = p.items.iter().filter(|x| x.0 == sig).count() as i64;
            if n > 0 {
                let ents: Vec<u64> = w.belts.ents.iter().filter(|b| b.lanes.iter().any(|l| l.map(|x| x.0 == pi).unwrap_or(false))).map(|b| b.id).collect();
                let others = p.items.len() as i64 - n;
                rows.push((n, format!("belt path P{} len {:.1} ({} items of others) belts {:?}..{:?} exit {:?}", pi, p.len, others, ents.first(), ents.last(), p.exit)));
            }
        }
        for (ci, c) in w.containers.iter().enumerate() {
            let n = inv_get(&c.inv, sig);
            if n > 0 {
                rows.push((n, format!("chest C{} #{} {}", ci, c.id, c.name)));
            }
        }
        let hands: i64 = w.inserters.iter().filter_map(|x| x.hand).filter(|h| h.0 == sig).map(|h| h.1).sum();
        rows.sort_by(|a, b| b.0.cmp(&a.0));
        let total: i64 = rows.iter().map(|r| r.0).sum::<i64>() + hands;
        println!("where {}: {} in all ({} in hands)", name, total, hands);
        for (n, r) in rows.iter().take(30) {
            println!("  {:6} {}", n, r);
        }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--flow") {
        // each maker and user of an item (or fluid) over the whole run: planned and actual rate, the share of plan, the
        // status it stood in most and its cell's usual decision (--flow ammonia,cyanic-acid)
        let run_s = ((w.tick - w.tick0) as f64 / 60.0).max(1.0);
        // (each machine's flow cell, by the red network they share: what it decided, by share of its runs)
        let mut why_of: HashMap<usize, String> = HashMap::default();
        for c in cells.rt.iter().filter(|c| c.program.as_deref() == Some("flow")) {
            let Some(red) = w.combinators[c.comb].conn.in_red else { continue };
            let n: u32 = c.why.values().sum::<u32>().max(1);
            let mut v: Vec<(&String, &u32)> = c.why.iter().collect();
            v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let txt = v.iter().take(4).map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64)).collect::<Vec<_>>().join(", ");
            for (mi, m) in w.machines.iter().enumerate() {
                if m.conn.red == Some(red) {
                    why_of.insert(mi, txt.clone());
                }
            }
        }
        for name in args.get(i + 1).cloned().unwrap_or_default().split(',').map(|x| x.to_string()).collect::<Vec<_>>() {
            let (si, sf) = (w.sig.item(&name), w.sig.fluid(&name));
            let mut rows: Vec<(bool, String)> = vec![];
            let (mut mk_plan, mut mk_run, mut us_plan, mut us_run) = (0.0, 0.0, 0.0, 0.0);
            for (mi, m) in w.machines.iter().enumerate() {
                let Some(r) = m.recipe else { continue };
                let rec = &w.recipes[r];
                let plan_c = m.plan_crafts.unwrap_or(0.0);
                let run_c = m.finished as f64 / run_s;
                let tot: f64 = m.status_ticks.iter().sum::<f64>().max(1e-9);
                let best = (0..8).max_by(|a, b| m.status_ticks[*a].partial_cmp(&m.status_ticks[*b]).unwrap()).unwrap_or(0);
                let st = format!("{} {:.0}%; cell: {}", STATUSES[best].name(), 100.0 * m.status_ticks[best] / tot, why_of.get(&mi).map(|x| x.as_str()).unwrap_or("none"));
                for p in rec.products.iter().filter(|p| p.sig == si || p.sig == sf) {
                    let amt = (if p.amount > 0.0 { p.amount } else { (p.amount_min + p.amount_max) / 2.0 }) * p.probability;
                    let k = amt * (1.0 + m.prod * (1.0 - p.ignored_by_productivity.min(1.0)));
                    mk_plan += plan_c * k;
                    mk_run += run_c * k;
                    rows.push((true, format!("make #{} [{}] {:.4}/s of {:.4}/s planned ({:.0}%), {}", m.id, rec.name, run_c * k, plan_c * k, if plan_c > 0.0 { 100.0 * run_c / plan_c } else { 0.0 }, st)));
                }
                for g in rec.ingredients.iter().filter(|g| g.sig == si || g.sig == sf) {
                    us_plan += plan_c * g.amount;
                    us_run += run_c * g.amount;
                    rows.push((false, format!("use  #{} [{}] {:.4}/s of {:.4}/s planned ({:.0}%), {}", m.id, rec.name, run_c * g.amount, plan_c * g.amount, if plan_c > 0.0 { 100.0 * run_c / plan_c } else { 0.0 }, st)));
                }
            }
            println!("flow {} over {:.1} h: made {:.4}/s of {:.4}/s planned, used {:.4}/s of {:.4}/s planned", name, run_s / 3600.0, mk_run, mk_plan, us_run, us_plan);
            rows.sort_by(|a, b| b.0.cmp(&a.0));
            for (_, r) in rows {
                println!("  {}", r);
            }
        }
    }
    if let Some(i) = args.iter().position(|a| a == "--belt") {
        // a belt entity's lanes at the end: path, offset, length, and the items of each path with positions
        let id: u64 = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(0);
        if let Some(bi) = w.belts.ents.iter().position(|b| b.id == id) {
            let b = &w.belts.ents[bi];
            println!("belt #{} {} at {:?} dir {} lanes {:?} enable {:?} stopped {}", id, b.kind, b.pos, b.dir, b.lanes, b.enable.is_some(), b.stopped);
            for l in b.lanes.iter().flatten() {
                let p = &w.belts.paths[l.0];
                let its: Vec<String> = p.items.iter().map(|(s, q)| format!("{}@{:.2}", w.sig.bare(*s), q)).collect();
                println!("  path P{} len {:.2} exit {:?} moving {} gate {:?}: {}", l.0, p.len, p.exit, p.moving, p.gate, its.join(" "));
            }
        }
    }
    if args.iter().any(|a| a == "--dump") {
        for (mi, m) in w.machines.iter().enumerate() {
            let rn = m.recipe.map(|r| w.recipes[r].name.clone()).unwrap_or_default();
            let inp: Vec<String> = m.input.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect();
            let outp: Vec<String> = m.output.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect();
            let bx: Vec<String> = m.boxes.iter().map(|b| format!("{:?}:{}={:.0}/{:.0}", b.kind, b.fluid.map(|f| w.sig.bare(f).to_string()).unwrap_or("-".into()), b.amount, b.cap)).collect();
            let fuel = m.burner.as_ref().map(|b| format!(" fuel {:?} rem {:.0}", b.fuel.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect::<Vec<_>>(), b.remaining)).unwrap_or_default();
            println!("M{} {} [{}] {:?} off_cb={} crafts {} prog {:.2} in {:?} out {:?} boxes {:?}{}", mi, m.name, rn, m.status, m.disabled_cb, m.finished, m.progress, inp, outp, bx, fuel);
        }
        for (si, sg) in w.segments.iter().enumerate() {
            println!("S{} id {} {}={:.0}/{:.0} src {:?}", si, sg.id, sg.fluid.map(|f| w.sig.bare(f).to_string()).unwrap_or("-".into()), sg.amount, sg.cap, sg.source.map(|x| w.sig.bare(x.0).to_string()));
        }
        for (mi, m) in w.machines.iter().enumerate() {
            for (bi, b) in m.boxes.iter().enumerate() {
                println!("L M{}.{} {:?} links {:?}", mi, bi, b.kind, b.links);
            }
        }
        for (ii, ins) in w.inserters.iter().enumerate() {
            if ins.disabled_cb || ins.hand.is_some() || args.iter().any(|a| a == "--dump-all") {
                println!("I{} #{} {:?} -> {:?} phase {:?} hand {:?} off_cb={} picked {}", ii, ins.id, ins.pickup, ins.drop, ins.phase, ins.hand.map(|h| (w.sig.bare(h.0).to_string(), h.1)), ins.disabled_cb, ins.picked);
            }
        }
    }
    // the report
    let mut out = serde_json::Map::new();
    out.insert("by_hour".into(), serde_json::json!(by_hour));
    out.insert("timeline".into(), serde_json::Value::Array(timeline));
    out.insert("series".into(), serde_json::Value::Array(series));
    if let Some(d) = dg.as_mut() {
        d.snapshot(&w, &cells, (w.tick - t0) as f64 / 216000.0);
        let (text, j) = d.report(&w, &cells, (w.tick - t0) as f64);
        println!("{}", text);
        out.insert("diagnose".into(), j);
    }
    out.insert("mseries".into(), serde_json::json!(mseries));
    {
        // (crafts by recipe at the end of the run, from the start: to set beside a live game at any hour)
        let mut pf = serde_json::Map::new();
        for m in w.machines.iter() {
            if let Some(r) = m.recipe {
                let e = pf.entry(w.recipes[r].name.clone()).or_insert(serde_json::json!(0));
                *e = serde_json::json!(e.as_u64().unwrap_or(0) + m.finished);
            }
        }
        out.insert("end".into(), serde_json::json!({"h": (w.tick - t0) as f64 / 216000.0, "pf": pf}));
        let named = |v: &Inv| -> serde_json::Map<String, serde_json::Value> {
            v.iter().map(|(&k, &n)| (w.sig.bare(k).to_string(), serde_json::json!(n))).collect()
        };
        out.insert("bootstrapped".into(), serde_json::Value::Object(named(&w.bootstrapped)));
        out.insert("seeded".into(), serde_json::Value::Object(named(&w.seeded)));
        let mut taken = Inv::default();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken.iter() {
                inv_add(&mut taken, a, b);
            }
        }
        out.insert("taken".into(), serde_json::Value::Object(named(&taken)));
        out.insert("relieved".into(), serde_json::Value::Object(named(&w.relieved)));
        out.insert("given".into(), serde_json::Value::Object(named(&w.given)));
        out.insert("given_measure".into(), serde_json::Value::Object(named(&w.given_measure)));
        let mut tm = Inv::default();
        for k in w.sinks.iter() {
            for (&a, &b) in k.taken_measure.iter() {
                inv_add(&mut tm, a, b);
            }
        }
        out.insert("taken_measure".into(), serde_json::Value::Object(named(&tm)));
        out.insert("voided".into(), serde_json::json!(w.voided.iter().map(|(&k, &v)| (w.sig.bare(k).to_string(), serde_json::json!(v.round()))).collect::<serde_json::Map<_, _>>()));
        out.insert("carrier_base".into(), serde_json::json!(w.carrier_base.iter().map(|&k| w.sig.bare(k).to_string()).collect::<Vec<_>>()));
    }
    let measured_s = ((end.min(m_to)).saturating_sub(m_from)) as f64 / 60.0;
    let mut ports = serde_json::Map::new();
    let mut verdict = true;
    for &t in targets.iter() {
        let got: i64 = w.sinks.iter().map(|k| inv_get(&k.taken_measure, t)).sum();
        let rate = if measured_s > 0.0 { got as f64 / measured_s } else { 0.0 };
        let plan = *target_rate.get(&t).unwrap_or(&0.0);
        let pct = if plan > 0.0 { 100.0 * rate / plan } else { 0.0 };
        if pct < 95.0 {
            verdict = false;
        }
        ports.insert(w.sig.bare(t).to_string(), serde_json::json!({"items": got, "rate": rate, "planned": plan, "pct": pct}));
    }
    out.insert("ports".into(), serde_json::Value::Object(ports));
    // recipes against plan over the measured window
    let mut recipes: HashMap<String, (f64, f64, [f64; 8], usize)> = HashMap::default();
    if let Some(start) = &measured_start_crafts {
        for (mi, m) in w.machines.iter().enumerate() {
            if let Some(r) = m.recipe {
                let made = (m.finished - start[mi]) as f64;
                let plan = m.plan_crafts.unwrap_or(0.0) * measured_s;
                let e = recipes.entry(w.recipes[r].name.clone()).or_insert((0.0, 0.0, [0.0; 8], 0));
                e.0 += made;
                e.1 += plan;
                for k in 0..8 {
                    e.2[k] += m.status_ticks[k];
                }
                e.3 += 1;
            }
        }
    }
    let mut rv: Vec<serde_json::Value> = vec![];
    let mut names: Vec<&String> = recipes.keys().collect();
    names.sort();
    for n in names {
        let (made, plan, st, cnt) = recipes[n];
        let mut best = 0;
        for k in 0..8 {
            if st[k] > st[best] {
                best = k;
            }
        }
        let tot: f64 = st.iter().sum::<f64>().max(1e-9);
        let statuses: serde_json::Map<String, serde_json::Value> = (0..8).filter(|&k| st[k] > 0.0).map(|k| (STATUSES[k].name().to_string(), serde_json::json!((1000.0 * st[k] / tot).round() / 10.0))).collect();
        rv.push(serde_json::json!({"recipe": n, "machines": cnt, "crafts": made, "planned": plan, "pct": if plan > 0.0 { 100.0 * made / plan } else { 0.0 }, "usual": STATUSES[best].name(), "statuses": statuses}));
    }
    out.insert("recipes".into(), serde_json::Value::Array(rv));
    let errs: u64 = cells.rt.iter().map(|c| c.errors).sum();
    let first_err = cells.rt.iter().find_map(|c| c.last_error.clone());
    out.insert("cells".into(), serde_json::json!({"count": cells.rt.len(), "runs": cells.runs, "errors": errs, "first_error": first_err}));
    out.insert("seconds".into(), serde_json::json!(secs));
    out.insert("game_seconds".into(), serde_json::json!((end - w.tick0) as f64 / 60.0));
    out.insert("measured_seconds".into(), serde_json::json!(measured_s));
    // Kept on to the end (verify.py): the target makers' crafts over the last quarter of the measured time (two hours
    // at least; whole hours here, as the game's hourly timeline makes it: 3 h of a 10 h window) at 80% of their plan.
    // The port alone can pass a factory that stopped, from what its belt still held.
    let measured_h = measured_s / 3600.0;
    let mut kept = serde_json::Value::Null;
    if measured_h > 0.0 {
        let span = (2.0f64).max(measured_h / 4.0).ceil().min(measured_h.floor().max(1.0)) as usize;
        let hrs = &by_hour;
        if hrs.len() >= span {
            let got: u64 = hrs[hrs.len() - span..].iter().sum();
            let want: f64 = w.machines.iter().filter(|m| m.target).map(|m| m.plan_crafts.unwrap_or(0.0)).sum::<f64>() * span as f64 * 3600.0;
            if want >= 2.0 && (got as f64) < 0.8 * want {
                verdict = false;
                println!("target makers kept on to the end only in part: {} crafts in the last {} hours, planned {:.1}", got, span, want);
            }
            kept = serde_json::json!({"hours": span, "crafts": got, "planned": want});
        }
    }
    out.insert("kept_on".into(), kept);
    out.insert("pass".into(), serde_json::json!(verdict && measured_s > 0.0));
    let js = serde_json::Value::Object(out);
    if let Some(r) = &report {
        std::fs::write(r, serde_json::to_string_pretty(&js).unwrap()).unwrap();
    }
    println!("pack crafts by game hour: {:?}", by_hour);
    for (k, v) in js["ports"].as_object().unwrap() {
        println!("port {}: {} items, {:.4}/s of {:.4}/s planned ({:.1}%)", k, v["items"], v["rate"].as_f64().unwrap(), v["planned"].as_f64().unwrap(), v["pct"].as_f64().unwrap());
    }
    println!("cells: {} runs, {} errors{}", cells.runs, errs, first_err.map(|e| format!(" (first: {})", e)).unwrap_or_default());
    println!("{} game seconds in {:.1} s ({:.0}x real time); {}", (end - w.tick0) / 60, secs, ((end - w.tick0) as f64 / 60.0) / secs, if js["pass"].as_bool().unwrap() { "PASS" } else { "FAIL" });
}
