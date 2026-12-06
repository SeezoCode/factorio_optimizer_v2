//! flow-sim: a fast model of a Factorio factory's item flow, from a model document (the in-game check's export, or
//! one built from the optimizer's layout: `flow-sim model`).
//!
//!     flow-sim <model.json[.gz]> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet]
//!     flow-sim model (--blueprint FILE | --run DIR) --params FILE [--data FILE] [--tick N] [--first-unit N] [-o OUT]
//!     flow-sim model compare A.json B.json
//!
//! The game's model is written by tools/factorio-verify (verify.py --export-model / --export-only, or live with
//! tools/flow-sim/export_live.py). A run goes from the export's tick to the end of the check's measured window (or for
//! H game hours) and reports pack crafts by game hour, the measured rate at the ports against the plan, and each
//! recipe's crafts against its plan with the statuses its machines spent their time in.

use flow_sim::diag;
use flow_sim::run::{find_programs, Options, Sim};
use flow_sim::world::*;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|a| a.as_str()) == Some("model") {
        std::process::exit(model_main(&args[2..]));
    }
    if args.len() < 2 {
        eprintln!("usage: flow-sim <model.json> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet]");
        eprintln!("       flow-sim model (--blueprint FILE | --run DIR) --params FILE [--data FILE] [--tick N] [--first-unit N] [-o OUT]");
        eprintln!("       flow-sim model compare A.json B.json");
        std::process::exit(2);
    }
    let path = args[1].clone();
    let mut o = Options::default();
    let mut programs = String::new();
    let mut report: Option<String> = None;
    let mut quiet = false;
    let mut i = 2;
    while i < args.len() {
        match args[i].as_str() {
            "--hours" => {
                o.hours = args.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            "--dt" => {
                o.dt = args.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(10);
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
                o.trace_seg = args.get(i + 1).and_then(|x| x.parse().ok());
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    if programs.is_empty() {
        // the repository's programs, next to this tool
        let exe = std::env::current_exe().unwrap();
        programs = find_programs(exe.parent().unwrap()).unwrap_or_default();
    }
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let eq = |prefix: &str| args.iter().find_map(|a| a.strip_prefix(prefix)).map(|s| s.to_string());
    // (--seed N: the inserters' shuffle and random products start from N; runs of one model with other seeds show
    // how much a result is luck)
    o.seed = opt("--seed").and_then(|x| x.parse::<u64>().ok());
    // (--set k=v[,k=v...]: settings of every flow cell, as the check's --circuit-set gives them: true/false or a number)
    if args.iter().any(|a| a == "--set") {
        for kv in opt("--set").unwrap_or_default().split(',').filter(|x| !x.is_empty()) {
            let (k, v) = kv.split_once('=').expect("--set k=v");
            let val = match v {
                "true" => serde_json::Value::Bool(true),
                "false" => serde_json::Value::Bool(false),
                _ => serde_json::json!(v.parse::<f64>().expect("--set: true, false or a number")),
            };
            o.set.push((k.to_string(), val));
        }
    }
    o.seed_through = flag("--seed-through");
    o.seed_stop_s = eq("--seed-stop=").map(|s| s.parse::<f64>().expect("--seed-stop=seconds"));
    o.kit_through = flag("--kit-through");
    o.kit_after_s = eq("--kit-after=").map(|s| s.parse::<f64>().expect("--kit-after=seconds"));
    if args.iter().any(|a| a == "--tank") {
        for kv in opt("--tank").unwrap_or_default().split(',') {
            let Some((name, cap)) = kv.split_once('=') else { continue };
            o.tanks.push((name.to_string(), cap.parse().expect("--tank fluid=capacity")));
        }
    }
    o.loop_belts_box = eq("--loop-belts-box=").map(|v| {
        let f: Vec<f64> = v.split(',').map(|x| x.parse().expect("--loop-belts-box=x0,y0,x1,y1")).collect();
        (f[0], f[1], f[2], f[3])
    });
    o.loop_belts = flag("--loop-belts");
    o.native = flag("--native");
    if args.iter().any(|a| a == "--trace-until") {
        o.trace_until_h = Some(opt("--trace-until").and_then(|x| x.parse::<f64>().ok()).unwrap_or(1.0));
    }
    o.trace_signal = opt("--trace-signal");
    if args.iter().any(|a| a == "--trace-machine") {
        o.trace_machine = Some(opt("--trace-machine").and_then(|x| x.parse().ok()).unwrap_or(0));
    }
    o.diagnose = flag("--diagnose");
    o.diagnose_every_h = opt("--diagnose-every").and_then(|x| x.parse::<f64>().ok());
    o.series_every_s = opt("--series").and_then(|x| x.parse::<u64>().ok());
    o.mseries_every = opt("--mseries").and_then(|x| x.parse::<u64>().ok());

    let t_load = Instant::now();
    let model = flow_sim::json::read_file(std::path::Path::new(&path)).expect("read the model");
    let mut sim = Sim::new(&model, &programs, &o);
    drop(model);
    for (always, note) in sim.notes.iter() {
        if *always || !quiet {
            eprintln!("{}", note);
        }
    }
    let (t0, end) = (sim.t0, sim.end);
    if !quiet {
        let w = &sim.w;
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
            sim.cells.rt.len(),
            w.nets.len(),
            w.tick0,
            end,
            sim.m_from,
            sim.m_to
        );
    }
    // (--chain-every H: the target's chain of shortages every H game hours)
    let chain_every: u64 = opt("--chain-every")
        .and_then(|x| x.parse::<f64>().ok())
        .map(|h| (h * 216000.0) as u64)
        .unwrap_or(u64::MAX / 4)
        .max(600);
    let mut next_chain = t0.saturating_add(chain_every);
    let mut last_report = Instant::now();
    while !sim.finished() {
        if sim.w.tick >= next_chain {
            println!("-- chain at game hour {:.2}", sim.game_hour());
            print!("{}", diag::chain(&sim.w, &sim.cells, 7));
            next_chain += chain_every;
        }
        sim.step();
        if !quiet && last_report.elapsed().as_secs_f64() > 10.0 {
            last_report = Instant::now();
            eprintln!(
                "  game hour {:.2}: pack crafts by hour {:?} ({:.1}x real time)",
                sim.game_hour(),
                sim.by_hour,
                sim.speed()
            );
        }
    }
    sim.finish();
    if !quiet {
        let p = sim.prof;
        eprintln!(
            "time: nets {:.1}s, count+conditions {:.1}s, cells {:.1}s, deciders+ports+relief+fluids+machines {:.1}s, inserters {:.1}s, belts {:.1}s",
            p[0], p[1], p[2], p[3], p[4], p[5]
        );
    }
    if flag("--chain") {
        print!("{}", diag::chain(&sim.w, &sim.cells, 9));
    }
    extras(&args, &mut sim);
    let rep = sim.report();
    let js = rep.to_json();
    if let Some(r) = &report {
        std::fs::write(r, serde_json::to_string_pretty(&js).unwrap()).unwrap();
    }
    println!("pack crafts by game hour: {:?}", rep.by_hour);
    for (k, v) in rep.ports.iter() {
        println!("port {}: {} items, {:.4}/s of {:.4}/s planned ({:.1}%)", k, v.items, v.rate, v.planned, v.pct);
    }
    let errs = rep.cells.errors;
    println!(
        "cells: {} runs, {} errors{}",
        rep.cells.runs,
        errs,
        rep.cells.first_error.clone().map(|e| format!(" (first: {})", e)).unwrap_or_default()
    );
    let secs = rep.seconds;
    println!(
        "{} game seconds in {:.1} s ({:.0}x real time); {}",
        (end - sim.w.tick0) / 60,
        secs,
        ((end - sim.w.tick0) as f64 / 60.0) / secs,
        if rep.pass { "PASS" } else { "FAIL" }
    );
}

/// The binary's views of the end state: --where, --flow, --belt, --dump.
fn extras(args: &[String], sim: &mut Sim) {
    let w = &mut sim.w;
    let cells = &sim.cells;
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
                    rows.push((
                        n,
                        format!(
                            "machine M{} #{} {} [{}] in {} out {}",
                            mi,
                            m.id,
                            m.name,
                            m.recipe.map(|r| w.recipes[r].name.clone()).unwrap_or_default(),
                            inv_get(&m.input, sig),
                            inv_get(&m.output, sig)
                        ),
                    ));
                }
            }
            for (pi, p) in w.belts.paths.iter().enumerate() {
                let n = p.items.iter().filter(|x| x.0 == sig).count() as i64;
                if n > 0 {
                    let ents: Vec<u64> = w
                        .belts
                        .ents
                        .iter()
                        .filter(|b| b.lanes.iter().any(|l| l.map(|x| x.0 == pi).unwrap_or(false)))
                        .map(|b| b.id)
                        .collect();
                    let others = p.items.len() as i64 - n;
                    rows.push((
                        n,
                        format!(
                            "belt path P{} len {:.1} ({} items of others) belts {:?}..{:?} exit {:?}",
                            pi,
                            p.len,
                            others,
                            ents.first(),
                            ents.last(),
                            p.exit
                        ),
                    ));
                }
            }
            for (ci, c) in w.containers.iter().enumerate() {
                let n = inv_get(&c.inv, sig);
                if n > 0 {
                    rows.push((n, format!("chest C{} #{} {}", ci, c.id, c.name)));
                }
            }
            let hands: i64 = w.inserters.iter().filter_map(|x| x.hand).filter(|h| h.0 == sig).map(|h| h.1).sum();
            rows.sort_by_key(|a| std::cmp::Reverse(a.0));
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
            let txt = v
                .iter()
                .take(4)
                .map(|(k, x)| format!("{} {:.0}%", k, 100.0 * **x as f64 / n as f64))
                .collect::<Vec<_>>()
                .join(", ");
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
                let best =
                    (0..8).max_by(|a, b| m.status_ticks[*a].partial_cmp(&m.status_ticks[*b]).unwrap()).unwrap_or(0);
                let st = format!(
                    "{} {:.0}%; cell: {}",
                    STATUSES[best].name(),
                    100.0 * m.status_ticks[best] / tot,
                    why_of.get(&mi).map(|x| x.as_str()).unwrap_or("none")
                );
                for p in rec.products.iter().filter(|p| p.sig == si || p.sig == sf) {
                    let amt =
                        (if p.amount > 0.0 { p.amount } else { (p.amount_min + p.amount_max) / 2.0 }) * p.probability;
                    let k = amt * (1.0 + m.prod * (1.0 - p.ignored_by_productivity.min(1.0)));
                    mk_plan += plan_c * k;
                    mk_run += run_c * k;
                    rows.push((
                        true,
                        format!(
                            "make #{} [{}] {:.4}/s of {:.4}/s planned ({:.0}%), {}",
                            m.id,
                            rec.name,
                            run_c * k,
                            plan_c * k,
                            if plan_c > 0.0 { 100.0 * run_c / plan_c } else { 0.0 },
                            st
                        ),
                    ));
                }
                for g in rec.ingredients.iter().filter(|g| g.sig == si || g.sig == sf) {
                    us_plan += plan_c * g.amount;
                    us_run += run_c * g.amount;
                    rows.push((
                        false,
                        format!(
                            "use  #{} [{}] {:.4}/s of {:.4}/s planned ({:.0}%), {}",
                            m.id,
                            rec.name,
                            run_c * g.amount,
                            plan_c * g.amount,
                            if plan_c > 0.0 { 100.0 * run_c / plan_c } else { 0.0 },
                            st
                        ),
                    ));
                }
            }
            println!(
                "flow {} over {:.1} h: made {:.4}/s of {:.4}/s planned, used {:.4}/s of {:.4}/s planned",
                name,
                run_s / 3600.0,
                mk_run,
                mk_plan,
                us_run,
                us_plan
            );
            rows.sort_by_key(|a| std::cmp::Reverse(a.0));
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
            println!(
                "belt #{} {} at {:?} dir {} lanes {:?} enable {:?} stopped {}",
                id,
                b.kind,
                b.pos,
                b.dir,
                b.lanes,
                b.enable.is_some(),
                b.stopped
            );
            for l in b.lanes.iter().flatten() {
                let p = &w.belts.paths[l.0];
                let its: Vec<String> = p.items.iter().map(|(s, q)| format!("{}@{:.2}", w.sig.bare(*s), q)).collect();
                println!(
                    "  path P{} len {:.2} exit {:?} moving {} gate {:?}: {}",
                    l.0,
                    p.len,
                    p.exit,
                    p.moving,
                    p.gate,
                    its.join(" ")
                );
            }
        }
    }
    if args.iter().any(|a| a == "--dump") {
        for (mi, m) in w.machines.iter().enumerate() {
            let rn = m.recipe.map(|r| w.recipes[r].name.clone()).unwrap_or_default();
            let inp: Vec<String> = m.input.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect();
            let outp: Vec<String> = m.output.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect();
            let bx: Vec<String> = m
                .boxes
                .iter()
                .map(|b| {
                    format!(
                        "{:?}:{}={:.0}/{:.0}",
                        b.kind,
                        b.fluid.map(|f| w.sig.bare(f).to_string()).unwrap_or("-".into()),
                        b.amount,
                        b.cap
                    )
                })
                .collect();
            let fuel = m
                .burner
                .as_ref()
                .map(|b| {
                    format!(
                        " fuel {:?} rem {:.0}",
                        b.fuel.iter().map(|(k, v)| format!("{}={}", w.sig.bare(*k), v)).collect::<Vec<_>>(),
                        b.remaining
                    )
                })
                .unwrap_or_default();
            println!(
                "M{} {} [{}] {:?} off_cb={} crafts {} prog {:.2} in {:?} out {:?} boxes {:?}{}",
                mi, m.name, rn, m.status, m.disabled_cb, m.finished, m.progress, inp, outp, bx, fuel
            );
        }
        for (si, sg) in w.segments.iter().enumerate() {
            println!(
                "S{} id {} {}={:.0}/{:.0} src {:?}",
                si,
                sg.id,
                sg.fluid.map(|f| w.sig.bare(f).to_string()).unwrap_or("-".into()),
                sg.amount,
                sg.cap,
                sg.source.map(|x| w.sig.bare(x.0).to_string())
            );
        }
        for (mi, m) in w.machines.iter().enumerate() {
            for (bi, b) in m.boxes.iter().enumerate() {
                println!("L M{}.{} {:?} links {:?}", mi, bi, b.kind, b.links);
            }
        }
        for (ii, ins) in w.inserters.iter().enumerate() {
            if ins.disabled_cb || ins.hand.is_some() || args.iter().any(|a| a == "--dump-all") {
                println!(
                    "I{} #{} {:?} -> {:?} phase {:?} hand {:?} off_cb={} picked {}",
                    ii,
                    ins.id,
                    ins.pickup,
                    ins.drop,
                    ins.phase,
                    ins.hand.map(|h| (w.sig.bare(h.0).to_string(), h.1)),
                    ins.disabled_cb,
                    ins.picked
                );
            }
        }
    }
}

/// `flow-sim model`: the model document of a blueprint, built without the game (see flow_sim::model).
fn model_main(args: &[String]) -> i32 {
    match flow_sim::model::cli(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("flow-sim model: {e:#}");
            1
        }
    }
}
