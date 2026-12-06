//! Port of tools/factorio-verify/bench.py: jobs solved and each checked in the real game, to see whether a change makes
//! layouts smaller and whether they still make their rates.
//!
//! Each job is copied with the tuning overrides merged into its "tuning" section (and the budget and threads into
//! "search"), solved by the `fo` command line into the run folder <out>/<job>_<label> (`fo run <job> --until emit`,
//! where bench.py ran the Kotlin version's ./optimize), and its test copy built in the game (outputs taken at their
//! planned rate). One line per job goes to <out>/results.tsv and the screen: box, machines, belt tiles, undergrounds,
//! inserters, what came out in the game, and PASS or why not.
//!
//! Differences from bench.py: a run folder of the same name is replaced (the Kotlin version wrote over its out folder;
//! `fo run` does not start a run in a folder that holds one); the box is the layout's own (emit/layout.json's width and
//! height) where bench.py spanned the entities' centres, which left out the half of a machine past them at each end
//! and counted what stands outside the box (overflow valves); a check that fails to run says why on its row ("FAIL:
//! ..."), where bench.py's row said FAIL.

use crate::inputs::{CheckInputs, GameEnv};
use crate::launch::{check, CheckEnd, Control};
use crate::options::Options;
use crate::py::{dumps_indent, fixed, PyNum};
use anyhow::{Context, Result};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// bench.py's options.
#[derive(Clone, Debug)]
pub struct BenchArgs {
    /// Job files (a pattern with * or ? in its file name is expanded).
    pub jobs: Vec<String>,
    /// The suffix of each run's folder.
    pub label: String,
    /// Tuning overrides, merged into each job's tuning section.
    pub tuning: Value,
    /// search.time_budget_s for every job.
    pub budget: Option<f64>,
    /// search.threads for every job.
    pub threads: Option<i64>,
    /// Where the runs and results.tsv go.
    pub out: PathBuf,
    pub warmup: f64,
    pub measure: f64,
    /// Solve only.
    pub no_game: bool,
    /// The `fo` program (default: FO_BIN, else the `fo` beside this program, else `fo` on the PATH).
    pub fo: Option<PathBuf>,
}

impl BenchArgs {
    pub fn new(jobs: Vec<String>, repo: &Path) -> BenchArgs {
        BenchArgs {
            jobs,
            label: "run".into(),
            tuning: json!({}),
            budget: None,
            threads: None,
            out: repo.join("solves").join("bench"),
            warmup: 600.0,
            measure: 600.0,
            no_game: false,
            fo: None,
        }
    }
}

/// bench.py merge: [b]'s keys into [a], objects merged key by key.
pub fn merge(a: &mut Value, b: &Value) {
    let Some(bo) = b.as_object() else { return };
    if !a.is_object() {
        return;
    }
    for (k, v) in bo {
        match (a.get_mut(k), v) {
            (Some(av @ Value::Object(_)), Value::Object(_)) => merge(av, v),
            _ => {
                a[k] = v.clone();
            }
        }
    }
}

