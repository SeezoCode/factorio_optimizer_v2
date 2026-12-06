//! The flow simulator's helper tools, ports of the scripts in tools/flow-sim (subcommands of the `flow-sim` binary):
//!
//! ```text
//! compare   compare.py    the simulator against the game on one run: target crafts by hour, recipes most apart
//! replay    replay.py     a past check run in the simulator with the code of its day (that day's check rebuilds it in
//!                         the game, export only), then compare
//! verdicts  verdicts.py   every replayed run's model verdict beside the game's
//! series    series.py     where the simulator first parts from a game sampled while it ran (crafts by recipe)
//! mseries   mseries.py    machine by machine against a recorded game start
//! supply    supply.py     the planned supply of each item on each belt network against its users' planned intake
//! sweep     sweep.py      rule variants of the flow program against models and seeds
//! upgrade   add_fuel_cats.py, fix_probs.py, add_util.py: an old export's missing fields (applied as it is read,
//!           see [crate::upgrade]; the subcommand shows them or writes the upgraded model)
//! ```
//!
//! What needs the game or a running check lives in fo-check, whose launcher, RCON and record of running checks these
//! use: `fo-check export-live` (export_live.py), `fo-check dump-protos` (dump_protos.py) and `fo-check sandbox`
//! (tools/flow-combinator/test/sandbox.py). compare reads a running check's timeline through fo-check's probe.
//!
//! A run is named as the scripts named it, `<run>` for solves/<run> (in the working directory, else the
//! repository's), or by its folder: an old campaign folder (cmd.txt, verify_report.json, flow_sim_model.json) or a run
//! folder of `fo` (check/verify_report.json, sim/model.json.gz). The scripts ran the flow-sim binary and read its
//! printed lines and report back; these run the model in the same process and print what the binary prints.

pub mod compare;
pub mod replay;
pub mod series;
pub mod supply;
pub mod sweep;
pub mod upgrade;
pub mod verdicts;

