//! Port of tools/flow-sim/compare.py: the simulator against the game on one run.
//!
//! ```text
//! flow-sim compare <run> [model.json] [--hours H] [--programs DIR] [--report FILE] [--data FILE | --no-upgrade]
//! ```
//!
//! Runs the run's model (flow_sim_model.json, exported at the build with --export-model; a run folder of `fo`: its
//! check's export, else the sim phase's sim/model.json.gz) and compares it with the game's own report
//! (verify_report.json; a live run's timeline through fo-check's probe tl.lua): crafts of the target by game hour, and
//! each recipe's crafts over the hours both have, game against model, the largest differences first.
//!
//! Changed from the script: the run goes in this process (the script ran the binary and read the report it wrote to
//! solves/<run>/flow_sim_report.json); the report is written only with --report. A game report without a timeline
//! (a check under an hour) compares as none (the script stopped with KeyError), and with neither a report nor a
//! running check it says so (the script stopped on the probe's empty reply). An old export is upgraded as it is read
//! ([crate::upgrade]).

use super::{int, round_half_even, RunDir};
use crate::run::{Crafts, Options};
use crate::upgrade::Data;
use anyhow::{anyhow, Context, Result};
use fo_check::py::fixed;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

/// compare.py's arguments.
#[derive(Clone, Debug, Default)]
pub struct CompareArgs {
    pub run: String,
    /// The model (default: the run's, [RunDir::model]).
    pub model: Option<PathBuf>,
    pub hours: Option<f64>,
    pub programs: Option<String>,
    /// Where to write the simulator's report.
    pub report: Option<PathBuf>,
    pub data: Data,
}

pub const USAGE: &str =
    "flow-sim compare <run> [model.json] [--hours H] [--programs DIR] [--report FILE] [--data FILE | --no-upgrade]";

/// The command line's arguments.
pub fn parse(args: &[String]) -> Result<CompareArgs> {
    let mut a = super::Args::new(args, USAGE);
    let hours = a.num::<f64>("--hours")?;
    let programs = a.value("--programs")?;
    let report = a.value("--report")?.map(PathBuf::from);
    let data = data_arg(&mut a)?;
    let pos = a.positionals(1, 2)?;
    Ok(CompareArgs { run: pos[0].clone(), model: pos.get(1).map(PathBuf::from), hours, programs, report, data })
}

/// --data FILE (the game data an old export is upgraded from) or --no-upgrade.
pub fn data_arg(a: &mut super::Args) -> Result<Data> {
    let file = a.value("--data")?;
    Ok(if a.flag("--no-upgrade") {
        Data::Off
    } else {
        match file {
            Some(f) => Data::File(f.into()),
            None => Data::Auto,
        }
    })
}

/// The game's timeline of [dir]: its finished check's report, else the running check's (fo-check's probe tl.lua:
/// its `tl`, a table keyed by number read in that order).
pub fn game_timeline(dir: &RunDir) -> Result<Vec<Value>> {
    if let Some(p) = dir.game_report() {
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).with_context(|| p.display().to_string())?)
            .with_context(|| p.display().to_string())?;
        return Ok(super::list(v.get("timeline")).into_iter().cloned().collect());
    }
    let target = if dir.dir.is_dir() { dir.dir.display().to_string() } else { dir.name.clone() };
    let c = fo_check::live::find(&target)
        .map_err(|e| anyhow!("no game report in {} and no running check: {e:#}", dir.dir.display()))?;
    let reply =
        fo_check::live::query(c.port, &c.password, fo_check::probes::TIMELINE_LUA, Some(fo_check::live::VERIFY_MOD))?;
    let v: Value = serde_json::from_str(reply.trim())
        .map_err(|_| anyhow!("the running check's timeline: {}", reply.chars().take(300).collect::<String>()))?;
    Ok(super::list(v.get("tl")).into_iter().cloned().collect())
}

/// Crafts by recipe each game hour (the hour rounded as Python's round(), the crafts of that hour: the difference
/// to the entry before; an entry whose pf is not an object counts as none).
fn per_hour(tl: &[(f64, Option<BTreeMap<String, i64>>)]) -> HashMap<i64, HashMap<String, i64>> {
    let mut rows = HashMap::new();
    let mut prev: BTreeMap<String, i64> = BTreeMap::new();
    for (h, pf) in tl {
        let pf = pf.clone().unwrap_or_default();
        let d: HashMap<String, i64> =
            pf.iter().map(|(k, v)| (k.clone(), v - prev.get(k).copied().unwrap_or(0))).collect();
        // (dict(rows): a later entry for the same hour replaces an earlier one)
        rows.insert(round_half_even(*h), d);
        prev = pf;
    }
    rows
}

