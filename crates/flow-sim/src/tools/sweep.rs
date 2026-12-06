//! Port of tools/flow-sim/sweep.py: rule variants of the flow program against several models and seeds.
//!
//! ```text
//! flow-sim sweep --models logi_x3:3,chem_s1:4,py2_s1:8 [--seeds 1,2,3] [--jobs 2] \
//!     [--variant base --variant 'quiet:p.loop_quiet == true=>p.loop_quiet ~= false' ...] [--out file.json] \
//!     [--native] [--progs DIR] [--limit-speed 12] [--data FILE | --no-upgrade]
//! ```
//!
//! A variant is `name` (the programs as they are), `name:old=>new[;;old=>new...]` (literal replacements in a copy of
//! flow.lua; each `old` must occur) or `name:k=v[,k=v...]` (settings of every flow cell, the simulator's --set); a tail
//! `@--flag @--flag` passes the simulator's run options (e.g. `name:k=v@--loop-belts`, `name@--loop-belts`). Each model
//! `run:hours` is the run's model (solves/<run>/flow_sim_model.json, or a run folder's) run that many game hours.
//! Prints each run as it ends, then per variant and model the verdicts, the mean of the port's share of plan over the
//! seeds and each seed's; with --out, every run as JSON (variant, run, hours, seed, by_hour, pct, verdict).
//!
//! Why: one run of a big looped factory is luck in part (which inserter swings first, random products); a rule change
//! is worth keeping when it helps over several seeds without hurting the factories that pass.
//!
//! A run slower than --limit-speed times real time (game hours x 3600 / speed wall seconds, 15 minutes at least) is
//! stopped and counts as TIMEOUT: some rule variants put a model into a state where it crawls.
//!
//! Changed from the script: the runs go in this process, --jobs at a time (the script ran the binary and read its
//! printed lines back); the share of plan is the first port's whose share is a number, rounded to 0.1 as the binary
//! prints it, as the script read it; a run that panics is said on stderr and counts as `?`. An old export is upgraded
//! as it is read ([crate::upgrade]). Two variants with one name are refused (the script stopped on the copy).

use super::RunDir;
use crate::run::{Options, Sim};
use crate::upgrade::Data;
use anyhow::{bail, Context, Result};
use fo_check::py::{dumps_indent, fixed, float_value, fsum, ljust, obj, repr_f64, rjust};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::Instant;

pub const USAGE: &str =
    "flow-sim sweep --models RUN:HOURS[,RUN:HOURS...] [--seeds 1,2,3] [--jobs 2] [--variant SPEC ...] \
[--out FILE] [--native] [--progs DIR] [--limit-speed 12] [--data FILE | --no-upgrade]";

/// The script's LIMIT_SPEED: a run slower than this many times real time is stopped.
pub const LIMIT_SPEED: f64 = 12.0;

#[derive(Clone, Debug)]
pub struct SweepArgs {
    /// (run, game hours)
    pub models: Vec<(String, f64)>,
    pub seeds: Vec<u64>,
    pub variants: Vec<String>,
    pub jobs: usize,
    pub out: Option<PathBuf>,
    pub native: bool,
    pub progs: Option<String>,
    pub limit_speed: f64,
    pub data: Data,
}

pub fn parse(args: &[String]) -> Result<SweepArgs> {
    let mut a = super::Args::new(args, USAGE);
    let Some(models) = a.value("--models")? else {
        bail!("the following arguments are required: --models\nusage: {USAGE}")
    };
    let models = models
        .split(',')
        .map(|x| {
            let mut p = x.split(':');
            let run = p.next().unwrap_or_default().to_string();
            let h = p.next().and_then(|h| h.trim().parse::<f64>().ok());
            h.map(|h| (run, h)).with_context(|| format!("--models: {x:?} is not run:hours\nusage: {USAGE}"))
        })
        .collect::<Result<Vec<_>>>()?;
    let seeds = a
        .value("--seeds")?
        .unwrap_or("1,2,3".into())
        .split(',')
        .map(|s| s.trim().parse::<u64>().with_context(|| format!("--seeds: {s:?} is not a seed")))
        .collect::<Result<Vec<_>>>()?;
    let variants = a.values("--variant")?;
    let jobs = a.num::<usize>("--jobs")?.unwrap_or(2).max(1);
    let out = a.value("--out")?.map(PathBuf::from);
    let native = a.flag("--native");
    let progs = a.value("--progs")?;
    let limit_speed = a.num::<f64>("--limit-speed")?.unwrap_or(LIMIT_SPEED);
    let data = super::compare::data_arg(&mut a)?;
    a.positionals(0, 0)?;
    Ok(SweepArgs { models, seeds, variants, jobs, out, native, progs, limit_speed, data })
}

