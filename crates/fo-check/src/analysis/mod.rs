//! The analysis tools run by hand on a finished in-game check (tools/factorio-verify's scripts beside verify.py): why
//! a factory fell short, what starves and why, where items go. Each reads a check's output folder (the report the game
//! wrote, the plan the factory was built from, the job, blocks.json) and the game data, and returns its text.
//!
//! ```text
//! shortfall   shortfall.py   from the targets' makers down: what each stood short of, who makes that
//! starve      starve.py      a starving machine's feed belts traced upstream (needs a report written with --dump)
//! chains      chains.py      one item's belt networks: producers joined to the consumers they reach (--dump)
//! stall       stall.py       per item the idle machines wait for: how many wait, whether anything made it
//! why         why.py         from one recipe's machines down to the roots of their waits
//! pipes       pipes.py       machine fluid boxes joined to a pipe of another fluid, inputs no pipe reaches
//! nets        nets.py        one item's belt networks by the check's net ids: makers, users, sinks, sources
//! ```
//!
//! An output folder is either layout: verify.py's (the Kotlin version's run folder, the report beside plan.json,
//! resume/job.json and blocks.json) or a Rust run folder's check/ (the plan, the job and emit/blocks.json one level up).
//! The run folder itself and a report file are taken too. Files may be gzipped (`verify_report.json.gz`).
//!
//! The game data is the job's data file (its "data", else the built-in recipes.json), or the one `--recipes` names,
//! found as the check finds it ([crate::inputs::data_text]). The scripts had fixed defaults instead (data/pyanodon.json
//! or recipes.json), so a base game report read with Pyanodon's recipes, or the other way round.

pub mod belts;
pub mod chains;
pub mod nets;
pub mod pipes;
pub mod shortfall;
pub mod stall;
pub mod starve;
pub mod why;

use crate::inputs::{built_plan_path, data_text, is_rust_run, run_files};
use crate::py::{fixed, ljust, repr_value, rjust, str_value, PyNum};
use anyhow::{bail, Context, Result};
use fo_core::data::{Ingredient, LogisticsData, Map, Recipe};
use serde::Deserialize;
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

/// A check's output as the analysis tools read it.
#[derive(Clone, Debug)]
pub struct CheckOut {
    /// The folder the report is in.
    pub dir: PathBuf,
    /// verify_report.json.
    pub report: Value,
    /// The plan the factory was built from: the blocks' rebalanced plan when the run wrote one, else plan.json (as the
    /// check itself judges, [built_plan_path]).
    pub plan: Option<Value>,
    /// The job.
    pub job: Option<Value>,
    /// blocks.json: each block's place in the factory.
    pub blocks: Option<Value>,
}

/// A JSON file, or the same file gzipped (`<path>.gz`); none when neither is there.
pub fn read_json_opt(path: &Path) -> Result<Option<Value>> {
    let gz = PathBuf::from(format!("{}.gz", path.display()));
    let text = if path.is_file() {
        std::fs::read_to_string(path).with_context(|| path.display().to_string())?
    } else if gz.is_file() {
        let mut s = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(&gz)?)
            .read_to_string(&mut s)
            .with_context(|| gz.display().to_string())?;
        s
    } else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_str(&text).with_context(|| path.display().to_string())?))
}

/// Does [dir] hold a report (plain or gzipped)?
fn has_report(dir: &Path) -> bool {
    dir.join("verify_report.json").is_file() || dir.join("verify_report.json.gz").is_file()
}

impl CheckOut {
    /// The output at [path]: a folder with verify_report.json (verify.py's out folder, or a Rust run folder's check/),
    /// a Rust run folder (its check/), or a report file (the other files from its folder).
    pub fn load(path: &Path) -> Result<CheckOut> {
        let (dir, report_file) = if path.is_file() {
            let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
            (dir, path.to_path_buf())
        } else if has_report(path) {
            (path.to_path_buf(), path.join("verify_report.json"))
        } else if is_rust_run(path) && has_report(&path.join("check")) {
            (path.join("check"), path.join("check/verify_report.json"))
        } else {
            bail!(
                "no verify_report.json in {} (a check's output folder, a run folder's check/, or the report)",
                path.display()
            );
        };
        let report = if report_file.extension().is_some_and(|e| e == "gz") {
            let mut s = String::new();
            flate2::read::GzDecoder::new(std::fs::File::open(&report_file)?).read_to_string(&mut s)?;
            serde_json::from_str(&s).with_context(|| report_file.display().to_string())?
        } else {
            read_json_opt(&report_file)?.with_context(|| format!("{} is missing", report_file.display()))?
        };
        CheckOut::with_report(dir, report)
    }