use crate::run::{find_programs, Options, Report, Sim};
use anyhow::{bail, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// A tool's command line: options taken out by name, the rest positional.
pub struct Args {
    v: Vec<String>,
    usage: String,
}

impl Args {
    pub fn new(v: &[String], usage: &str) -> Args {
        Args { v: v.to_vec(), usage: usage.to_string() }
    }

    /// `--name value` (or `--name=value`), taken out.
    pub fn value(&mut self, name: &str) -> Result<Option<String>> {
        let prefix = format!("{name}=");
        if let Some(i) = self.v.iter().position(|a| a == name) {
            if i + 1 >= self.v.len() {
                bail!("argument {name}: expected one argument\nusage: {}", self.usage);
            }
            let v = self.v.remove(i + 1);
            self.v.remove(i);
            return Ok(Some(v));
        }
        if let Some(i) = self.v.iter().position(|a| a.starts_with(&prefix)) {
            return Ok(Some(self.v.remove(i)[prefix.len()..].to_string()));
        }
        Ok(None)
    }

    /// Every `--name value`, in order.
    pub fn values(&mut self, name: &str) -> Result<Vec<String>> {
        let mut out = vec![];
        while let Some(v) = self.value(name)? {
            out.push(v);
        }
        Ok(out)
    }

    /// `--name value` as a number.
    pub fn num<T: std::str::FromStr>(&mut self, name: &str) -> Result<Option<T>> {
        match self.value(name)? {
            Some(v) => match v.parse() {
                Ok(x) => Ok(Some(x)),
                Err(_) => bail!("argument {name}: invalid value: '{v}'\nusage: {}", self.usage),
            },
            None => Ok(None),
        }
    }

    /// The flag [name], taken out.
    pub fn flag(&mut self, name: &str) -> bool {
        match self.v.iter().position(|a| a == name) {
            Some(i) => {
                self.v.remove(i);
                true
            }
            None => false,
        }
    }

    /// The positionals left, between [min] and [max] of them, no option left over.
    pub fn positionals(self, min: usize, max: usize) -> Result<Vec<String>> {
        if let Some(o) = self.v.iter().find(|a| a.starts_with("--")) {
            bail!("unrecognized argument: {o}\nusage: {}", self.usage);
        }
        if self.v.len() < min {
            bail!("missing arguments\nusage: {}", self.usage);
        }
        if self.v.len() > max {
            bail!("unrecognized arguments: {}\nusage: {}", self.v[max..].join(" "), self.usage);
        }
        Ok(self.v)
    }
}

/// A run's folder and what the tools read from it.
#[derive(Clone, Debug)]
pub struct RunDir {
    /// The run's name (the folder's).
    pub name: String,
    pub dir: PathBuf,
}

impl RunDir {
    /// [run]: a folder, or a name in solves/ (the working directory's, else the repository's).
    pub fn find(run: &str) -> RunDir {
        let p = Path::new(run);
        if p.is_dir() {
            let name = p
                .canonicalize()
                .ok()
                .and_then(|c| c.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| run.to_string());
            return RunDir { name, dir: p.to_path_buf() };
        }
        let here = Path::new("solves").join(run);
        let dir = if here.is_dir() { here } else { solves_root().join(run) };
        RunDir { name: run.to_string(), dir }
    }

    /// The first of [names] in the folder that exists, else the first.
    fn first(&self, names: &[&str]) -> PathBuf {
        names.iter().map(|n| self.dir.join(n)).find(|p| p.exists()).unwrap_or_else(|| self.dir.join(names[0]))
    }

    /// The model exported at the build (flow_sim_model.json, the check's export in check/), else the model the sim
    /// phase built (sim/model.json.gz).
    pub fn model(&self) -> PathBuf {
        self.first(&[
            "flow_sim_model.json",
            "flow_sim_model.json.gz",
            "check/flow_sim_model.json",
            "check/flow_sim_model.json.gz",
            "sim/model.json.gz",
        ])
    }

    /// The game's report of a finished check (verify_report.json; a run folder's check/verify_report.json).
    pub fn game_report(&self) -> Option<PathBuf> {
        ["verify_report.json", "check/verify_report.json"].iter().map(|n| self.dir.join(n)).find(|p| p.is_file())
    }
}

/// The solves/ folder of the working directory when there is one, else the repository's.
pub fn solves_root() -> PathBuf {
    let here = PathBuf::from("solves");
    if here.is_dir() {
        here
    } else {
        crate::upgrade::repo().join("solves")
    }
}

/// The flow programs: [given], else the repository's (searched from the binary's folder, then the working directory).
pub fn programs(given: Option<&str>) -> String {
    if let Some(p) = given.filter(|p| !p.is_empty()) {
        return p.to_string();
    }
    let exe = std::env::current_exe().ok();
    exe.as_deref()
        .and_then(Path::parent)
        .and_then(find_programs)
        .or_else(|| find_programs(&std::env::current_dir().ok()?))
        .or_else(|| find_programs(&crate::upgrade::repo()))
        .unwrap_or_default()
}

/// The scratch folder (FLOW_SIM_SCRATCH, else the system's temporary folder).
pub fn scratch() -> PathBuf {
    std::env::var("FLOW_SIM_SCRATCH").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir())
}

/// A model read for a run (an old export's missing fields filled in, said on stderr).
pub fn read_model(path: &Path, data: &crate::upgrade::Data) -> Result<Value> {
    let (m, done) = crate::upgrade::read_model(path, data)?;
    if let Some(n) = done.note() {
        eprintln!("{}: {}", path.display(), n);
    }
    Ok(m)
}

/// A run of [model] with [o] to its end, or until [stop]: the run (for its summary) and its report.
pub fn run(model: &Value, programs: &str, o: &Options, stop: Option<&AtomicBool>) -> (Sim, Report) {
    let mut sim = Sim::new(model, programs, o);
    while !sim.finished() && !stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
        sim.step();
    }
    sim.finish();
    let rep = sim.report();
    (sim, rep)
}

/// A JSON number as Python's int (a float rounded toward zero), 0 when not a number.
pub fn int(v: Option<&Value>) -> i64 {
    match v {
        Some(x) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0),
        None => 0,
    }
}

/// Python's round(x) (to the nearest integer, ties to even).
pub fn round_half_even(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Python's repr() of a list of ints ("[1, 2]"; also Rust's Debug of a Vec).
pub fn repr_ints(v: &[i64]) -> String {
    format!("{:?}", v)
}

/// A Lua table as JSON: a list, or {} when empty (or an object keyed "1", "2", ...), as its entries.
pub fn list(v: Option<&Value>) -> Vec<&Value> {
    crate::model::protos::list(v)
}
