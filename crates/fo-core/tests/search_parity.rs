//! Parity of the box-size search with the Kotlin version: whole searches of small jobs (tests/golden/searches.json.gz,
//! written by tests/golden/src/SearchDump.java) run again, on one thread with a time budget no search reaches (the
//! extra rounds end it) and the router's endgame untimed, so they repeat exactly. Compared: every progress line (times
//! taken out), every attempts.tsv row (without its two time columns), the number of trials, the improvements and the
//! best layout. A search that differs on purpose (its router or placer breaks a tie differently from Kotlin's) passes
//! while it runs as blessed (common::Blessed, tests/golden/blessed/search_parity.json).

mod common;

use common::kotlin::*;
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::plan::{prepare, ProductionPlan};
use fo_core::search::{Search, SearchEvent, ATTEMPTS_HEADER};
use serde_json::Value;
use std::sync::Mutex;
use std::time::Instant;

/// A progress line without its times: "ok in 0.4s" -> "ok in _s".
fn untimed(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if line[i..].starts_with("in ") {
            // "in " digits "." digit "s"
            let mut j = i + 3;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 3 && j + 2 < b.len() + 1 && b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(|c| c.is_ascii_digit()) && b.get(j + 2) == Some(&b's') {
                out.push_str("in _s");
                i = j + 3;
                continue;
            }
        }
        let c = line[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// An attempts.tsv row without its time columns (elapsed_s and seconds).
fn untimed_row(row: &str) -> String {
    row.split('\t').enumerate().filter(|(i, _)| *i != 0 && *i != 5).map(|(_, c)| c).collect::<Vec<_>>().join("\t")
}

fn run_case(c: &Value, blessed: &mut common::Blessed) -> Option<String> {
    let name = c["name"].as_str().unwrap();
    let base = load_root_data(c["data"].as_str().unwrap()).expect("game data");
    let text = std::fs::read_to_string(common::root().join(c["file"].as_str().unwrap())).expect("job file");
    let config0 = RunConfiguration::parse(&text).expect("job");
    let (data, config) = prepare(&base, &config0);
    let plan: ProductionPlan = serde_json::from_value(c["plan"].clone()).expect("plan");
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    let log: Mutex<Vec<String>> = Mutex::new(vec![]);
    let rows: Mutex<Vec<String>> = Mutex::new(vec![untimed_row(ATTEMPTS_HEADER)]);
    let observer = |e: SearchEvent<'_>| match e {
        SearchEvent::Say(line) => {
            // "[   12.3s] " off
            let l = line.split_once("s] ").map(|(_, r)| r).unwrap_or(line);
            log.lock().unwrap().push(untimed(l));
        }
        SearchEvent::Trial { row, .. } => rows.lock().unwrap().push(untimed_row(row)),
        _ => {}
    };
    let t0 = Instant::now();
    let r = {
        let mut search = Search::new(&data, &config, &tuning, &plan, &observer, None, None, None);
        search.untimed_endgame = true;
        search.run()
    };
    let secs = t0.elapsed().as_secs_f64();
    let klog: Vec<String> = strs(&c["log"]).unwrap().iter().map(|l| untimed(l)).collect();
    let krows: Vec<String> = strs(&c["attempts"]).unwrap();
    let kimps: Vec<(i32, i32, f64, usize, usize, usize, i64)> = c["improvements"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            (
                int(&m["w"]),
                int(&m["h"]),
                num(&m["score"]),
                m["belts"].as_u64().unwrap() as usize,
                m["undergrounds"].as_u64().unwrap() as usize,
                m["inserters"].as_u64().unwrap() as usize,
                m["seed"].as_i64().unwrap(),
            )
        })
        .collect();
    let imps: Vec<(i32, i32, f64, usize, usize, usize, i64)> =
        r.improvements.iter().map(|m| (m.w, m.h, m.score, m.belts, m.undergrounds, m.inserters, m.seed)).collect();
    let kbest = &c["best"];
    let best = r.best.as_ref().map(|b| (b.w, b.h, b.seed, b.score, b.layout.as_ref().unwrap().entities.len()));
    let kb = if kbest.is_null() {
        None
    } else {
        Some((int(&kbest["w"]), int(&kbest["h"]), kbest["seed"].as_i64().unwrap(), num(&kbest["score"]), kbest["entities"].as_u64().unwrap() as usize))
    };
    let ours_log = log.into_inner().unwrap();
    let ours_rows = rows.into_inner().unwrap();
    let d = list_diff("log", &klog, &ours_log)
        .or_else(|| list_diff("attempts", &krows, &ours_rows))
        .or_else(|| if c["trials"].as_u64().unwrap() as usize != r.trials { Some(format!("trials {} vs Kotlin's {}", r.trials, c["trials"])) } else { None })
        .or_else(|| list_diff("improvements", &kimps, &imps))
        .or_else(|| if kb != best { Some(format!("best {:?} vs Kotlin's {:?}", best, kb)) } else { None });
    let d = blessed.check(name, d, common::digest_of(&(&ours_log, &ours_rows, r.trials, &imps, &best)));
    match &d {
        None => eprintln!("  {}: ok ({} trials, {} improvements, {:.1}s, Kotlin {:.1}s)", name, r.trials, imps.len(), secs, num(&c["seconds"])),
        Some(d) => eprintln!("  {}: {}", name, d),
    }
    d.map(|d| format!("{}: {}", name, d))
}

#[test]
fn searches_match_kotlin() {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let filter = std::env::var("FO_SEARCH_FILTER").ok();
            let g = common::golden("searches.json.gz");
            let mut failures = vec![];
            let mut blessed = common::Blessed::load("search_parity");
            for c in g.as_array().unwrap() {
                if filter.as_ref().is_some_and(|f| !c["name"].as_str().unwrap().contains(f.as_str())) {
                    continue;
                }
                if let Some(f) = run_case(c, &mut blessed) {
                    failures.push(f);
                }
            }
            blessed.save();
            for f in &failures {
                eprintln!("FAIL {}", f);
            }
            assert!(failures.is_empty(), "{} failures", failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
