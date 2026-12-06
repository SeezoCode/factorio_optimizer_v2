//! The search phase (Search.kt runSearch): a job that fits one box, searched over box sizes and seeds until its time
//! budget, a stop, or the search is done. Every better layout is written to search/result as it comes and kept as
//! search/best.json (the resume format), so a stop loses nothing and the next start refines it.
//!
//! Commands: stop, limit +600|-300|3600|none.

use super::{parse_limit, Ctx, Outcome};
use crate::results::{write_result, ResultInput};
use crate::rundir::Phase;
use anyhow::Result;
use fo_core::blocks::{block_from_json, block_json};
use fo_core::search::search::TemplateFn;
use fo_core::search::{port_manifest, Search, SearchEvent, ATTEMPTS_HEADER};
use fo_core::util::fmt::fixed;
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let (mut config, tuning, data, _) = ctx.setting()?;
    let plan = ctx.plan()?;
    config.search.threads = ctx.threads(&config);
    if let Some(l) = ctx.opts.limit_s {
        config.search.time_budget_s = l;
    }
    if ctx.opts.until_stopped {
        config.search.time_budget_s = 1e7;
    }
    // search.stop_after ends the search at that many valid layouts, whatever the budget; a phase started with a time
    // limit or until stopped runs that long instead.
    if ctx.opts.limit_s.is_some() || ctx.opts.until_stopped {
        config.search.stop_after = 0;
    } else if config.search.stop_after > 0 {
        ctx.say(&format!(
            "search.stop_after {}: the search ends at its {} valid layout, not at the end of its {} s; leave \
             stop_after out of the job, or start the phase with a time limit, to search it all",
            config.search.stop_after,
            if config.search.stop_after == 1 { "first".to_string() } else { format!("{}th", config.search.stop_after) },
            fixed(config.search.time_budget_s, 0)
        ));
    }
    let dir = ctx.run.dir(Phase::Search);
    let best_file = dir.join("best.json");
    let initial = if ctx.opts.fresh {
        None
    } else {
        std::fs::read_to_string(&best_file)
            .ok()
            .and_then(|t| block_from_json(&t).ok())
            .and_then(|v| v.into_iter().next())
    };
    if let Some(r) = &initial {
        ctx.say(&format!("continuing from the saved best: {} x {} score {}", r.w, r.h, fixed(r.score, 1)));
    }
    let attempts = dir.join("attempts.tsv");
    if !attempts.exists() {
        std::fs::write(&attempts, format!("{ATTEMPTS_HEADER}\n"))?;
    }
    let attempts = Mutex::new(OpenOptions::new().append(true).open(&attempts).ok());
    let best_now: Mutex<Option<(i32, i32, f64)>> = Mutex::new(None);
    let observer = |ev: SearchEvent<'_>| match ev {
        SearchEvent::Say(line) => ctx.say(line),
        SearchEvent::Trial { row, .. } => {
            if let Some(f) = attempts.lock().unwrap().as_mut() {
                let _ = writeln!(f, "{row}");
            }
            let fields: serde_json::Map<String, Value> =
                ATTEMPTS_HEADER.split('\t').zip(row.split('\t')).map(|(k, v)| (k.to_string(), json!(v))).collect();
            ctx.log.emit("trial", json!({ "row": fields }));
        }
        SearchEvent::Improvement { n, result: t, .. } => {
            let Some(l) = &t.layout else { return };
            let input = ResultInput {
                layout: l,
                sources: if t.sources.is_empty() {
                    t.route.as_ref().map_or(&[][..], |r| &r.sources)
                } else {
                    &t.sources
                },
                outputs: if t.outputs.is_empty() {
                    t.route.as_ref().map_or(&[][..], |r| &r.outputs)
                } else {
                    &t.outputs
                },
                ports: port_manifest(t),
                blocks: None,
                notes: &t.notes,
                errors: &t.errors,
                title: format!("#{n} {}x{} score {} seed {}", t.w, t.h, fixed(t.score, 1), t.seed),
                score: t.score,
            };
            match write_result(&dir.join("result"), &data, &config, &plan, &input) {
                Ok(_) => {
                    let _ = block_json(std::slice::from_ref(t)).map(|text| std::fs::write(&best_file, text));
                    *best_now.lock().unwrap() = Some((t.w, t.h, t.score));
                    ctx.log.emit(
                        "layout",
                        json!({ "what": "search", "n": n, "file": "search/result/layout.json", "w": t.w, "h": t.h, "score": t.score }),
                    );
                }
                Err(e) => ctx.say(&format!("improvement #{n}: writing its files failed: {e:#}")),
            }
        }
        SearchEvent::Stage { .. } => {}
    };
    // A ready-made layout to start from where one fits (the job's "templates", as runSearch).
    let templates: Option<TemplateFn<'_>> = config.templates.then(|| {
        let (d, c, p) = (&*data, &config, &plan);
        Box::new(move |note: &mut dyn FnMut(String)| super::templates::layouts_noted(d, c, p, note)) as TemplateFn<'_>
    });
    let mut s = Search::new(&data, &config, &tuning, &plan, &observer, None, initial, templates);
    let control = s.control();
    let done = AtomicBool::new(false);
    let t0 = Instant::now();
    let result = std::thread::scope(|sc| {
        sc.spawn(|| {
            let mut limit = Some(control.deadline());
            let mut last_status = Instant::now() - Duration::from_secs(10);
            while !done.load(Ordering::Relaxed) {
                for c in ctx.poll() {
                    let w: Vec<&str> = c.text.split_whitespace().collect();
                    match w.as_slice() {
                        ["stop"] | ["stop", "now"] | ["quit"] => {
                            ctx.stop.store(true, Ordering::Relaxed);
                            control.stop();
                            ctx.answer(
                                &c.id,
                                true,
                                "stopping: trials under way finish their current step; the best is kept",
                            );
                        }
                        ["limit", a] => match parse_limit(a, limit) {
                            Some(l) => {
                                limit = l;
                                control.extend_to(l.unwrap_or_else(|| Instant::now() + Duration::from_secs(1 << 40)));
                                let left = l.map_or("until stopped".to_string(), |l| {
                                    format!(
                                        "{} s left",
                                        fixed(l.saturating_duration_since(Instant::now()).as_secs_f64(), 0)
                                    )
                                });
                                ctx.answer(&c.id, true, &format!("limit: {left}"));
                            }
                            None => {
                                ctx.answer(&c.id, false, &format!("limit takes +600, -300, 3600 or none (got {a})"))
                            }
                        },
                        _ => ctx.answer(&c.id, false, &format!("search takes stop or limit (got \"{}\")", c.text)),
                    }
                }
                if last_status.elapsed() >= Duration::from_secs(1) {
                    last_status = Instant::now();
                    let b = *best_now.lock().unwrap();
                    ctx.log.emit(
                        "status",
                        json!({ "status": {
                            "elapsed": t0.elapsed().as_secs_f64(),
                            "left": limit.map_or(-1.0, |l| l.saturating_duration_since(Instant::now()).as_secs_f64()),
                            "best": b.map(|(w, h, score)| json!({ "w": w, "h": h, "score": score })),
                        }}),
                    );
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let r = s.run();
        done.store(true, Ordering::Relaxed);
        r
    });
    let summary = match &result.best {
        Some(b) => format!("{} x {} score {} ({} trials)", b.w, b.h, fixed(b.score, 1), result.trials),
        None => format!("no layout found ({} trials)", result.trials),
    };
    Ok(if result.best.is_none() {
        Outcome::failed(summary)
    } else if ctx.stopped() {
        Outcome::stopped(summary)
    } else {
        Outcome::done(summary)
    })
}
