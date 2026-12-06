//! Port of tools/factorio-verify/verify.py's and tools/factory-flow/tag.py's command lines, and of the scripts run by
//! hand beside them (the analysis tools, the probes, blocks.py, bench.py, pack.py).
//!
//! ```text
//! fo-check <run folder or blueprint file> [verify.py's options]   the check, as verify.py runs it
//! fo-check <target> --level L1c [options]                         with a help level's options first (launch.py)
//! fo-check <target> --dump-params [options]                       the params table and the lines on the way, no game
//!                                  [--dump-blueprint FILE]          (and the blueprint as the game gets it, in FILE)
//! fo-check judge <run folder> [--report FILE] [options]           a saved verify_report.json judged again
//! fo-check tag <run folder> --job FILE [tag.py's options]         tag.py
//!
//! A finished check's output (<out>: verify.py's out folder, a run folder or its check/, or the report file):
//! fo-check shortfall <out> [item] [--job FILE] [--depth 8]         from the targets' makers down: what each stood short of
//! fo-check why <out> <recipe> [--depth 8]                          from a recipe's machines down to the roots of their waits
//! fo-check stall <out> [--top 25]                                  per item the idle machines wait for: who made it
//! fo-check starve <out> [--item I] [--slow] [--share 0.9]          a starving machine's feed belts upstream (--dump)
//! fo-check chains <out> <item> [--all]                             one item's belt networks, producers to consumers (--dump)
//! fo-check nets <out> <item>                                       one item's belt networks by the check's net ids (--dump)
//! fo-check pipes <out>                                             fluid boxes on a pipe of another fluid, inputs unreached
//!   (each but pipes takes --recipes FILE: the game data; default the job's data, else the built-in recipes.json)
//!
//! A running check (<check>: its out folder or run folder, that folder's name, or rcon-port:password):
//! fo-check running                                                 the checks running now
//! fo-check live <check> <query.lua> [--mod M] [--set NAME=LUA]...  a Lua query over RCON, its reply printed (live.py)
//! fo-check probe <check> <probe.lua> [--set NAME=LUA]...           the same in the check's own mod (lua.py)
//!   (live and probe: --every S [--rounds N] --append FILE: the query every S seconds while the check runs, each JSON
//!   reply a line of FILE, as samp.sh)
//! fo-check peek <check> [--chain RECIPE | --item ITEM] [--state FILE] [--save FILE] [--recipes FILE]
//!                                                                  recipes behind plan now (peek2.py, chainlive.py, item.py)
//! fo-check sum <check or out> [window hours, 4] [--state FILE] [--save FILE] [--target ITEM]
//!                                                                  a run by the hour (sum.py)
//! fo-check samples <samples.jsonl>... [--items a,b] [--packs a@,b@]   loop samples by the hour (sa.py)
//! fo-check stop <check>... [--kill] [--wait 120]                   checks stopped (a checkpoint first), then clean (stop.sh)
//! fo-check clean [--min-age 600]                                   work folders no running check uses removed (clean.py)
//!
//! fo-check blocks <run> [--job F] [--parallel 3] [--warmup 1800] [--measure 600] [--flow] [--capped] [--only 1,2]
//!                 [--timeout 3600] [--report-only]                 each block checked on its own (blocks.py)
//! fo-check bench <job>... [--label run] [--tuning JSON] [--budget S] [--threads N] [--out DIR] [--warmup 600]
//!                [--measure 600] [--no-game] [--fo PATH]           jobs solved by `fo` and checked in the game (bench.py)
//! fo-check pack [--build DIR]                                      the factory-flow mod zipped for the game (pack.py)
//!
//! The flow simulator's scripts that need the game (the rest are `flow-sim` subcommands):
//! fo-check export-live <check> [out.json]                          the flow simulator's model of a running check, as it
//!                                                                  stands (export_live.py; default: the check's out
//!                                                                  folder, flow_sim_live_<tick>.json)
//! fo-check dump-protos <job.json or data file> -o OUT.json.gz [--timeout 900] [--by-recipe FILE]
//!                                                                  the game's prototypes for the model builder
//!                                                                  (dump_protos.py)
//! fo-check sandbox <lua file>                                      Lua chunks (`--- tick N` between them) in a small game
//!                                                                  with the flow-combinator mod (sandbox.py)
//! ```