    /// The output folder of a check that may not have written its report yet (a running one): its plan, job and
    /// blocks.json, the report null when there is none. [path] is the out folder, or a Rust run folder (its check/).
    pub fn without_report(path: &Path) -> Result<CheckOut> {
        if has_report(path) || (is_rust_run(path) && has_report(&path.join("check"))) || path.is_file() {
            return CheckOut::load(path);
        }
        let dir = if is_rust_run(path) { path.join("check") } else { path.to_path_buf() };
        CheckOut::with_report(dir, Value::Null)
    }

    /// The name of the run the output belongs to: its folder's, or for a Rust run folder's check/, the run's.
    pub fn run_name(&self) -> String {
        let dir = self.dir.canonicalize().unwrap_or_else(|_| self.dir.clone());
        let run = dir.parent().filter(|p| dir.file_name().is_some_and(|n| n == "check") && is_rust_run(p));
        run.unwrap_or(&dir).file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    fn with_report(dir: PathBuf, report: Value) -> Result<CheckOut> {
        // A Rust run folder's check/: the run's files one level up.
        let run = dir.parent().filter(|p| dir.file_name().is_some_and(|n| n == "check") && is_rust_run(p));
        let (plan, job, blocks) = match run {
            Some(run) => {
                let (_, job, _, plan, _) = run_files(run);
                (plan, job, run.join("emit/blocks.json"))
            }
            None => {
                // (built_plan_path looks for plain files; a gzipped rebalanced plan counts too.)
                let reb = dir.join("plan_rebalanced.json");
                let plan = if reb.is_file() || dir.join("plan_rebalanced.json.gz").is_file() {
                    reb
                } else {
                    built_plan_path(&dir)
                };
                (plan, dir.join("resume/job.json"), dir.join("blocks.json"))
            }
        };
        Ok(CheckOut {
            report,
            plan: read_json_opt(&plan)?,
            job: read_json_opt(&job)?,
            blocks: read_json_opt(&blocks)?,
            dir,
        })
    }

    /// The report's machines.
    pub fn machines(&self) -> &[Value] {
        list(self.report.get("machines"))
    }

    /// Seconds measured (the report's measured_s).
    pub fn measured_s(&self) -> f64 {
        num(self.report.get("measured_s"))
    }

    /// The job's target items.
    pub fn targets(&self) -> Vec<String> {
        let ts = self.job.as_ref().and_then(|j| j.get("targets"));
        list(ts).iter().filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_string)).collect()
    }
}

/// The parts of the game data the analysis tools read: recipes (ingredients, products, crafting time), entity sizes
/// and the underground belts' reach.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct GameData {
    pub recipes: Map<Recipe>,
    pub entities: Map<Value>,
    pub logistics: Option<LogisticsData>,
}

impl GameData {
    /// The data file [name] (a path, else a file built into the optimizer).
    pub fn load(name: &str, repo: &Path) -> Result<GameData> {
        let text = data_text(name, repo).with_context(|| format!("game data {name}: no such file"))?;
        GameData::parse(&text).with_context(|| name.to_string())
    }

    pub fn parse(text: &str) -> Result<GameData> {
        serde_json::from_str(text).context("reading game data")
    }

    /// The data of [out]'s job ([file] if given, else the job's "data", else the built-in recipes.json).
    pub fn for_out(out: &CheckOut, file: Option<&str>, repo: &Path) -> Result<GameData> {
        let from_job = out.job.as_ref().and_then(|j| j.get("data")).and_then(Value::as_str).filter(|d| !d.is_empty());
        GameData::load(file.or(from_job).unwrap_or("recipes.json"), repo)
    }

    /// The recipe a machine runs (its name without tag or quality).
    pub fn recipe(&self, name: &str) -> Option<&Recipe> {
        self.recipes.get(crate::py::base(name))
    }

    /// Tiles a side of a machine (the scripts took the width for both: every crafting machine in use is square).
    pub fn size_of(&self, entity: &str) -> i64 {
        let e = self.entities.get(entity);
        let side = |k: &str| e.and_then(|e| e.get(k)).and_then(Value::as_f64).filter(|w| *w != 0.0);
        side("tile_width").or_else(|| side("width")).map_or(3, |w| w as i64)
    }

    /// The tiles an underground belt spans at most: from the data (mods change it: Pyanodon's express ones span 33),
    /// else the base game's (10 express or turbo, 8 fast, 6 basic).
    pub fn underground_reach(&self, name: &str) -> i64 {
        let from_data = self
            .logistics
            .as_ref()
            .and_then(|l| l.undergrounds.as_ref())
            .and_then(|us| us.iter().find(|u| u.name == name && u.max_distance != 0))
            .map(|u| u.max_distance as i64);
        from_data.unwrap_or(if name.contains("express") || name.contains("turbo") {
            10
        } else if name.contains("fast") {
            8
        } else {
            6
        })
    }
}