/// A variant: its name, programs folder, the cells' settings (the simulator's --set) and run flags.
#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub name: String,
    pub programs: PathBuf,
    pub sets: String,
    pub flags: Vec<String>,
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to).with_context(|| to.display().to_string())?;
    for e in std::fs::read_dir(from).with_context(|| from.display().to_string())? {
        let e = e?;
        let p = e.path();
        if e.file_type()?.is_dir() {
            copy_dir(&p, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, to.join(e.file_name())).with_context(|| p.display().to_string())?;
        }
    }
    Ok(())
}

/// make_variant: [spec]'s programs, copied from [progs] into [base]/<name> (its replacements made in flow.lua).
pub fn make_variant(spec: &str, base: &Path, progs: &Path) -> Result<Variant> {
    let mut parts = spec.split('@');
    let spec = parts.next().unwrap_or_default();
    let flags: Vec<String> = parts.map(str::trim).filter(|f| !f.is_empty()).map(str::to_string).collect();
    let (name, reps) = spec.split_once(':').unwrap_or((spec, ""));
    let d = base.join(name);
    if d.exists() {
        bail!("variant {name}: given twice");
    }
    copy_dir(progs, &d)?;
    if !reps.is_empty() && !reps.contains("=>") && reps.contains('=') {
        return Ok(Variant { name: name.into(), programs: d, sets: reps.into(), flags });
    }
    if !reps.is_empty() {
        let p = d.join("flow.lua");
        let mut s = std::fs::read_to_string(&p).with_context(|| p.display().to_string())?;
        for r in reps.split(";;") {
            let (old, new) = r.split_once("=>").unwrap_or((r, ""));
            if !s.contains(old) {
                bail!("variant {name}: not found in flow.lua: {}", fo_check::py::repr_str(old));
            }
            s = s.replace(old, new);
        }
        std::fs::write(&p, s).with_context(|| p.display().to_string())?;
    }
    Ok(Variant { name: name.into(), programs: d, sets: String::new(), flags })
}

/// One run's result.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub variant: String,
    pub run: String,
    pub hours: f64,
    pub seed: u64,
    pub by_hour: Vec<u64>,
    pub pct: Option<f64>,
    /// PASS, FAIL, TIMEOUT, or ? (the run panicked).
    pub verdict: String,
}

impl Outcome {
    pub fn to_json(&self) -> Value {
        obj([
            ("variant".into(), json!(self.variant)),
            ("run".into(), json!(self.run)),
            ("hours".into(), float_value(self.hours)),
            ("seed".into(), json!(self.seed)),
            ("by_hour".into(), json!(self.by_hour)),
            ("pct".into(), self.pct.map_or(Value::Null, float_value)),
            ("verdict".into(), json!(self.verdict)),
        ])
    }

    /// The line printed as the run ends.
    pub fn line(&self) -> String {
        format!(
            "  {} {} seed {}: {} {}% {}",
            ljust(&self.variant, 12),
            ljust(&self.run, 10),
            self.seed,
            self.verdict,
            self.pct.map_or("None".into(), repr_f64),
            super::repr_ints(&self.by_hour.iter().map(|&x| x as i64).collect::<Vec<_>>())
        )
    }
}

/// The run options of a job, from the command line the script gave the binary.
pub fn job_options(v: &Variant, hours: f64, seed: u64, native: bool) -> Result<Options> {
    let mut args: Vec<String> =
        vec!["--hours".into(), repr_f64(hours), "--quiet".into(), "--seed".into(), seed.to_string()];
    args.extend(v.flags.iter().cloned());
    if !v.sets.is_empty() {
        args.extend(["--set".into(), v.sets.clone()]);
    }
    if native {
        args.push("--native".into());
    }
    Options::parse_args(&args).map_err(|e| anyhow::anyhow!("variant {}: {e}", v.name))
}

/// The share of plan the script read from the binary's lines: the first port line's `planned (N%)` with N a number.
fn first_pct(rep: &crate::run::Report) -> Option<f64> {
    rep.ports.values().find_map(|p| {
        let s = format!("{:.1}", p.pct);
        if s.chars().all(|c| c.is_ascii_digit() || c == '.') {
            s.parse().ok()
        } else {
            None
        }
    })
}

