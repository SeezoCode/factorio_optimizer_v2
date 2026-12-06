//! Port of tools/flow-sim/verdicts.py: every replayed run in the model beside the game's own report.
//!
//! ```text
//! flow-sim verdicts [run...] [--max-hours H] [--data FILE | --no-upgrade]
//! ```
//!
//! For each run with a replayed model (flow_sim_replay_model.json, from `flow-sim replay <run> --no-sim`) and a
//! finished game report (verify_report.json) — by default every such run in solves/ — runs the model over the run's
//! warm-up and measured window (at most H game hours, default 24) with that day's combinator programs (named in
//! flow_sim_replay_programs.txt), and prints the game's verdict and target rate (from verify.out), the model's, and the
//! recipes whose crafts differ most.
//!
//! Changed from the script: the runs go in this process (no report files in the scratch folder); a model that fails
//! to load is said and the next run goes on. Fixed: a model without warmup or measure took the check's defaults (the
//! script stopped with KeyError); a game machine without a recipe counted under "None", which the script could not sort
//! against the recipes' names when its gap tied with theirs (TypeError).

use super::RunDir;
use crate::run::Options;
use crate::upgrade::Data;
use anyhow::{Context, Result};
use fo_check::py::fixed;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

pub const USAGE: &str = "flow-sim verdicts [run...] [--max-hours H] [--data FILE | --no-upgrade]";