use anyhow::{bail, Context, Result};
use fo_check::analysis::{self, starve::StarveArgs, CheckOut, GameData};
use fo_check::inputs::{CheckInputs, GameEnv};
use fo_check::launch::{check, judge_saved, plan, CheckEnd, Control};
use fo_check::options::{Level, Options};
use fo_check::py::dumps;
use fo_check::tag::{recipes_for, tag_run, TagArgs};
use fo_check::{bench, blocks, live, pack, probes, protos, sandbox};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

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

/// Takes every `--name value` out of [args], in order.
fn take_values(args: &mut Vec<String>, name: &str) -> Result<Vec<String>> {
    let mut out = vec![];
    while let Some(v) = take_value(args, name)? {
        out.push(v);
    }
    Ok(out)
}

/// Takes `--name value` as a number, [default] when not given.
fn take_num<T: std::str::FromStr>(args: &mut Vec<String>, name: &str, default: T) -> Result<T> {
    match take_value(args, name)? {
        Some(v) => v.parse().map_err(|_| anyhow::anyhow!("argument {name}: invalid value: '{v}'")),
        None => Ok(default),
    }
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

/// The positionals left in [args] once the options are taken: between [min] and [max] of them, no option left over.
fn positionals(args: Vec<String>, min: usize, max: usize, usage: &str) -> Result<Vec<String>> {
    if let Some(o) = args.iter().find(|a| a.starts_with('-') && a.len() > 1 && a.parse::<f64>().is_err()) {
        bail!("unrecognized arguments: {o}\nusage: {usage}");
    }
    if args.len() < min {
        bail!("the following arguments are required\nusage: {usage}");
    }
    if args.len() > max {
        bail!("unrecognized arguments: {}\nusage: {usage}", args[max..].join(" "));
    }
    Ok(args)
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

fn usage() -> String {
    // (The usage block of this file's doc comment.)
    let lines: Vec<&str> = include_str!("main.rs")
        .lines()
        .skip_while(|l| !l.ends_with("```text"))
        .skip(1)
        .take_while(|l| !l.ends_with("```"))
        .map(|l| l.strip_prefix("//! ").or_else(|| l.strip_prefix("//!")).unwrap_or(l))
        .collect();
    lines.join("\n")
}

fn run(args: &[String]) -> Result<i32> {
    let rest = || args[1..].to_vec();
    match args.first().map(String::as_str) {
        Some("tag") => return tag(rest()),
        Some("judge") => return judge(rest()),
        Some("shortfall") => return shortfall(rest()),
        Some("why") => return why(rest()),
        Some("stall") => return stall(rest()),
        Some("starve") => return starve(rest()),
        Some("chains") => return chains(rest()),
        Some("nets") => return nets(rest()),
        Some("pipes") => return pipes(rest()),
        Some("running") => return running(rest()),
        Some("live") => return live_query(rest(), None),
        Some("probe") => return live_query(rest(), Some(live::VERIFY_MOD)),
        Some("peek") => return peek(rest()),
        Some("sum") => return sum(rest()),
        Some("samples") => return samples(rest()),
        Some("stop") => return stop(rest()),
        Some("clean") => return clean(rest()),
        Some("blocks") => return blocks_cmd(rest()),
        Some("bench") => return bench_cmd(rest()),
        Some("pack") => return pack_cmd(rest()),
        Some("export-live") => return export_live_cmd(rest()),
        Some("dump-protos") => return dump_protos_cmd(rest()),
        Some("sandbox") => return sandbox_cmd(rest()),
        Some("-h" | "--help") | None => {
            println!("{}", usage());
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

fn read_json(path: &str) -> Result<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).with_context(|| path.to_string())?)
        .with_context(|| path.to_string())
}

/// An analysis tool's output folder and game data: <out> and --recipes taken from [args].
fn out_and_data(
    args: &mut Vec<String>,
    usage: &str,
    min: usize,
    max: usize,
) -> Result<(CheckOut, GameData, Vec<String>)> {
    let recipes = take_value(args, "--recipes")?;
    let pos = positionals(std::mem::take(args), min, max, usage)?;
    let out = CheckOut::load(Path::new(&pos[0]))?;
    let data = GameData::for_out(&out, recipes.as_deref(), &GameEnv::from_env().repo)?;
    Ok((out, data, pos[1..].to_vec()))
}

fn shortfall(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check shortfall <out> [item] [--job FILE] [--recipes FILE] [--depth 8]";
    let depth = take_num(&mut args, "--depth", 8i64)?;
    let job = take_value(&mut args, "--job")?;
    let (mut out, data, rest) = out_and_data(&mut args, usage, 1, 2)?;
    if let Some(j) = job {
        out.job = Some(read_json(&j)?);
    }
    let targets = match rest.first() {
        Some(item) => vec![item.clone()],
        None => out.targets(),
    };
    if targets.is_empty() {
        bail!("name the item, or the job (--job) to take its targets (the output folder has no job)\nusage: {usage}");
    }
    print!("{}", analysis::shortfall::shortfall(&out, &data, &targets, depth));
    Ok(0)
}

fn why(mut args: Vec<String>) -> Result<i32> {
    let depth = take_num(&mut args, "--depth", 8i64)?;
    let (out, data, rest) = out_and_data(&mut args, "fo-check why <out> <recipe> [--recipes FILE] [--depth 8]", 2, 2)?;
    print!("{}", analysis::why::why(&out, &data, &rest[0], depth));
    Ok(0)
}

fn stall(mut args: Vec<String>) -> Result<i32> {
    let top = take_num(&mut args, "--top", 25usize)?;
    let (out, data, _) = out_and_data(&mut args, "fo-check stall <out> [--recipes FILE] [--top 25]", 1, 1)?;
    print!("{}", analysis::stall::stall(&out, &data, top));
    Ok(0)
}

fn starve(mut args: Vec<String>) -> Result<i32> {
    let item = take_value(&mut args, "--item")?;
    let slow = take_flag(&mut args, "--slow");
    let share = take_num(&mut args, "--share", 0.9f64)?;
    let usage = "fo-check starve <out> [--item ITEM] [--slow] [--share 0.9] [--recipes FILE]";
    let (out, data, _) = out_and_data(&mut args, usage, 1, 1)?;
    print!("{}", analysis::starve::starve(&out, &data, &StarveArgs { item, slow, share })?);
    Ok(0)
}

fn chains(mut args: Vec<String>) -> Result<i32> {
    let all = take_flag(&mut args, "--all");
    let (out, data, rest) = out_and_data(&mut args, "fo-check chains <out> <item> [--all] [--recipes FILE]", 2, 2)?;
    print!("{}", analysis::chains::chains(&out, &data, &rest[0], all)?);
    Ok(0)
}

fn nets(mut args: Vec<String>) -> Result<i32> {
    let (out, data, rest) = out_and_data(&mut args, "fo-check nets <out> <item> [--recipes FILE]", 2, 2)?;
    print!("{}", analysis::nets::nets(&out, &data, &rest[0]));
    Ok(0)
}

fn pipes(args: Vec<String>) -> Result<i32> {
    let pos = positionals(args, 1, 1, "fo-check pipes <out>")?;
    print!("{}", analysis::pipes::pipes(&CheckOut::load(Path::new(&pos[0]))?));
    Ok(0)
}

fn running(args: Vec<String>) -> Result<i32> {
    positionals(args, 0, 0, "fo-check running")?;
    let checks = live::running();
    if checks.is_empty() {
        println!("no game check is running");
    }
    for l in live::describe(&checks) {
        println!("{l}");
    }
    Ok(0)
}

/// live.py (and lua.py with [module] the check's own mod): a query file run in a running check, its reply printed;
/// with --every, samp.sh's loop.
fn live_query(mut args: Vec<String>, module: Option<&str>) -> Result<i32> {
    let usage =
        "fo-check live|probe <check> <query.lua> [--mod M] [--set NAME=LUA]... [--every S [--rounds N] --append FILE]";
    let module = match take_value(&mut args, "--mod")? {
        Some(m) => Some(m),
        None => module.map(str::to_string),
    };
    let sets = take_values(&mut args, "--set")?;
    let every = take_value(&mut args, "--every")?.map(|v| v.parse::<f64>()).transpose().context("--every")?;
    let rounds = take_value(&mut args, "--rounds")?.map(|v| v.parse::<usize>()).transpose().context("--rounds")?;
    let append = take_value(&mut args, "--append")?;
    let pos = positionals(args, 2, 2, usage)?;
    let mut lua = std::fs::read_to_string(&pos[1]).with_context(|| pos[1].clone())?;
    for s in &sets {
        let (k, v) = s.split_once('=').unwrap_or((s, ""));
        lua = live::substitute(&lua, k, v);
    }
    if let Some(every) = every {
        let to = append.context("--every needs --append FILE (where the replies go)")?;
        let n = live::sample(&pos[0], &lua, module.as_deref(), Duration::from_secs_f64(every), rounds, Path::new(&to))?;
        println!("{n} replies appended to {to}");
        return Ok(0);
    }
    let c = live::find(&pos[0])?;
    println!("{}", live::query(c.port, &c.password, &lua, module.as_deref())?);
    Ok(0)
}

/// The output folder of the check [target] names, for its plan, job and data: --out when given, else the running
/// check's, else [target] as a folder.
fn out_of(target: &str, out: Option<String>, running: Option<&live::Found>) -> Result<CheckOut> {
    let dir = match (out, running.and_then(|c| c.out.clone())) {
        (Some(o), _) => PathBuf::from(o),
        (None, Some(o)) => o,
        (None, None) if Path::new(target).exists() => PathBuf::from(target),
        _ => bail!("{target}: give the check's output folder with --out (for its plan and job)"),
    };
    CheckOut::without_report(&dir)
}

/// peek2.py, chainlive.py and item.py: the probe's state (from the running check, or --state FILE) read three ways.
fn peek(mut args: Vec<String>) -> Result<i32> {
    let usage =
        "fo-check peek <check> [--chain RECIPE | --item ITEM] [--state FILE] [--save FILE] [--out DIR] [--recipes FILE]";
    let chain = take_value(&mut args, "--chain")?;
    let item = take_value(&mut args, "--item")?;
    let state_file = take_value(&mut args, "--state")?;
    let save = take_value(&mut args, "--save")?;
    let out = take_value(&mut args, "--out")?;
    let recipes = take_value(&mut args, "--recipes")?;
    let pos = positionals(args, 1, 1, usage)?;
    let target = &pos[0];
    let (state, found) = match state_file {
        Some(f) => (read_json(&f)?, None),
        None => {
            let c = live::find(target)?;
            let reply = live::query(c.port, &c.password, probes::PEEK_LUA, Some(live::VERIFY_MOD))?;
            let v: Value = serde_json::from_str(reply.trim()).map_err(|_| {
                anyhow::anyhow!("reply: {}", fo_check::py::repr_str(&reply.chars().take(2000).collect::<String>()))
            })?;
            (v, Some(c))
        }
    };
    if let Some(f) = save {
        std::fs::write(&f, serde_json::to_string(&state)?)?;
    }
    let co = out_of(target, out, found.as_ref())?;
    let name = if Path::new(target).exists() { co.run_name() } else { target.clone() };
    let text = if let Some(r) = chain {
        probes::chain(&name, &state, co.plan.as_ref(), &r)
    } else if let Some(i) = item {
        probes::item(&name, &state, co.plan.as_ref(), &i)
    } else {
        let data = GameData::for_out(&co, recipes.as_deref(), &GameEnv::from_env().repo)?;
        probes::peek(&name, &state, co.plan.as_ref(), &data)
    };
    print!("{text}");
    Ok(0)
}

/// sum.py: a running check by its probe (tl.lua; --state: a saved reply of it), else a finished one by its report.
fn sum(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check sum <check or out> [window hours, default 4] [--state FILE] [--save FILE] [--out DIR] \
                 [--target ITEM]";
    let out = take_value(&mut args, "--out")?;
    let target_item = take_value(&mut args, "--target")?;
    let state_file = take_value(&mut args, "--state")?;
    let save = take_value(&mut args, "--save")?;
    let pos = positionals(args, 1, 2, usage)?;
    let window: usize = pos.get(1).map(|w| w.parse()).transpose().context("window hours")?.unwrap_or(4);
    let target = &pos[0];
    let found = match &state_file {
        Some(_) => Err(anyhow::anyhow!("--state given")),
        None => live::find(target),
    };
    let (tl, co) = match (state_file, found) {
        (Some(f), _) => (probes::Timeline::from_probe(&read_json(&f)?), out_of(target, out, None)?),
        (None, Ok(c)) => {
            let reply = live::query(c.port, &c.password, probes::TIMELINE_LUA, Some(live::VERIFY_MOD))?;
            let Ok(v) = serde_json::from_str::<Value>(reply.trim()) else {
                println!("{target} no reply {}", reply.chars().take(200).collect::<String>());
                return Ok(0);
            };
            if let Some(f) = save {
                std::fs::write(&f, reply.trim())?;
            }
            (probes::Timeline::from_probe(&v), out_of(target, out, Some(&c))?)
        }
        (None, Err(e)) => {
            let dir = out.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(target));
            let co = CheckOut::load(&dir).with_context(|| format!("not running ({e:#}), and no report"))?;
            (probes::Timeline::from_report(&co.report), co)
        }
    };
    let item = match target_item {
        Some(t) => t,
        None => co.targets().into_iter().next().context("the output folder has no job: give --target ITEM")?,
    };
    let name = if Path::new(target).exists() { co.run_name() } else { target.clone() };
    print!("{}", probes::sum(&name, &tl, co.plan.as_ref(), &item, window));
    Ok(0)
}

/// sa.py: each samples file (samp.sh's, `live --every`'s) by the hour.
fn samples(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check samples <samples.jsonl>... [--items a,b] [--packs a@,b@]";
    let split = |v: Option<String>, d: &[&str]| -> Vec<String> {
        v.map_or_else(|| d.iter().map(|s| s.to_string()).collect(), |v| v.split(',').map(str::to_string).collect())
    };
    let items = split(take_value(&mut args, "--items")?, &probes::SAMPLE_ITEMS);
    let packs = split(take_value(&mut args, "--packs")?, &probes::SAMPLE_PACKS);
    for f in positionals(args, 1, usize::MAX, usage)? {
        let text = std::fs::read_to_string(&f).with_context(|| f.clone())?;
        let rows: Vec<Value> = text
            .lines()
            .filter(|l| l.starts_with('{'))
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()
            .with_context(|| f.clone())?;
        let name = Path::new(&f).file_stem().map_or_else(|| f.clone(), |s| s.to_string_lossy().into_owned());
        let name = name.strip_suffix(".jsonl").unwrap_or(&name).to_string();
        print!("{}", probes::samples(&name, &rows, &items, &packs));
    }
    Ok(0)
}

/// stop.sh: the checks stopped, then the work folders no check uses removed.
fn stop(mut args: Vec<String>) -> Result<i32> {
    let kill = take_flag(&mut args, "--kill");
    let wait = take_num(&mut args, "--wait", 120u64)?;
    let mut code = 0;
    for t in positionals(args, 1, usize::MAX, "fo-check stop <check>... [--kill] [--wait 120]")? {
        match live::stop(&t, kill, Duration::from_secs(wait)) {
            Ok(said) => println!("{said}"),
            Err(e) => {
                eprintln!("{e:#}");
                code = 1;
            }
        }
    }
    clean_report(Duration::from_secs(600))?;
    Ok(code)
}

fn clean_report(min_age: Duration) -> Result<()> {
    let (removed, live) = live::clean(&std::env::temp_dir(), min_age)?;
    println!("removed {} temporary game folders; in use or new {live}", removed.len());
    Ok(())
}

fn clean(mut args: Vec<String>) -> Result<i32> {
    let min_age = take_num(&mut args, "--min-age", 600u64)?;
    positionals(args, 0, 0, "fo-check clean [--min-age 600]")?;
    clean_report(Duration::from_secs(min_age))?;
    Ok(0)
}

fn blocks_cmd(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check blocks <run> [--job F] [--parallel 3] [--warmup 1800] [--measure 600] [--flow] [--capped] \
                 [--only 1,2] [--timeout 3600] [--report-only]";
    let d = blocks::BlocksArgs::default();
    let a = blocks::BlocksArgs {
        job: take_value(&mut args, "--job")?.map(PathBuf::from),
        parallel: take_num(&mut args, "--parallel", d.parallel)?,
        warmup: take_num(&mut args, "--warmup", d.warmup)?,
        measure: take_num(&mut args, "--measure", d.measure)?,
        flow: take_flag(&mut args, "--flow"),
        capped: take_flag(&mut args, "--capped"),
        only: take_value(&mut args, "--only")?
            .map(|o| o.split(',').map(|x| x.trim().parse::<i64>()).collect::<Result<Vec<_>, _>>())
            .transpose()
            .context("--only")?,
        timeout: Duration::from_secs(take_num(&mut args, "--timeout", d.timeout.as_secs())?),
        report_only: take_flag(&mut args, "--report-only"),
    };
    let pos = positionals(args, 1, 1, usage)?;
    let say = |l: &str| println!("{l}");
    blocks::run(Path::new(&pos[0]), &a, &GameEnv::from_env(), &say)
}

fn bench_cmd(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check bench <job>... [--label run] [--tuning JSON] [--budget S] [--threads N] [--out DIR] \
                 [--warmup 600] [--measure 600] [--no-game] [--fo PATH]";
    let env = GameEnv::from_env();
    let mut a = bench::BenchArgs::new(vec![], &env.repo);
    if let Some(l) = take_value(&mut args, "--label")? {
        a.label = l;
    }
    if let Some(t) = take_value(&mut args, "--tuning")? {
        a.tuning = serde_json::from_str(&t).context("--tuning")?;
    }
    a.budget = take_value(&mut args, "--budget")?.map(|v| v.parse()).transpose().context("--budget")?;
    a.threads = take_value(&mut args, "--threads")?.map(|v| v.parse()).transpose().context("--threads")?;
    if let Some(o) = take_value(&mut args, "--out")? {
        a.out = PathBuf::from(o);
    }
    a.warmup = take_num(&mut args, "--warmup", a.warmup)?;
    a.measure = take_num(&mut args, "--measure", a.measure)?;
    a.no_game = take_flag(&mut args, "--no-game");
    a.fo = take_value(&mut args, "--fo")?.map(PathBuf::from);
    a.jobs = positionals(args, 1, usize::MAX, usage)?;
    let say = |l: &str| println!("{l}");
    bench::run(&a, &env, &say)?;
    Ok(0)
}

fn pack_cmd(mut args: Vec<String>) -> Result<i32> {
    let env = GameEnv::from_env();
    let build = take_value(&mut args, "--build")?.map_or_else(|| env.repo.join("build"), PathBuf::from);
    positionals(args, 0, 0, "fo-check pack [--build DIR]")?;
    println!("{}", pack::pack(&env.repo.join(fo_check::mods::FLOW_MOD.dir), &build)?.display());
    Ok(0)
}

/// export_live.py: the flow simulator's model of a running check, copied out of the game's script-output.
fn export_live_cmd(args: Vec<String>) -> Result<i32> {
    let pos = positionals(args, 1, 2, "fo-check export-live <check> [out.json]")?;
    let c = live::find(&pos[0])?;
    live::export_live(&c, pos.get(1).map(Path::new), &mut |l| println!("{l}"))?;
    Ok(0)
}

/// dump_protos.py: the game's prototypes for the flow simulator's model builder.
fn dump_protos_cmd(mut args: Vec<String>) -> Result<i32> {
    let usage = "fo-check dump-protos <job.json or data file> -o OUT.json.gz [--timeout 900] [--by-recipe FILE]";
    let output = match take_value(&mut args, "-o")? {
        Some(o) => Some(o),
        None => take_value(&mut args, "--output")?,
    };
    let timeout_s = take_num(&mut args, "--timeout", 900u64)?;
    let by_recipe = take_value(&mut args, "--by-recipe")?.map(PathBuf::from);
    let pos = positionals(args, 1, 1, usage)?;
    let output = output.map(PathBuf::from).with_context(|| format!("-o is required\nusage: {usage}"))?;
    let o = protos::ProtosOptions { job: PathBuf::from(&pos[0]), output, timeout_s, by_recipe };
    protos::dump_protos(&o, &GameEnv::from_env(), &mut |l| println!("{l}"))?;
    Ok(0)
}

/// sandbox.py: a Lua file's chunks run in a small game with the flow-combinator mod.
fn sandbox_cmd(args: Vec<String>) -> Result<i32> {
    let pos = positionals(args, 1, 1, "fo-check sandbox <lua file>")?;
    let lua = std::fs::read_to_string(&pos[0]).with_context(|| pos[0].clone())?;
    sandbox::sandbox(&lua, &GameEnv::from_env(), &mut |l| println!("{l}"))?;
    Ok(0)
}