/// Does [name] match [pattern] (`*` any run of characters, `?` one, as glob does in a file name)?
fn matches(pattern: &[char], name: &[char]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some('*'), _) => matches(&pattern[1..], name) || (!name.is_empty() && matches(pattern, &name[1..])),
        (Some('?'), Some(_)) => matches(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => matches(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// bench.py's job list: each pattern's matches sorted (wildcards in the file name only), or the pattern itself when
/// nothing matches.
pub fn expand(patterns: &[String]) -> Vec<String> {
    let mut out = vec![];
    for pattern in patterns {
        let p = Path::new(pattern);
        let file = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        if !file.contains(['*', '?']) {
            out.push(pattern.clone());
            continue;
        }
        let dir = p.parent().filter(|d| !d.as_os_str().is_empty());
        let pat: Vec<char> = file.chars().collect();
        let mut hits: Vec<String> = std::fs::read_dir(dir.unwrap_or(Path::new(".")))
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    // (glob leaves out hidden files unless the pattern starts with a dot.)
                    .filter(|n| {
                        (!n.starts_with('.') || file.starts_with('.')) && matches(&pat, &n.chars().collect::<Vec<_>>())
                    })
                    .map(|n| dir.map_or(n.clone(), |d| d.join(&n).display().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        hits.sort();
        if hits.is_empty() {
            out.push(pattern.clone());
        } else {
            out.extend(hits);
        }
    }
    out
}

/// A job with the bench's overrides: the tuning merged in, the budget and threads set (when given and not zero).
pub fn job_for(mut job: Value, a: &BenchArgs) -> Value {
    if job.get("tuning").is_none_or(|t| !t.is_object()) {
        job["tuning"] = json!({});
    }
    merge(&mut job["tuning"], &a.tuning);
    for (key, v) in [
        ("time_budget_s", a.budget.filter(|b| *b != 0.0).map(|b| json!(b))),
        ("threads", a.threads.filter(|t| *t != 0).map(|t| json!(t))),
    ] {
        if let Some(v) = v {
            if job.get("search").is_none_or(|s| !s.is_object()) {
                job["search"] = json!({});
            }
            job["search"][key] = v;
        }
    }
    job
}

/// The box and part counts of a run's best layout, as bench.py's metrics (none: no layout).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    pub box_: String,
    pub machines: usize,
    pub belts: usize,
    pub undergrounds: usize,
    pub inserters: usize,
}

/// bench.py metrics from a run's emit/ folder: entity counts from best_blueprint.json, the box from layout.json's width
/// and height (else, as bench.py, the span of the entities' centres plus one).
pub fn metrics(emit: &Path) -> Option<Metrics> {
    let bp: Value = serde_json::from_str(&std::fs::read_to_string(emit.join("best_blueprint.json")).ok()?).ok()?;
    let ents = crate::analysis::list(bp.get("blueprint").and_then(|b| b.get("entities")));
    let named = |suffix: &str| ents.iter().filter(|e| crate::analysis::s(e.get("name")).ends_with(suffix)).count();
    let layout: Option<Value> =
        std::fs::read_to_string(emit.join("layout.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
    let box_ = match layout.as_ref().and_then(|l| Some((l.get("w")?.as_i64()?, l.get("h")?.as_i64()?))) {
        Some((w, h)) => format!("{w}x{h}"),
        None => {
            let pos = |k: &str| -> Vec<f64> {
                ents.iter().map(|e| crate::analysis::num(e.get("position").and_then(|p| p.get(k)))).collect()
            };
            let span = |v: Vec<f64>| -> i64 {
                let (lo, hi) = v.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &x| (lo.min(x), hi.max(x)));
                if v.is_empty() {
                    0
                } else {
                    crate::py::round_py(hi - lo + 1.0, 0) as i64
                }
            };
            format!("{}x{}", span(pos("x")), span(pos("y")))
        }
    };
    Some(Metrics {
        box_,
        machines: ents.iter().filter(|e| e.get("recipe").is_some_and(crate::py::truthy)).count(),
        belts: named("transport-belt"),
        undergrounds: named("underground-belt"),
        inserters: named("inserter"),
    })
}

/// The `fo` program: [given], else FO_BIN, else `fo` beside this program, else `fo` on the PATH.
pub fn fo_program(given: Option<&Path>) -> PathBuf {
    if let Some(p) = given {
        return p.to_path_buf();
    }
    if let Ok(p) = std::env::var("FO_BIN") {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join("fo"))).filter(|p| p.is_file()) {
        return p;
    }
    PathBuf::from("fo")
}

/// The row's verdict from a check's end, as bench.py read it off verify.py's last lines: PASS, or the last three
/// faults (dashes and spaces trimmed), or FAIL.
pub fn verdict_of(end: &Result<CheckEnd>) -> String {
    match end {
        Ok(CheckEnd::Done(r)) if r.verdict.passed => "PASS".into(),
        Ok(CheckEnd::Done(r)) => {
            let n = r.verdict.fails.len();
            let last: Vec<&str> = r.verdict.fails[n.saturating_sub(3)..]
                .iter()
                .map(|f| f.trim_matches(|c| c == ' ' || c == '-'))
                .collect();
            if last.is_empty() {
                "FAIL".into()
            } else {
                last.join("; ")
            }
        }
        Ok(_) => "FAIL".into(),
        Err(e) => format!("FAIL: {}", format!("{e:#}").lines().next().unwrap_or_default()),
    }
}

/// What came out in the game: each output's items per second summed over the report's outputs, three decimals.
pub fn game_rates(report: &Value) -> String {
    let mut per: IndexMap<String, f64> = IndexMap::new();
    for o in crate::analysis::list(report.get("outputs")) {
        for (k, v) in crate::analysis::entries(o.get("per_s")) {
            *per.entry(k.clone()).or_default() += crate::analysis::num(Some(v));
        }
    }
    per.iter().map(|(k, v)| format!("{k}={}", fixed(*v, 3))).collect::<Vec<_>>().join(" ")
}

/// bench.py main: every job solved, checked (unless `no_game`) and its row appended to <out>/results.tsv; progress
/// lines to [say].
pub fn run(a: &BenchArgs, env: &GameEnv, say: &dyn Fn(&str)) -> Result<()> {
    std::fs::create_dir_all(&a.out)?;
    let out_dir = a.out.canonicalize()?;
    let fo = fo_program(a.fo.as_deref());
    let mut results = std::fs::OpenOptions::new().create(true).append(true).open(out_dir.join("results.tsv"))?;
    for path in expand(&a.jobs) {
        let text = std::fs::read_to_string(&path).with_context(|| path.clone())?;
        let job = job_for(serde_json::from_str(&text).with_context(|| path.clone())?, a);
        let stem = Path::new(&path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = format!("{stem}_{}", a.label);
        let run = out_dir.join(&name);
        let cfg = out_dir.join(format!("{name}.json"));
        std::fs::write(&cfg, dumps_indent(&job, 1))?;
        say(&format!("{name}: solving"));
        if run.join("job.json").is_file() {
            std::fs::remove_dir_all(&run).with_context(|| format!("replacing {}", run.display()))?;
        }
        let log = std::fs::File::create(out_dir.join(format!("{name}.log")))?;
        let solved = Command::new(&fo)
            .arg("run")
            .arg(&cfg)
            .arg("--runs")
            .arg(&out_dir)
            .arg("--name")
            .arg(&name)
            .args(["--until", "emit"])
            .current_dir(&env.repo)
            .stdin(Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .status();
        if let Err(e) = solved {
            say(&format!("{name}: {} did not start: {e}", fo.display()));
        }
        let m = metrics(&run.join("emit"));
        let (mut game, mut verdict) = (String::new(), "not checked".to_string());
        if let (false, Some(m)) = (a.no_game, &m) {
            say(&format!("{name}: {}; checking in game", m.box_));
            let lines = Mutex::new(std::fs::File::create(out_dir.join(format!("{name}.verify")))?);
            let on_line = |l: &str| {
                let _ = writeln!(lines.lock().unwrap_or_else(|e| e.into_inner()), "{l}");
            };
            let stop = AtomicBool::new(false);
            let flags = [
                "--warmup".to_string(),
                PyNum::Float(a.warmup).str(),
                "--measure".into(),
                PyNum::Float(a.measure).str(),
                "--dump".into(),
            ];
            let end = Options::parse_args(&flags).and_then(|(_, o)| {
                let inputs = CheckInputs::load(&run, Some(&cfg), None)?;
                check(&inputs, &o, env, &Control { on_line: &on_line, stop: &stop })
            });
            if let Err(e) = &end {
                on_line(&format!("{e:#}"));
            }
            verdict = verdict_of(&end);
            let report = crate::analysis::read_json_opt(&run.join("check").join("verify_report.json")).ok().flatten();
            if let Some(r) = report {
                game = game_rates(&r);
            }
        }
        let count = |f: fn(&Metrics) -> usize| m.as_ref().map_or(String::new(), |m| f(m).to_string());
        let row = [
            name.clone(),
            m.as_ref().map_or("no layout".into(), |m| m.box_.clone()),
            count(|m| m.machines),
            count(|m| m.belts),
            count(|m| m.undergrounds),
            count(|m| m.inserters),
            game,
            verdict,
        ]
        .join("\t");
        writeln!(results, "{row}")?;
        results.flush()?;
        say(&row);
    }
    Ok(())
}
