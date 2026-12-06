//! The verdicts of a run's sim and check phases by help level. Each phase keeps its own latest files (sim/report.json,
//! check/verdict.json), which the next run of the phase replaces; a layout is checked at several levels, so each
//! verdict is also kept per level and in a history:
//!
//! ```text
//! <phase>/levels/<level>.json   the latest verdict at that level (L1c.json)
//! <phase>/history.jsonl         every verdict, one a line, oldest first
//! ```
//!
//! The results view (`fo results`, the page's Results tab) reads them, as the campaign's builds page and progress table
//! read the old check folders.

use crate::rundir::{Phase, RunDir};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

/// One verdict of the flow model (sim) or the game (check) at a help level.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct LevelVerdict {
    /// The level's name ("L1c").
    pub level: String,
    pub label: String,
    /// "game" (the check phase) or "model" (the sim phase).
    pub kind: String,
    pub pass: bool,
    /// The run was stopped before its end; the verdict covers the part that ran.
    #[serde(default)]
    pub stopped: bool,
    /// Game hours the run covered, warm-up included.
    pub hours: f64,
    /// Of which warm-up (a level's fair warm-up is 2 hours or less).
    pub warmup_hours: f64,
    /// Each target's rate over the measured time, in percent of its plan.
    #[serde(default)]
    pub ports: BTreeMap<String, f64>,
    /// Why it failed, in the check's words (the game check only).
    #[serde(default)]
    pub fails: Vec<String>,
    /// When the verdict was given (seconds since 1970).
    pub at: f64,
}

impl LevelVerdict {
    /// The fair warm-up: the levels' own (2 hours), not a longer one that let a factory fill up first.
    pub fn fair(&self) -> bool {
        self.warmup_hours <= 2.0 + 1e-9
    }

    /// How a verdict ranks against another of the same level, best last: a pass, then a run not stopped, then the
    /// fair warm-up, then the longer run, then the later one.
    pub fn rank(&self) -> (bool, bool, bool, i64, i64) {
        (self.pass, !self.stopped, self.fair(), (self.hours * 1000.0).round() as i64, self.at as i64)
    }
}

/// Keeps [v] as the phase's latest at its level and appends it to the phase's history.
pub fn record(phase_dir: &Path, v: &LevelVerdict) -> Result<()> {
    let levels = phase_dir.join("levels");
    std::fs::create_dir_all(&levels)?;
    // A level's name is a word ("L1c"); anything else is not written as a file name.
    if v.level.is_empty() || !v.level.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        anyhow::bail!("not a level name: {:?}", v.level);
    }
    std::fs::write(levels.join(format!("{}.json", v.level)), serde_json::to_string_pretty(v)?)?;
    let mut h = std::fs::OpenOptions::new().create(true).append(true).open(phase_dir.join("history.jsonl"))?;
    writeln!(h, "{}", serde_json::to_string(v)?)?;
    Ok(())
}

/// The latest verdict at each level of a run's [phase] (sim or check), by level name.
pub fn latest(run: &RunDir, phase: Phase) -> BTreeMap<String, LevelVerdict> {
    let mut out = BTreeMap::new();
    let Ok(rd) = std::fs::read_dir(run.dir(phase).join("levels")) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if let Some(v) = std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<LevelVerdict>(&t).ok()) {
            out.insert(v.level.clone(), v);
        }
    }
    out
}

/// Seconds since 1970, now.
pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_keeps_its_latest_and_the_history_every_verdict() {
        let dir = std::env::temp_dir().join(format!("fo-verdicts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let v = |level: &str, pass: bool, at: f64| LevelVerdict {
            level: level.into(),
            kind: "game".into(),
            pass,
            hours: 24.0,
            warmup_hours: 2.0,
            at,
            ..Default::default()
        };
        record(&dir, &v("L1c", false, 1.0)).unwrap();
        record(&dir, &v("L1c", true, 2.0)).unwrap();
        record(&dir, &v("L0", false, 3.0)).unwrap();
        let l1c: LevelVerdict = serde_json::from_str(&std::fs::read_to_string(dir.join("levels/L1c.json")).unwrap()).unwrap();
        assert!(l1c.pass && l1c.at == 2.0);
        assert_eq!(std::fs::read_to_string(dir.join("history.jsonl")).unwrap().lines().count(), 3);
        assert!(record(&dir, &v("../x", true, 4.0)).is_err());
        // A pass outranks a fail; the fair warm-up a longer one.
        assert!(v("L0", true, 1.0).rank() > v("L0", false, 9.0).rank());
        let long_warmup = LevelVerdict { warmup_hours: 3.0, ..v("L0", true, 9.0) };
        assert!(v("L0", true, 1.0).rank() > long_warmup.rank());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