/// run_one: [model] (already read) for [hours] game hours with [v]'s programs and [seed]; stopped after [limit] wall
/// seconds.
pub fn run_one(
    v: &Variant,
    run: &str,
    model: &Value,
    hours: f64,
    seed: u64,
    native: bool,
    limit: f64,
) -> Result<Outcome> {
    let o = job_options(v, hours, seed, native)?;
    let programs = v.programs.to_string_lossy().into_owned();
    let mut out = Outcome {
        variant: v.name.clone(),
        run: run.into(),
        hours,
        seed,
        by_hour: vec![],
        pct: None,
        verdict: "?".into(),
    };
    let started = Instant::now();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut sim = Sim::new(model, &programs, &o);
        while !sim.finished() {
            if started.elapsed().as_secs_f64() > limit {
                return None;
            }
            sim.step();
        }
        sim.finish();
        Some(sim.report())
    }));
    match ran {
        Ok(Some(rep)) => {
            out.by_hour = rep.by_hour.clone();
            out.pct = first_pct(&rep);
            out.verdict = if rep.pass { "PASS" } else { "FAIL" }.into();
        }
        Ok(None) => out.verdict = "TIMEOUT".into(),
        Err(e) => {
            let why = e.downcast_ref::<String>().cloned().or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()));
            eprintln!("{} {} seed {seed}: the run stopped: {}", v.name, run, why.unwrap_or_default());
        }
    }
    Ok(out)
}

/// The table after the runs: per variant and model, the verdicts, the mean share of plan and each seed's.
pub fn table(variants: &[String], models: &[(String, f64)], res: &[Outcome]) -> Vec<String> {
    let mut out = vec![format!(
        "{} {} {} {}  per seed",
        ljust("variant", 12),
        ljust("model", 10),
        rjust("pass", 5),
        rjust("mean %", 7)
    )];
    for vn in variants {
        for (run, _) in models {
            let rs: Vec<&Outcome> = res.iter().filter(|r| &r.variant == vn && &r.run == run).collect();
            let pcts: Vec<f64> = rs.iter().filter_map(|r| r.pct).collect();
            let mean = if pcts.is_empty() { f64::NAN } else { fsum(pcts.iter().copied()) / pcts.len() as f64 };
            let passes = rs.iter().filter(|r| r.verdict == "PASS").count();
            let seeds: Vec<String> = rs.iter().map(|r| r.pct.map_or("None".into(), repr_f64)).collect();
            out.push(format!(
                "{} {} {}/{} {}  {}",
                ljust(vn, 12),
                ljust(run, 10),
                rjust(&passes.to_string(), 2),
                ljust(&rs.len().to_string(), 2),
                rjust(&fixed(mean, 1), 7),
                seeds.join("  ")
            ));
        }
    }
    out
}

/// A scratch folder of its own (sweep_<pid>_<n> under [base]).
fn scratch_dir(base: &Path) -> Result<PathBuf> {
    for n in 0..1000u32 {
        let d = base.join(format!("sweep_{}_{n}", std::process::id()));
        if std::fs::create_dir_all(base).is_ok() && std::fs::create_dir(&d).is_ok() {
            return Ok(d);
        }
    }
    bail!("no scratch folder in {}", base.display())
}