/// Items of [item] a craft of [r] makes, on average: chances (Factorio 2.1's independent and shared probability) and a
/// range's middle counted. The scripts counted every product at its full amount, whatever its chance.
pub fn made_per_craft(r: &Recipe, item: &str) -> f64 {
    crate::py::fsum(r.products.iter().filter(|p| p.name == item).map(|p| p.expected_amount()))
}

/// Items of [item] a craft of [r] takes.
pub fn taken_per_craft(r: &Recipe, item: &str) -> f64 {
    crate::py::fsum(r.ingredients.iter().filter(|i| i.name == item).map(|i| i.amount))
}

/// Does a fluid ingredient take fluid at [temp]? Its minimum and maximum, or its one temperature, bound it (the
/// scripts read the minimum and maximum only).
pub fn takes_temperature(i: &Ingredient, temp: f64) -> bool {
    let lo = i.minimum_temperature.or(i.temperature);
    let hi = i.maximum_temperature.or(i.temperature);
    lo.is_none_or(|lo| temp >= lo) && hi.is_none_or(|hi| temp <= hi)
}

/// How much of fluid ingredient [i] machine [m]'s input boxes hold at a temperature it takes; none when the report
/// has no fluid boxes for the machine (older checks).
pub fn fluid_held(m: &Value, i: &Ingredient) -> Option<f64> {
    let boxes = m.get("fluids").filter(|b| !b.is_null())?;
    Some(crate::py::fsum(
        list(Some(boxes))
            .iter()
            .filter(|b| s(b.get("io")) == "input" && s(b.get("name")) == i.name)
            .filter(|b| takes_temperature(i, num(b.get("temperature"))))
            .map(|b| num(b.get("amount"))),
    ))
}

/// A JSON list (Lua writes an empty one as `{}`; missing is empty too).
pub fn list(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::Array(a)) => a,
        _ => &[],
    }
}

/// A JSON object's entries (missing or not an object: none).
pub fn entries(v: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    v.and_then(Value::as_object).into_iter().flat_map(|o| o.iter())
}

/// A number (missing or not a number: 0).
pub fn num(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}

/// A string (missing or not a string: empty).
pub fn s(v: Option<&Value>) -> &str {
    v.and_then(Value::as_str).unwrap_or("")
}

/// `d.get(k, 0)` of a JSON object [d] as Python prints it (an int stays an int).
pub fn get_or_0(d: Option<&Value>, k: &str) -> String {
    d.and_then(|d| d.get(k)).map_or_else(|| "0".into(), str_value)
}

/// A machine's or port's place as Python prints `({x},{y})`.
pub fn at(m: &Value) -> String {
    format!("({},{})", str_value(m.get("x").unwrap_or(&Value::Null)), str_value(m.get("y").unwrap_or(&Value::Null)))
}

/// A place to compare by: the position as floats (Python compares 140 and 140.0 as equal; -0.0 is 0.0).
pub fn place(m: &Value) -> (u64, u64) {
    ((num(m.get("x")) + 0.0).to_bits(), (num(m.get("y")) + 0.0).to_bits())
}

/// `f"{v:w}"` of a JSON value: a number right-aligned, a string left-aligned (as Python aligns them).
pub fn pad(v: Option<&Value>, w: usize) -> String {
    match v {
        Some(Value::String(t)) => ljust(t, w),
        Some(v) => rjust(&str_value(v), w),
        None => rjust("None", w),
    }
}

/// `f"{t[:n]:n}"`: the first [n] characters, left-aligned in [n].
pub fn cut(t: &str, n: usize) -> String {
    ljust(&t.chars().take(n).collect::<String>(), n)
}

/// `f"{v:w.pf}"`.
pub fn ffix(v: f64, w: usize, p: usize) -> String {
    rjust(&fixed(v, p), w)
}

/// str() of a JSON value as an f-string prints it (missing or null: None).
pub fn py_str(v: Option<&Value>) -> String {
    v.map_or_else(|| "None".into(), str_value)
}

/// repr() of an optional JSON value (missing: None).
pub fn repr_opt(v: Option<&Value>) -> String {
    v.map_or_else(|| "None".into(), repr_value)
}

/// Python's sum() of JSON numbers (ints stay an int).
pub fn py_total<'a, I: IntoIterator<Item = &'a Value>>(vs: I) -> PyNum {
    crate::py::py_sum(vs.into_iter().map(PyNum::of))
}

/// Text lines as print() writes them: each with its newline.
pub(crate) fn text(lines: &[String]) -> String {
    let mut t = lines.join("\n");
    if !lines.is_empty() {
        t.push('\n');
    }
    t
}

/// Items on belts as Python's sum of the lanes' counts prints them: whole numbers (the game counts items) without a
/// fraction, any other as repr does.
pub fn whole(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        crate::py::repr_f64(n)
    }
}
