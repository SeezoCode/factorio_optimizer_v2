//! flow-sim: a fast model of a Factorio factory's item flow, from a model document (the in-game check's export, or
//! one built from the optimizer's layout: `flow-sim model`).
//!
//!     flow-sim <model.json[.gz]> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet]
//!              [--data FILE | --no-upgrade] [run options]
//!     flow-sim model (--blueprint FILE | --run DIR) --params FILE [--data FILE] [--tick N] [--first-unit N] [-o OUT]
//!     flow-sim model compare A.json B.json
//!     flow-sim compare|replay|verdicts|series|mseries|supply|sweep|upgrade ...   (`flow-sim <tool> --help`)
//!
//! The game's model is written by tools/factorio-verify (verify.py --export-model / --export-only; a run's check
//! with `fo-check run --export-model`, or live with `fo-check export-live`). A run goes from the export's tick to the
//! end of the check's measured window (or for H game hours) and reports pack crafts by game hour, the measured rate at
//! the ports against the plan, and each recipe's crafts against its plan with the statuses its machines spent their
//! time in. An old export is upgraded as it is read (flow_sim::upgrade: the products' chances, fuel categories, the
//! flow cells' util; said on stderr): --data FILE names the game data, --no-upgrade reads it as it is.
//!
//! The tools (flow_sim::tools, ports of tools/flow-sim's scripts): compare (the model against the game on one run),
//! replay (a past run with the code of its day), verdicts (every replayed run), series and mseries (where the model
//! parts from a sampled game), supply (planned supply per belt network), sweep (rule variants over models and seeds),
//! upgrade (what an old export lacks).

use flow_sim::diag;
use flow_sim::run::{Options, Sim};
use flow_sim::tools;
use flow_sim::world::*;
use std::time::Instant;

const USAGE: &str = "usage: flow-sim <model.json> [--hours H] [--dt TICKS] [--programs DIR] [--report FILE] [--quiet] [--data FILE | --no-upgrade]
       flow-sim model (--blueprint FILE | --run DIR) --params FILE [--data FILE] [--tick N] [--first-unit N] [-o OUT]
       flow-sim model compare A.json B.json
       flow-sim compare|replay|verdicts|series|mseries|supply|sweep|upgrade ...";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sub = args.get(1).map(|a| a.as_str()).unwrap_or_default();
    if sub == "model" {
        std::process::exit(model_main(&args[2..]));
    }
    if let Some(code) = tool_main(sub, &args[2..]) {
        std::process::exit(code);
    }
    if args.len() < 2 || matches!(sub, "-h" | "--help" | "help") {
        eprintln!("{USAGE}");
        std::process::exit(2);
    }
    let path = args[1].clone();
    let rest = &args[2..];
    let o = match Options::parse_args(rest) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("flow-sim: {e}");
            std::process::exit(2);
        }
    };
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let quiet = flag("--quiet");
    let report = opt("--report");
    let programs = tools::programs(opt("--programs").as_deref());
    let data = if flag("--no-upgrade") {
        flow_sim::upgrade::Data::Off
    } else {
        opt("--data").map_or(flow_sim::upgrade::Data::Auto, |f| flow_sim::upgrade::Data::File(f.into()))
    };

    let t_load = Instant::now();
    let model = match tools::read_model(std::path::Path::new(&path), &data) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("flow-sim: {e:#}");
            std::process::exit(1);
        }
    };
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
    for l in sim.summary(&rep) {
        println!("{l}");
    }
}

/// A tool's subcommand ([sub], its arguments [args]): its exit code, or None when [sub] is not a tool.
fn tool_main(sub: &str, args: &[String]) -> Option<i32> {
    type Tool = fn(&[String], &mut dyn FnMut(&str)) -> anyhow::Result<()>;
    let (usage, go): (&str, Tool) = match sub {
        "compare" => (tools::compare::USAGE, |a, say| tools::compare::compare(&tools::compare::parse(a)?, say)),
        "replay" => (tools::replay::USAGE, |a, say| tools::replay::replay(&tools::replay::parse(a)?, say)),
        "verdicts" => (tools::verdicts::USAGE, |a, say| tools::verdicts::verdicts(&tools::verdicts::parse(a)?, say)),
        "series" => (tools::series::USAGE, |a, say| tools::series::series(&tools::series::parse(a)?, say)),
        "mseries" => (tools::series::MUSAGE, |a, say| tools::series::mseries(&tools::series::parse_m(a)?, say)),
        "supply" => (tools::supply::USAGE, |a, say| tools::supply::run(&tools::supply::parse(a)?, say)),
        "sweep" => (tools::sweep::USAGE, |a, say| tools::sweep::sweep(&tools::sweep::parse(a)?, say).map(|_| ())),
        "upgrade" => (tools::upgrade::USAGE, |a, say| tools::upgrade::upgrade(&tools::upgrade::parse(a)?, say)),
        _ => return None,
    };
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("usage: {usage}");
        return Some(0);
    }
    let mut say = |l: &str| {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{l}");
        let _ = out.flush();
    };
    match go(args, &mut say) {
        Ok(()) => Some(0),
        Err(e) => {
            eprintln!("flow-sim {sub}: {e:#}");
            Some(1)
        }
    }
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