/// sweep.py: lines go to [say] (each run's as it ends, in the order of the jobs).
pub fn sweep(a: &SweepArgs, say: &mut dyn FnMut(&str)) -> Result<Vec<Outcome>> {
    let progs = PathBuf::from(super::programs(a.progs.as_deref()));
    let tmp = scratch_dir(&super::scratch())?;
    let res = sweep_in(a, &progs, &tmp, say);
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

fn sweep_in(a: &SweepArgs, progs: &Path, tmp: &Path, say: &mut dyn FnMut(&str)) -> Result<Vec<Outcome>> {
    let specs = if a.variants.is_empty() { vec!["base".to_string()] } else { a.variants.clone() };
    let variants = specs.iter().map(|s| make_variant(s, tmp, progs)).collect::<Result<Vec<_>>>()?;
    for v in &variants {
        job_options(v, 1.0, 1, a.native)?;
    }
    let mut jobs = vec![];
    for v in &variants {
        for (run, hours) in &a.models {
            for &seed in &a.seeds {
                jobs.push((v, run.as_str(), *hours, seed));
            }
        }
    }
    let paths: Vec<(String, PathBuf)> = a.models.iter().map(|(r, _)| (r.clone(), RunDir::find(r).model())).collect();
    let noted = Mutex::new(HashSet::new());
    let read = |run: &str| -> Result<Value> {
        let path = &paths.iter().find(|(r, _)| r == run).expect("a model of the sweep").1;
        let (m, done) = crate::upgrade::read_model(path, &a.data)?;
        if let Some(n) = done.note() {
            if noted.lock().unwrap().insert(run.to_string()) {
                eprintln!("{}: {}", path.display(), n);
            }
        }
        Ok(m)
    };
    let next = AtomicUsize::new(0);
    let (tx, rx) = mpsc::channel::<(usize, Result<Outcome>)>();
    let mut res: Vec<Option<Outcome>> = vec![None; jobs.len()];
    let mut failed = None;
    std::thread::scope(|s| {
        for _ in 0..a.jobs.min(jobs.len()) {
            let tx = tx.clone();
            let (jobs, next, read) = (&jobs, &next, &read);
            s.spawn(move || loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(&(v, run, hours, seed)) = jobs.get(i) else { break };
                let limit = f64::max(900.0, hours * 3600.0 / a.limit_speed);
                let r = read(run).and_then(|m| run_one(v, run, &m, hours, seed, a.native, limit));
                if tx.send((i, r)).is_err() {
                    break;
                }
            });
        }
        drop(tx);
        let mut shown = 0;
        for (i, r) in rx {
            match r {
                Ok(o) => res[i] = Some(o),
                Err(e) => {
                    // (stop handing out jobs; the ones running end)
                    next.store(usize::MAX / 2, Ordering::Relaxed);
                    failed.get_or_insert(e);
                }
            }
            while shown < res.len() && res[shown].is_some() {
                say(&res[shown].as_ref().unwrap().line());
                shown += 1;
            }
        }
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let res: Vec<Outcome> = res.into_iter().flatten().collect();
    say("");
    let names: Vec<String> = variants.iter().map(|v| v.name.clone()).collect();
    for l in table(&names, &a.models, &res) {
        say(&l);
    }
    if let Some(p) = &a.out {
        let v = Value::Array(res.iter().map(Outcome::to_json).collect());
        std::fs::write(p, dumps_indent(&v, 1)).with_context(|| p.display().to_string())?;
    }
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variants() {
        let base = std::env::temp_dir().join(format!("flow_sim_sweep_test_{}", std::process::id()));
        let progs = base.join("progs");
        std::fs::create_dir_all(progs.join("lib")).unwrap();
        std::fs::write(progs.join("flow.lua"), "local quiet = p.loop_quiet == true\n").unwrap();
        std::fs::write(progs.join("lib/x.lua"), "x").unwrap();
        let out = base.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let v = make_variant("quiet:p.loop_quiet == true=>p.loop_quiet ~= false@--loop-belts", &out, &progs).unwrap();
        assert_eq!(v.flags, vec!["--loop-belts".to_string()]);
        assert_eq!(
            std::fs::read_to_string(v.programs.join("flow.lua")).unwrap(),
            "local quiet = p.loop_quiet ~= false\n"
        );
        assert!(v.programs.join("lib/x.lua").exists());
        let s = make_variant("lean:loop_quiet=1,x=true", &out, &progs).unwrap();
        assert_eq!(s.sets, "loop_quiet=1,x=true");
        let o = job_options(&s, 3.0, 2, true).unwrap();
        assert_eq!((o.hours, o.seed, o.native, o.loop_belts), (Some(3.0), Some(2), true, false));
        assert_eq!(o.set, vec![("loop_quiet".into(), json!(1.0)), ("x".into(), json!(true))]);
        assert!(make_variant("lean:x=1", &out, &progs).is_err());
        assert!(make_variant("bad:nothing here=>x", &out, &progs).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn lines() {
        let r = |v: &str, run: &str, seed, pct, verdict: &str| Outcome {
            variant: v.into(),
            run: run.into(),
            hours: 3.0,
            seed,
            by_hour: vec![0, 12],
            pct,
            verdict: verdict.into(),
        };
        let res = vec![r("base", "logi_x3", 1, Some(98.5), "PASS"), r("base", "logi_x3", 2, None, "TIMEOUT")];
        assert_eq!(res[0].line(), "  base         logi_x3    seed 1: PASS 98.5% [0, 12]");
        assert_eq!(res[1].line(), "  base         logi_x3    seed 2: TIMEOUT None% [0, 12]");
        let t = table(&["base".into(), "x".into()], &[("logi_x3".into(), 3.0)], &res);
        assert_eq!(t[0], "variant      model       pass  mean %  per seed");
        assert_eq!(t[1], "base         logi_x3     1/2     98.5  98.5  None");
        assert_eq!(t[2], "x            logi_x3     0/0      nan  ");
        assert_eq!(
            dumps_indent(&res[0].to_json(), 1),
            "{\n \"variant\": \"base\",\n \"run\": \"logi_x3\",\n \"hours\": 3.0,\n \"seed\": 1,\n \"by_hour\": [\n  0,\n  12\n ],\n \"pct\": 98.5,\n \"verdict\": \"PASS\"\n}"
        );
    }
}
