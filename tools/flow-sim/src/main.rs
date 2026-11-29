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
mod load;
mod sim;
mod step;
mod world;

use std::collections::HashMap;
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
    let mut target_rate: HashMap<Sig, f64> = HashMap::new();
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
    let mut cells = cells::Cells::new(&mut w, &programs);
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
    let mut timeline: Vec<serde_json::Value> = vec![];
    let mut next_hour = t0 + ((w.tick.saturating_sub(t0)) / 216000 + 1) * 216000;
    while w.tick < end {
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
        w.compute_nets(dtf);
        cells.count(&w, dtf);
        w.apply_conditions();
        cells.run(&mut w, dt);
        w.run_deciders();
        w.step_ports();
        w.step_fluids(dtf);
        let before = w.hour_crafts;
        w.step_machines(dtf);
        let made = w.hour_crafts - before;
        let h = ((w.tick.saturating_sub(t0)) / 216000) as usize;
        while by_hour.len() <= h {
            by_hour.push(0);
        }
        by_hour[h] += made;
        w.step_inserters(dtf);
        w.step_belts(dtf);
        w.tick += dt;
        if !quiet && last_report.elapsed().as_secs_f64() > 10.0 {
            last_report = Instant::now();
            let gh = (w.tick - t0) as f64 / 216000.0;
            eprintln!("  game hour {:.2}: pack crafts by hour {:?} ({:.1}x real time)", gh, by_hour, ((w.tick - w.tick0) as f64 / 60.0) / t_run.elapsed().as_secs_f64());
        }
    }
    let secs = t_run.elapsed().as_secs_f64();
    // the report
    let mut out = serde_json::Map::new();
    out.insert("by_hour".into(), serde_json::json!(by_hour));
    out.insert("timeline".into(), serde_json::Value::Array(timeline));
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
    let mut recipes: HashMap<String, (f64, f64, [f64; 7], usize)> = HashMap::new();
    if let Some(start) = &measured_start_crafts {
        for (mi, m) in w.machines.iter().enumerate() {
            if let Some(r) = m.recipe {
                let made = (m.finished - start[mi]) as f64;
                let plan = m.plan_crafts.unwrap_or(0.0) * measured_s;
                let e = recipes.entry(w.recipes[r].name.clone()).or_insert((0.0, 0.0, [0.0; 7], 0));
                e.0 += made;
                e.1 += plan;
                for k in 0..7 {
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
        for k in 0..7 {
            if st[k] > st[best] {
                best = k;
            }
        }
        rv.push(serde_json::json!({"recipe": n, "machines": cnt, "crafts": made, "planned": plan, "pct": if plan > 0.0 { 100.0 * made / plan } else { 0.0 }, "usual": STATUSES[best].name()}));
    }
    out.insert("recipes".into(), serde_json::Value::Array(rv));
    let errs: u64 = cells.rt.iter().map(|c| c.errors).sum();
    let first_err = cells.rt.iter().find_map(|c| c.last_error.clone());
    out.insert("cells".into(), serde_json::json!({"count": cells.rt.len(), "runs": cells.runs, "errors": errs, "first_error": first_err}));
    out.insert("seconds".into(), serde_json::json!(secs));
    out.insert("game_seconds".into(), serde_json::json!((end - w.tick0) as f64 / 60.0));
    out.insert("measured_seconds".into(), serde_json::json!(measured_s));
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
