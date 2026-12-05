//! One block searched by itself, for the reshape and merge phases: its lines and trials go to its folder (log.txt,
//! attempts.tsv) and to the event log, each better layout to `<dir>/result` (so the page shows it as it improves), and
//! a stop sent to the phase ends it.

use super::Ctx;
use crate::results::{write_result, ResultInput};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::RootData;
use fo_core::place::placement::Placement;
use fo_core::plan::ProductionPlan;
use fo_core::search::{port_manifest, Search, SearchControl, SearchEvent, TrialResult, ATTEMPTS_HEADER};
use fo_core::util::fmt::fixed;
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

/// The search running now, so that a stop reaches it.
#[derive(Default)]
pub struct Current(Mutex<Option<Arc<SearchControl>>>);

impl Current {
    pub fn stop(&self) {
        if let Some(c) = self.0.lock().unwrap().as_ref() {
            c.stop();
        }
    }
}

/// What to search: the block's plan with [config] (a block configuration: budget, aspect, start size), from
/// [start_from] (a warm placement) or [initial] (a layout to refine).
pub struct BlockSearch<'a> {
    pub config: &'a RunConfiguration,
    pub plan: &'a ProductionPlan,
    /// Its folder: log.txt, attempts.tsv, plan.json, result/.
    pub dir: &'a Path,
    /// A short name for the event log ("r3", "m2+5").
    pub label: &'a str,
    /// What its layouts are called on the page ("block 3 reshaped").
    pub what: &'a str,
    pub start_from: Option<Placement>,
    pub initial: Option<TrialResult>,
}

/// Runs [s] until its budget is spent, it is done, or the phase is stopped; the best layout, if any.
pub fn search_block(
    ctx: &Ctx,
    data: &RootData,
    tuning: &Tuning,
    current: &Current,
    s: BlockSearch<'_>,
) -> Option<TrialResult> {
    if ctx.stopped() {
        return None;
    }
    let _ = std::fs::create_dir_all(s.dir);
    let _ = s.plan.write(&s.dir.join("plan.json"));
    let attempts = s.dir.join("attempts.tsv");
    if !attempts.exists() {
        let _ = std::fs::write(&attempts, format!("{ATTEMPTS_HEADER}\n"));
    }
    let open = |f: &str| OpenOptions::new().create(true).append(true).open(s.dir.join(f)).ok();
    let files = Mutex::new((open("log.txt"), open("attempts.tsv")));
    let rel = s.dir.strip_prefix(&ctx.run.root).unwrap_or(s.dir).join("result/layout.json");
    let observer = |ev: SearchEvent<'_>| match ev {
        SearchEvent::Say(line) => {
            if let Some(f) = files.lock().unwrap().0.as_mut() {
                let _ = writeln!(f, "{line}");
            }
            ctx.log.emit("say", json!({ "text": line, "job": s.label }));
        }
        SearchEvent::Trial { row, .. } => {
            if let Some(f) = files.lock().unwrap().1.as_mut() {
                let _ = writeln!(f, "{row}");
            }
            let fields: serde_json::Map<String, Value> =
                ATTEMPTS_HEADER.split('\t').zip(row.split('\t')).map(|(k, v)| (k.to_string(), json!(v))).collect();
            ctx.log.emit("trial", json!({ "job": s.label, "row": fields }));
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
                title: format!("{}: #{n} {}x{} score {} seed {}", s.what, t.w, t.h, fixed(t.score, 1), t.seed),
                score: t.score,
            };
            match write_result(&s.dir.join("result"), data, s.config, s.plan, &input) {
                Ok(_) => ctx.log.emit(
                    "layout",
                    json!({ "what": s.what, "file": rel.to_string_lossy(), "w": t.w, "h": t.h, "score": t.score }),
                ),
                Err(e) => ctx.say(&format!("{}: writing its files failed: {e:#}", s.what)),
            }
        }
        SearchEvent::Stage { .. } => {}
    };
    let mut search = Search::new(data, s.config, tuning, s.plan, &observer, s.start_from, s.initial, None);
    *current.0.lock().unwrap() = Some(search.control());
    // (A stop that came between the check above and now.)
    if ctx.stopped() {
        current.stop();
    }
    let res = search.run();
    *current.0.lock().unwrap() = None;
    res.best
}