#[derive(Clone, Debug)]
pub struct VerdictsArgs {
    /// The runs (none: every run in solves/ with a replayed model).
    pub runs: Vec<String>,
    pub max_hours: f64,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<VerdictsArgs> {
    let mut a = super::Args::new(args, USAGE);
    let max_hours = a.num::<f64>("--max-hours")?.unwrap_or(24.0);
    let data = super::compare::data_arg(&mut a)?;
    let runs = a.positionals(0, usize::MAX)?;
    Ok(VerdictsArgs { runs, max_hours, data })
}

/// The runs of [solves] with a replayed model, by name.
pub fn replayed(solves: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(solves)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().join("flow_sim_replay_model.json").is_file())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// A target's line in verify.out: `total <item> <rate> planned <plan> <pct>%`.
#[derive(Clone, Debug, PartialEq)]
pub struct Rate {
    pub item: String,
    pub rate: String,
    pub planned: String,
    pub pct: String,
}

/// Every match of verify.py's total line, as the script's regex
/// `total (\S+)\s+([0-9.]+)\s+planned\s+([0-9.]+)\s+([0-9.]+)%` finds them (each part takes as much as it can, which
/// is what the regex settles on: no shorter part could be followed by what comes next).
pub fn rates(out: &str) -> Vec<Rate> {
    let b = out.as_bytes();
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let num = |c: u8| c.is_ascii_digit() || c == b'.';
    let run = |mut i: usize, f: &dyn Fn(u8) -> bool| -> usize {
        while i < b.len() && f(b[i]) {
            i += 1;
        }
        i
    };
    let mut found = vec![];
    let mut at = 0;
    while let Some(k) = out[at..].find("total ") {
        let s = at + k;
        let m = (|| {
            let i = s + 6;
            let e1 = run(i, &|c| !ws(c));
            if e1 == i {
                return None;
            }
            let j = run(e1, &ws);
            if j == e1 {
                return None;
            }
            let e2 = run(j, &num);
            if e2 == j {
                return None;
            }
            let k = run(e2, &ws);
            if k == e2 || !out[k..].starts_with("planned") {
                return None;
            }
            let l = run(k + 7, &ws);
            if l == k + 7 {
                return None;
            }
            let e3 = run(l, &num);
            if e3 == l {
                return None;
            }
            let n = run(e3, &ws);
            if n == e3 {
                return None;
            }
            let e4 = run(n, &num);
            if e4 == n || b.get(e4) != Some(&b'%') {
                return None;
            }
            Some((
                Rate {
                    item: out[i..e1].into(),
                    rate: out[j..e2].into(),
                    planned: out[l..e3].into(),
                    pct: out[n..e4].into(),
                },
                e4 + 1,
            ))
        })();
        match m {
            Some((r, end)) => {
                found.push(r);
                at = end;
            }
            None => at = s + 1,
        }
    }
    found
}

/// The game's verdict from verify.out: PASS or FAIL when a line starts so, else "?"; and its target lines.
pub fn game_verdict(dir: &Path) -> (String, Vec<Rate>) {
    verdict_of(&std::fs::read_to_string(dir.join("verify.out")).unwrap_or_default())
}

/// The verdict and target lines of verify.out's text [out].
pub fn verdict_of(out: &str) -> (String, Vec<Rate>) {
    let starts = |w: &str| out.lines().any(|l| l.starts_with(w));
    let v = if starts("PASS") {
        "PASS"
    } else if starts("FAIL") {
        "FAIL"
    } else {
        "?"
    };
    (v.to_string(), rates(out))
}

/// The line under a run's verdict: how many recipes are within 30%, and the six most apart (rows from [apart]).
pub fn recipe_line(rows: &[(f64, Option<String>, f64, f64)]) -> String {
    let near = rows.iter().filter(|r| r.0 < 0.3).count();
    let most: Vec<String> = rows
        .iter()
        .take(6)
        .map(|(_, k, a, b)| format!("{} {}/{}", k.as_deref().unwrap_or("None"), fixed(*a, 0), fixed(*b, 0)))
        .collect();
    format!("   {near} of {} recipes within 30%; most apart: {}", rows.len(), most.join(", "))
}

/// The recipes' crafts, game (its machines' crafts summed by recipe) against model (the measured window's), most apart
/// first: (gap, recipe, game, model). The gap is the difference over the larger, damped below 10 crafts.
pub fn apart(game: &Value, model: &[(String, f64)]) -> Vec<(f64, Option<String>, f64, f64)> {
    let mut gc: Vec<(Option<String>, f64)> = vec![];
    for x in super::list(game.get("machines")) {
        let k = x.get("recipe").and_then(Value::as_str).map(str::to_string);
        let c = x.get("crafts").and_then(Value::as_f64).unwrap_or(0.0);
        match gc.iter_mut().find(|(r, _)| *r == k) {
            Some(e) => e.1 += c,
            None => gc.push((k, c)),
        }
    }
    let sc: HashMap<&str, f64> = model.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let keys: BTreeSet<Option<String>> =
        gc.iter().map(|(k, _)| k.clone()).chain(model.iter().map(|(k, _)| Some(k.clone()))).collect();
    let mut rows: Vec<(f64, Option<String>, f64, f64)> = keys
        .into_iter()
        .map(|k| {
            let a = gc.iter().find(|(r, _)| *r == k).map_or(0.0, |e| e.1);
            let b = k.as_deref().and_then(|k| sc.get(k)).copied().unwrap_or(0.0);
            let big = 1f64.max(a).max(b);
            ((a - b).abs() / big * 1f64.min(a.max(b) / 10.0), k, a, b)
        })
        .collect();
    // (Python's sort of the tuples, largest first; a machine without a recipe below every recipe)
    rows.sort_by(|x, y| y.0.total_cmp(&x.0).then(y.1.cmp(&x.1)).then(y.2.total_cmp(&x.2)).then(y.3.total_cmp(&x.3)));
    rows
}

/// verdicts.py for one run: its lines.
pub fn verdict(dir: &RunDir, max_hours: f64, data: &Data) -> Result<Vec<String>> {
    let name = &dir.name;
    let model_path = dir.dir.join("flow_sim_replay_model.json");
    let rep = dir.dir.join("verify_report.json");
    if !model_path.exists() || !rep.exists() {
        return Ok(vec![format!("{name}: no replay model or no game report")]);
    }
    let model = super::read_model(&model_path, data)?;
    let ticks = |k: &str, d: f64| model.get(k).and_then(Value::as_f64).unwrap_or(d);
    let span = (ticks("warmup", 7200.0 * 60.0) + ticks("measure", 36000.0 * 60.0)) / 216000.0;
    let hours = max_hours.min(span);
    // (the hours as the script passed them on the command line: three decimals)
    let run_hours: f64 = fixed(hours, 3).parse().unwrap_or(hours);
    // that day's programs: the worktree replay used (it names them next to the model)
    let pf = dir.dir.join("flow_sim_replay_programs.txt");
    let progs = std::fs::read_to_string(&pf).ok().map(|s| s.trim().to_string());
    let programs = super::programs(progs.as_deref().filter(|p| Path::new(p).join("flow.lua").exists()));
    let o = Options { hours: Some(run_hours), ..Options::default() };
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::run(&model, &programs, &o, None)));
    let (gv, grate) = game_verdict(&dir.dir);
    let targets: Vec<String> = super::list(model.get("params").and_then(|p| p.get("targets")))
        .iter()
        .filter_map(|t| t.as_str().map(str::to_string))
        .collect();
    let grate: Vec<String> =
        grate.iter().filter(|r| targets.contains(&r.item)).map(|r| format!("{} {}%", r.item, r.pct)).collect();
    let mut out = vec![];
    let head = |sim_v: &str, ports: &str| {
        format!("== {name}: game {gv} {} | model {sim_v} {ports} ({} h)", grate.join(" "), fixed(hours, 1))
    };
    let (_, rep_m) = match ran {
        Ok(r) => r,
        Err(e) => {
            let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
            out.push(head("?", ""));
            out.push(format!("    {}", why.unwrap_or_default()));
            return Ok(out);
        }
    };
    let ports: Vec<String> = rep_m.ports.iter().map(|(k, v)| format!("{} {:.1}%", k, v.pct)).collect();
    out.push(head(if rep_m.pass { "PASS" } else { "FAIL" }, &ports.join(" ")));
    let g: Value = serde_json::from_str(&std::fs::read_to_string(&rep).with_context(|| rep.display().to_string())?)
        .with_context(|| rep.display().to_string())?;
    let sc: Vec<(String, f64)> = rep_m.recipes.iter().map(|r| (r.recipe.clone(), r.crafts)).collect();
    out.push(recipe_line(&apart(&g, &sc)));
    Ok(out)
}

/// verdicts.py: lines go to [say].
pub fn verdicts(a: &VerdictsArgs, say: &mut dyn FnMut(&str)) -> Result<()> {
    let runs = if a.runs.is_empty() { replayed(&super::solves_root()) } else { a.runs.clone() };
    for run in runs {
        for l in verdict(&RunDir::find(&run), a.max_hours, &a.data)? {
            say(&l);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn total_lines() {
        let out =
            "x\ntotal py-science-pack-1  0.50 planned 0.50 100.0%\ntotal  a 1 planned 2 3%\ntotal b 1.x planned 2 3%\n\
                   total c 1.5\nplanned\t2. 7.%";
        let r = rates(out);
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0],
            Rate { item: "py-science-pack-1".into(), rate: "0.50".into(), planned: "0.50".into(), pct: "100.0".into() }
        );
        assert_eq!(r[1], Rate { item: "c".into(), rate: "1.5".into(), planned: "2.".into(), pct: "7.".into() });
    }
}
