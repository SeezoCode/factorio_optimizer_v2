//! Port of tools/factorio-verify/verify.py's and tools/factory-flow/tag.py's command lines.
//!
//! ```text
//! fo-check <run folder or blueprint file> [verify.py's options]   the check, as verify.py runs it
//! fo-check <target> --level L1c [options]                         with a help level's options first (launch.py)
//! fo-check <target> --dump-params [options]                       the params table and the lines on the way, no game
//!                                  [--dump-blueprint FILE]          (and the blueprint as the game gets it, in FILE)
//! fo-check judge <run folder> [--report FILE] [options]           a saved verify_report.json judged again
//! fo-check tag <run folder> --job FILE [tag.py's options]         tag.py
//! ```

use anyhow::{bail, Context, Result};
use fo_check::inputs::{CheckInputs, GameEnv};
use fo_check::launch::{check, judge_saved, plan, CheckEnd, Control};
use fo_check::options::{Level, Options};
use fo_check::py::dumps;
use fo_check::tag::{recipes_for, tag_run, TagArgs};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e:#}");
            1
        }
    };
    std::process::exit(code);
}

/// Takes `--name value` (or `--name=value`) out of [args].
fn take_value(args: &mut Vec<String>, name: &str) -> Result<Option<String>> {
    let prefix = format!("{name}=");
    if let Some(i) = args.iter().position(|a| a == name) {
        if i + 1 >= args.len() {
            bail!("argument {name}: expected one argument");
        }
        let v = args.remove(i + 1);
        args.remove(i);
        return Ok(Some(v));
    }
    if let Some(i) = args.iter().position(|a| a.starts_with(&prefix)) {
        return Ok(Some(args.remove(i)[prefix.len()..].to_string()));
    }
    Ok(None)
}

/// Takes the flag [name] out of [args].
fn take_flag(args: &mut Vec<String>, name: &str) -> bool {
    match args.iter().position(|a| a == name) {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    }
}

/// verify.py's options and its one positional (the target), after a help level's flags when --level is given.
fn options(mut args: Vec<String>) -> Result<(PathBuf, Options)> {
    let args = match take_value(&mut args, "--level")? {
        Some(l) => Level::parse(&l)?.flags_for(&args),
        None => args,
    };
    let (pos, o) = Options::parse_args(&args)?;
    match pos.as_slice() {
        [t] => Ok((PathBuf::from(t), o)),
        [] => bail!("the following arguments are required: target"),
        _ => bail!("unrecognized arguments: {}", pos[1..].join(" ")),
    }
}

fn inputs(target: &Path, o: &Options) -> Result<CheckInputs> {
    CheckInputs::load(target, o.job.as_deref().map(Path::new), o.ports.as_deref().map(Path::new))
}

fn run(args: &[String]) -> Result<i32> {
    match args.first().map(String::as_str) {
        Some("tag") => return tag(args[1..].to_vec()),
        Some("judge") => return judge(args[1..].to_vec()),
        Some("-h" | "--help") | None => {
            // (The usage block of this file's doc comment.)
            let usage: Vec<&str> = include_str!("main.rs")
                .lines()
                .skip_while(|l| !l.ends_with("```text"))
                .skip(1)
                .take_while(|l| !l.ends_with("```"))
                .map(|l| l.trim_start_matches("//!").trim_start())
                .collect();
            println!("{}", usage.join("\n"));
            return Ok(0);
        }
        _ => {}
    }
    let mut args = args.to_vec();
    let dump = take_flag(&mut args, "--dump-params");
    let dump_bp = take_value(&mut args, "--dump-blueprint")?;
    let (target, o) = options(args)?;
    let env = GameEnv::from_env();
    let inputs = inputs(&target, &o)?;
    if dump {
        let p = plan(&inputs, &o, &env)?;
        for l in &p.prepared.lines {
            println!("{l}");
        }
        println!("mods: {}", p.mods.enabled.join(", "));
        println!("{}", dumps(&p.prepared.params));
        if let Some(path) = dump_bp {
            std::fs::write(&path, &p.prepared.blueprint).with_context(|| path.clone())?;
        }
        return Ok(0);
    }
    let stop = AtomicBool::new(false);
    let on_line = |l: &str| println!("{l}");
    let ctl = Control { on_line: &on_line, stop: &stop };
    match check(&inputs, &o, &env, &ctl)? {
        CheckEnd::Done(r) => Ok(if r.verdict.passed { 0 } else { 1 }),
        CheckEnd::ExportOnly | CheckEnd::Stopped => Ok(0),
    }
}

/// A saved verify_report.json judged again (the run folder's, or --report FILE), printed as verify.py printed it.
fn judge(mut args: Vec<String>) -> Result<i32> {
    let report_file = take_value(&mut args, "--report")?;
    let (target, o) = options(args)?;
    let inputs = inputs(&target, &o)?;
    let report_file = match report_file {
        Some(f) => PathBuf::from(f),
        None => inputs.out.clone().context("--report is needed for a bare blueprint")?.join("verify_report.json"),
    };
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(&report_file).context(report_file.display().to_string())?)?;
    let v = judge_saved(&report, &inputs, &o);
    print!("{}", v.text);
    let path = inputs.out.as_ref().map(|d| d.join("verify_report.json").display().to_string());
    print!("{}", v.tail(path.as_deref()));
    Ok(if v.passed { 0 } else { 1 })
}

/// tag.py's command line: the run's blueprint tagged for the factory-flow mod, the built copy's parts merged in.
fn tag(mut args: Vec<String>) -> Result<i32> {
    let job = take_value(&mut args, "--job")?.context("the following arguments are required: --job")?;
    let blueprint = take_value(&mut args, "--blueprint")?.unwrap_or_else(|| "best_output_string.txt".into());
    let recipes_file = take_value(&mut args, "--recipes")?;
    let built = take_value(&mut args, "--built")?;
    let deep = take_value(&mut args, "--loop-deep")?.map(|d| d.parse::<i64>()).transpose()?;
    let merge_only = take_flag(&mut args, "--merge-only");
    let output = match take_value(&mut args, "-o")? {
        Some(o) => Some(o),
        None => take_value(&mut args, "--output")?,
    };
    let [out] = args.as_slice() else { bail!("usage: fo-check tag <out> --job FILE [options]") };
    let job: Value = serde_json::from_str(&std::fs::read_to_string(&job).context(job.clone())?)?;
    // (tag.py opens the data file as given, from the working folder; none when it is not there.)
    let recipes = recipes_for(&job, recipes_file.as_deref(), &std::env::current_dir()?)?;
    let read = |p: &str| -> Result<String> { std::fs::read_to_string(p).context(p.to_string()) };
    let a = TagArgs {
        job,
        blueprint: Some(blueprint),
        recipes: recipes_file,
        built: built.as_deref().map(read).transpose()?,
        loop_deep: deep,
        merge_only,
        output: output.map(PathBuf::from),
    };
    let (t, path) = tag_run(Path::new(out), &a, &recipes)?;
    std::fs::write(&path, &t.blueprint)?;
    for l in &t.lines {
        println!("{l}");
    }
    Ok(0)
}
