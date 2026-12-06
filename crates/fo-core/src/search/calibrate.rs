//! Port of src/main/kotlin/search/Calibrate.kt: refits the placer's q(k) table and the search's area factor from what
//! short searches actually routed.

use crate::config::{RunConfiguration, Tuning};
use crate::data::RootData;
use crate::plan::build_plan;
use crate::route::path_finder::ChainStat;
use crate::search::{Search, SearchEvent};
use crate::util::fmt::fixed;
use anyhow::Result;
use indexmap::IndexMap;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

pub struct CalibrationResult {
    pub tuning: Tuning,
    /// Routed chains the q(k) table was fitted on.
    pub samples: usize,
    /// Per job: the best box's area over the plan's machine area.
    pub area_ratios: IndexMap<String, f64>,
    pub report: Vec<String>,
}

/// Refits the placer's q(k) table and the s_lo area factor from routed results: runs a short search per job
/// ([budget_s] seconds), collects every routed chain (terminals, HPWL, belt tiles) from all successful trials, and
/// takes the smallest feasible box area over machine area per job. With [out], each job's search log goes to
/// `<out>/<job>/log.txt`.
pub fn calibrate(
    data: &RootData,
    jobs: &[(String, RunConfiguration)],
    base: &Tuning,
    budget_s: f64,
    out: Option<&Path>,
    say: &(dyn Fn(&str) + Sync),
) -> Result<CalibrationResult> {
    let stats: Mutex<Vec<ChainStat>> = Mutex::new(vec![]);
    let mut ratios: IndexMap<String, f64> = IndexMap::new();
    let mut report: Vec<String> = vec![];
    for (name, cfg0) in jobs {
        let mut cfg = cfg0.clone();
        cfg.search.time_budget_s = budget_s;
        let plan = crate::plan::sushi::one_box(build_plan(data, &cfg, base)?);
        let log: Mutex<Option<std::fs::File>> = Mutex::new(match out {
            Some(o) => {
                let d = o.join(name);
                std::fs::create_dir_all(&d)?;
                Some(std::fs::File::create(d.join("log.txt"))?)
            }
            None => None,
        });
        let observer = |ev: SearchEvent<'_>| match ev {
            SearchEvent::Trial { result, .. } if result.success => {
                if let Some(r) = &result.route {
                    stats.lock().unwrap().extend(r.chain_stats.iter().cloned());
                }
            }
            SearchEvent::Say(l) => {
                if let Some(f) = log.lock().unwrap().as_mut() {
                    let _ = writeln!(f, "{l}");
                }
            }
            _ => {}
        };
        let mut search = Search::new(data, &cfg, base, &plan, &observer, None, None, None);
        let res = search.run();
        if let Some(b) = &res.best {
            ratios.insert(name.clone(), b.area() as f64 / plan.total_machine_area() as f64);
        }
        let line = format!(
            "{name}: best {}, area ratio {}, {} trials",
            res.best.as_ref().map_or("none".to_string(), |b| format!("{}x{}", b.w, b.h)),
            ratios.get(name).map_or("-".to_string(), |r| fixed(*r, 2)),
            res.trials
        );
        say(&line);
        report.push(line);
    }
    let stats = stats.into_inner().unwrap();

    // q(k): median tiles / HPWL per terminal count, made non-decreasing in k.
    let mut by_k: BTreeMap<i32, Vec<&ChainStat>> = BTreeMap::new();
    for s in stats.iter().filter(|s| s.hpwl > 0) {
        by_k.entry(s.terminals).or_default().push(s);
    }
    let mut points: Vec<[f64; 2]> = vec![];
    let mut last = 0.0f64;
    for (k, list) in &by_k {
        if list.len() < 3 {
            continue;
        }
        let mut sorted: Vec<f64> = list.iter().map(|s| s.tiles as f64 / s.hpwl as f64).collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let med = sorted[sorted.len() / 2];
        last = last.max(med);
        points.push([*k as f64, last]);
        report.push(format!("q({k}) = {} from {} chains", fixed(last, 3), list.len()));
    }
    let q_table: Vec<Vec<f64>> = if points.len() >= 2 {
        // Extend beyond the largest observed k with the old table's slope.
        let [lk, lq] = *points.last().unwrap();
        let tail =
            base.place.q_table.iter().filter(|t| t[0] > lk).map(|t| vec![t[0], t[1] - base.place.q(lk as i32) + lq]);
        std::iter::once(vec![1.0, points[0][1]])
            .chain(points.iter().filter(|p| p[0] > 1.0).map(|p| p.to_vec()))
            .chain(tail)
            .collect()
    } else {
        base.place.q_table.clone()
    };
    // Area factor: s_lo must stay a lower bound, so use the tightest job (with a small margin).
    let factor = ratios.values().copied().reduce(f64::min).map_or(base.search.area_factor, |r| r * 0.95);
    report.push(format!(
        "area factor {} (min ratio over {} jobs), {} routed chains",
        fixed(factor, 3),
        ratios.len(),
        stats.len()
    ));
    let mut tuned = base.clone();
    tuned.place.q_table = q_table;
    tuned.search.area_factor = factor;
    Ok(CalibrationResult { tuning: tuned, samples: stats.len(), area_ratios: ratios, report })
}