/// A game timeline entry as (hour, crafts by recipe).
pub fn game_entry(t: &Value) -> (f64, Option<BTreeMap<String, i64>>) {
    let h = t.get("h").and_then(Value::as_f64).unwrap_or(0.0);
    let pf = t.get("pf").and_then(Value::as_object).map(|o| o.iter().map(|(k, v)| (k.clone(), int(Some(v)))).collect());
    (h, pf)
}

/// A model timeline entry as (hour, crafts by recipe).
pub fn sim_entry(t: &Crafts) -> (f64, Option<BTreeMap<String, i64>>) {
    (t.h, Some(t.pf.iter().map(|(k, v)| (k.clone(), *v as i64)).collect()))
}

/// compare.py's table: target crafts by hour, game against model, then the recipes over the hours both have, most
/// apart first (25). [targets]: the model's params.targets (a recipe counts for the target when its name starts with
/// one).
pub fn table(
    game: &[(f64, Option<BTreeMap<String, i64>>)],
    sim: &[(f64, Option<BTreeMap<String, i64>>)],
    targets: &[String],
) -> Vec<String> {
    let g = per_hour(game);
    let s = per_hour(sim);
    let mut out = vec!["hour  game-target  sim-target".to_string()];
    let is_target = |k: &str| targets.iter().any(|t| k.starts_with(t.as_str()));
    let hours: BTreeSet<i64> = g.keys().chain(s.keys()).copied().collect();
    let empty = HashMap::new();
    for h in &hours {
        let sum = |m: &HashMap<i64, HashMap<String, i64>>| -> i64 {
            m.get(h).unwrap_or(&empty).iter().filter(|(k, _)| is_target(k)).map(|(_, v)| *v).sum()
        };
        out.push(format!("{:4}  {:11}  {:10}", h, sum(&g), sum(&s)));
    }
    let both: Vec<i64> = hours.iter().filter(|h| g.contains_key(h) && s.contains_key(h)).copied().collect();
    let (mut tot_g, mut tot_s): (HashMap<&str, i64>, HashMap<&str, i64>) = (HashMap::new(), HashMap::new());
    for h in &both {
        for (k, v) in &g[h] {
            *tot_g.entry(k).or_default() += v;
        }
        for (k, v) in &s[h] {
            *tot_s.entry(k).or_default() += v;
        }
    }
    let keys: BTreeSet<&str> = tot_g.keys().chain(tot_s.keys()).copied().collect();
    let mut rows: Vec<(f64, &str, i64, i64)> = keys
        .into_iter()
        .map(|k| {
            let (a, b) = (tot_g.get(k).copied().unwrap_or(0), tot_s.get(k).copied().unwrap_or(0));
            ((a - b).abs() as f64 / 1.max(a).max(b) as f64, k, a, b)
        })
        .collect();
    // (sorted as Python sorts the tuples, largest first)
    rows.sort_by(|x, y| y.0.total_cmp(&x.0).then(y.1.cmp(x.1)).then(y.2.cmp(&x.2)).then(y.3.cmp(&x.3)));
    let list = |v: Option<&i64>| v.map_or("[]".to_string(), |h| format!("[{h}]"));
    out.push(format!(
        "recipes over hours {}..{} (largest differences): recipe game sim",
        list(both.first()),
        list(both.last())
    ));
    for (d, k, a, b) in rows.iter().take(25) {
        out.push(format!("  {:40} {:7} {:7}  {}{}%", k, a, b, if b > a { "+" } else { "-" }, fixed(100.0 * d, 0)));
    }
    out
}

/// compare.py: the run's model in the simulator, then the table against the game. Lines go to [say].
pub fn compare(a: &CompareArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let dir = RunDir::find(&a.run);
    let model_path = a.model.clone().unwrap_or_else(|| dir.model());
    let model = super::read_model(&model_path, &a.data)?;
    let o = Options { hours: a.hours, ..Options::default() };
    let programs = super::programs(a.programs.as_deref());
    let (sim, rep) = super::run(&model, &programs, &o, None);
    for l in sim.summary(&rep) {
        say(&l);
    }
    if let Some(p) = &a.report {
        std::fs::write(p, serde_json::to_string_pretty(&rep.to_json())?).with_context(|| p.display().to_string())?;
    }
    let game: Vec<_> = game_timeline(&dir)?.iter().map(game_entry).collect();
    let sim_tl: Vec<_> = rep.timeline.iter().map(sim_entry).collect();
    let targets: Vec<String> = super::list(model.get("params").and_then(|p| p.get("targets")))
        .iter()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect();
    for l in table(&game, &sim_tl, &targets) {
        say(&l);
    }
    Ok(())
}
