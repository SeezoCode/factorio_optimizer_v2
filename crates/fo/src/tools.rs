//! The diagnostic tools: ports of the Kotlin version's environment-driven tests (DiagTest, RecheckTest and
//! BlockCheckTest, SurplusDiagTest, SweepTest, JobFuzzTest, TemplateDiagTest). Instead of pictures, the layouts they make go into a run
//! folder's diag/ and the browser UI draws them like any other layout of the run.
//!
//! ```text
//! fo diag <job | run> --size 30 [--seeds 3] [--block N | --plan P]   single trials and why routing fails
//! fo recheck <run> [--block N] [--factory] [--surplus]               saved block layouts validated again
//! fo sweep <spec.tsv> [--threads N] [--out sweep.tsv]                tuning sweep: one TSV line per trial
//! fo fuzz --minutes M [--threads N] [--seed S] [--out DIR]           random jobs at roomy sizes, to find bugs
//! fo templates <run> [--block N] [--caps]                            why a factory run's blocks got no template
//! ```

use crate::{new_run, read};
use anyhow::{bail, Context, Result};
use clap::{Args, Subcommand};
use fo_core::blocks::{block_config, BlockPlan};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::game_constants::game;
use fo_core::data::{load_root_data, RootData};
use fo_core::geom::{Kind, Layout, PlacedEntity, Tile};
use fo_core::plan::{build_plan, prepare, ProductionPlan};
use fo_core::search::{port_manifest, run_trial, validation_spec, TrialResult, TrialSetup};
use fo_core::util::fmt::fixed;
use fo_core::util::random::JavaRandom;
use fo_core::validate::{validate, ErrorType, ValidationError};
use fo_run::events::EventLog;
use fo_run::phases::blocks::{load_block, split_and_plans_in};
use fo_run::phases::setting_of;
use fo_run::results::{layout_view, write_result, ResultInput};
use fo_run::{Phase, RunDir};
use indexmap::IndexMap;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Subcommand)]
pub enum Tool {
    /// Single trials of a job, or of one block of a factory run, at a box size, and why routing fails (DiagTest).
    /// A job file gets a run folder of its own ("diag <job> <time>"); each trial's layout goes to the run's
    /// diag/ folder, where the browser UI shows it.
    Diag(DiagArgs),
    /// Every layout a factory run saved for its blocks (blocks/ and reshape/), validated again with this version's
    /// validator against its block plan, as the block search validates it (RecheckTest, BlockCheckTest).
    Recheck(RecheckArgs),
    /// A tuning sweep (SweepTest): every spec line's trials, interleaved across lines and run in parallel, one TSV
    /// line per trial as it finishes. Spec lines, tab-separated: label, tuning file or "-", job file, box side,
    /// first-last seed.
    Sweep(SweepArgs),
    /// Random jobs (JobFuzzTest): one or two targets and a machine set (base game, Space Age, Space Age with
    /// assemblers first, or a space platform fed asteroid chunks), planned (rates cut while the plan has too many
    /// machines) and tried at roomy sizes (4 then 6 times the machine area, up to three seeds each). One line per job
    /// goes to results.tsv; a failing job is saved as job_<id>.json (replay it with fo diag) with its layout.
    Fuzz(FuzzArgs),
    /// Why a factory run's blocks got no ready-made layout (TemplateDiagTest): each block's machines and ports, the
    /// machine-column templates found for it (their sizes) and the notes on why there are none, and the ports a
    /// template leaves out. With --caps: the recipes the split keeps in blocks of their own, each with its cap.
    Templates(TemplatesArgs),
}

pub fn run(t: Tool) -> Result<()> {
    match t {
        Tool::Diag(a) => diag(&a),
        Tool::Recheck(a) => recheck(&a),
        Tool::Sweep(a) => sweep(&a),
        Tool::Fuzz(a) => fuzz(&a),
        Tool::Templates(a) => templates_diag(&a),
    }
}

// ---------------------------------------------------------------------------------------------------------- shared

/// A job file read as a run reads it: its game data prepared (quality variants, by-products, launch products) and
/// its tuning (a file's, else the built-in one) with the job's overrides.
fn job_setting(job: &Path, tuning: Option<&Path>) -> Result<(RunConfiguration, Tuning, Arc<RootData>)> {
    let config0 = RunConfiguration::parse(&read(job)?).with_context(|| format!("{}", job.display()))?;
    let base = load_root_data(config0.data.as_deref().unwrap_or("recipes.json"))?;
    let (data, config) = prepare(&base, &config0);
    let t = match tuning {
        Some(p) => Tuning::parse(&read(p)?)?,
        None => Tuning::defaults(),
    };
    let tuning = t.with_overrides(config0.tuning.as_ref())?;
    Ok((config, tuning, Arc::new(data)))
}

/// "30" or "30x24".
fn parse_size(s: &str) -> Result<(i32, i32)> {
    let parse = |t: &str| t.trim().parse::<i32>().with_context(|| format!("box size \"{s}\""));
    match s.split_once(['x', 'X']) {
        Some((w, h)) => Ok((parse(w)?, parse(h)?)),
        None => {
            let n = parse(s)?;
            Ok((n, n))
        }
    }
}

/// Tiles of [l]'s entities outside its box (ports and valves stand there).
fn outside_tiles(l: &Layout) -> HashSet<Tile> {
    l.entities
        .iter()
        .flat_map(|e| e.rect().tiles())
        .filter(|t| t.x < 0 || t.y < 0 || t.x >= l.w || t.y >= l.h)
        .collect()
}

/// Errors by type, each with how many and the first.
fn print_errors(indent: &str, errors: &[ValidationError]) {
    let mut by: IndexMap<String, Vec<&ValidationError>> = IndexMap::new();
    for e in errors {
        by.entry(e.type_.to_string()).or_default().push(e);
    }
    for (t, es) in by {
        println!("{indent}{t} x{}: {}", es.len(), es[0]);
    }
}

/// The number right after [key] in [line] ("tile 12 dead 3": tile -> 12).
fn num_after(line: &str, key: &str) -> Option<i64> {
    let i = line.find(key)? + key.len();
    let digits: String = line[i..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// A routing log line without its "<n> backtracks ..." tail (so equal lines count together).
fn without_backtracks(line: &str) -> String {
    match line.find(" backtracks") {
        Some(i) => {
            let head = &line[..i];
            head.trim_end_matches(|c: char| c.is_ascii_digit()).to_string()
        }
        None => line.to_string(),
    }
}

/// Writes [r]'s layout into [dir] for the UI (a trial that did not route: what routing had, its conflict tiles marked
/// as overlaps). Returns the layout file, relative to the run.
fn write_trial(
    run: Option<&RunDir>,
    dir: &Path,
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    r: &TrialResult,
    title: String,
) -> Result<()> {
    let errors: Vec<ValidationError>;
    let layout: Layout;
    let (l, errs) = match (&r.layout, &r.route) {
        (Some(l), _) => (l, &r.errors),
        (None, Some(rt)) => {
            errors = rt
                .conflicts
                .iter()
                .map(|t| ValidationError {
                    type_: ErrorType::Overlap,
                    tile: *t,
                    message: rt.conflict_nets.get(t).map_or_else(
                        || "routing conflict".to_string(),
                        |ns| {
                            let items: Vec<&str> =
                                ns.iter().filter_map(|&n| plan.nets.get(n as usize).map(|n| n.item.as_str())).collect();
                            format!("routing conflict: {}", items.join(", "))
                        },
                    ),
                })
                .collect();
            layout = Layout::new(r.w, r.h, rt.entities.clone());
            (&layout, &errors)
        }
        (None, None) => return Ok(()),
    };
    let input = ResultInput {
        layout: l,
        sources: &r.sources,
        outputs: &r.outputs,
        ports: port_manifest(r),
        blocks: None,
        notes: &r.notes,
        errors: errs,
        title,
        score: r.score,
    };
    if r.layout.is_some() {
        write_result(dir, data, config, plan, &input)?;
    } else {
        // No harness or test copy for a layout that did not route: the view alone.
        std::fs::create_dir_all(dir)?;
        std::fs::write(dir.join("layout.json"), serde_json::to_string(&layout_view(l, &plan.nets, &input))?)?;
    }
    if let Some(run) = run {
        let rel = dir.strip_prefix(&run.root).unwrap_or(dir).join("layout.json");
        if let Ok(log) = EventLog::open(&run.root, "diag") {
            log.emit(
                "layout",
                json!({ "what": "diag", "file": rel.to_string_lossy(), "w": l.w, "h": l.h, "valid": r.success }),
            );
        }
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------------------ diag

#[derive(Args)]
pub struct DiagArgs {
    /// A job file (a run folder is made for it in --runs) or a run folder.
    target: PathBuf,
    /// The box: a side ("30") or width x height ("30x24"). Without it the plan alone is shown.
    #[arg(long)]
    size: Option<String>,
    /// Seeds to try, one trial each.
    #[arg(long, default_value_t = 1)]
    seeds: i64,
    /// The first seed.
    #[arg(long, default_value_t = 1)]
    first: i64,
    /// One block of a factory run (1-based), alone, as the block search runs it.
    #[arg(long)]
    block: Option<usize>,
    /// A saved plan (a plan.json, such as a block's) instead of the run's plan.
    #[arg(long)]
    plan: Option<PathBuf>,
    /// A tuning file instead of the run's tuning (the job's overrides still apply).
    #[arg(long)]
    tuning: Option<PathBuf>,
    /// Plan afresh even when the run has a plan.
    #[arg(long)]
    replan: bool,
    /// The plan's terminals and nets of this item, and the routing log lines about it.
    #[arg(long)]
    item: Option<String>,
    /// Every entity of this plan net.
    #[arg(long)]
    net: Option<i32>,
    /// Every entity near a tile: x,y,radius.
    #[arg(long)]
    at: Option<String>,
    /// The entities around the first unreachable and fluid errors.
    #[arg(long)]
    near_errors: bool,
    #[arg(long, default_value = "runs")]
    runs: PathBuf,
}

fn diag(a: &DiagArgs) -> Result<()> {
    let run = if a.target.is_dir() {
        RunDir::open(&a.target)?
    } else {
        let stem = a.target.file_stem().map_or_else(|| "job".into(), |s| s.to_string_lossy().into_owned());
        let r = new_run(&a.target, Some(format!("diag {stem} {}", crate::server::stamp())), &a.runs, a.tuning.as_deref())?;
        println!("run folder {}", r.root.display());
        r
    };
    let (config, run_tuning, data, config0) = setting_of(&run)?;
    let tuning = match &a.tuning {
        Some(p) => Tuning::parse(&read(p)?)?.with_overrides(config0.tuning.as_ref())?,
        None => run_tuning,
    };
    let (plan, config, label) = if let Some(b) = a.block {
        let (_, bps) = split_and_plans_in(&run, &data, &config, &tuning)?;
        let bp = bps.get(b.wrapping_sub(1)).with_context(|| format!("the split has {} blocks", bps.len()))?;
        let c = block_config(&config, config.search.time_budget_s, 1.0, None);
        (bp.plan.clone(), c, format!("block_{b}"))
    } else if let Some(p) = &a.plan {
        let plan = ProductionPlan::parse(&read(p)?)?;
        let mut c = config.clone();
        c.blocks = None;
        c.test_mode = false;
        c.reserved = vec![];
        c.forbidden_tiles = vec![];
        let stem = p.file_stem().map_or_else(|| "plan".into(), |s| s.to_string_lossy().into_owned());
        (plan, c, stem)
    } else {
        let saved = run.dir(Phase::Plan).join("plan.json");
        let plan = if saved.is_file() && !a.replan {
            println!("the run's plan ({})", saved.display());
            ProductionPlan::parse(&read(&saved)?)?
        } else {
            println!("planning");
            build_plan(&data, &config, &tuning)?
        };
        (plan, config, "plan".to_string())
    };
    println!("machines {} nets {} terminals {}", plan.machines.len(), plan.nets.len(), plan.terminals.len());
    let mut recipes: IndexMap<&str, usize> = IndexMap::new();
    for m in &plan.machines {
        *recipes.entry(m.recipe.as_str()).or_default() += 1;
    }
    for (r, n) in &recipes {
        println!("  {r} x{n}");
    }
    if let Some(item) = &a.item {
        for t in plan.terminals.iter().filter(|t| &t.item == item) {
            let m = t.machine.map_or(String::new(), |m| format!(" machine {m} {}", plan.machines[m as usize].recipe));
            let p = t.port.map_or(String::new(), |p| format!(" port {p}"));
            println!("  terminal {} {:?} {} /s k {}{m}{p}", t.id, t.role, fixed(t.rate, 3), t.k);
        }
        for n in plan.nets.iter().filter(|n| &n.item == item) {
            println!(
                "  net {} flow {} belts {} terminals {:?}{}",
                n.id,
                fixed(n.flow, 3),
                n.belt_count,
                n.terminals,
                if n.fluid { " (fluid)" } else { "" }
            );
        }
    }
    let Some(size) = &a.size else { return Ok(()) };
    let (w, h) = parse_size(size)?;
    let at: Option<(i32, i32, i32)> = match &a.at {
        Some(s) => {
            let v: Vec<i32> = s.split(',').map(|x| x.trim().parse::<i32>()).collect::<Result<_, _>>().context("--at x,y,radius")?;
            if v.len() != 3 {
                bail!("--at takes x,y,radius");
            }
            Some((v[0], v[1], v[2]))
        }
        None => None,
    };
    let near = |e: &PlacedEntity, x: i32, y: i32, r: i32| e.rect().tiles().iter().any(|t| (t.x - x).abs() <= r && (t.y - y).abs() <= r);
    let show = |e: &PlacedEntity| {
        format!(
            "{} {:?} ({},{}) {} {} {} net {}",
            e.name,
            e.kind,
            e.x,
            e.y,
            e.dir.name(),
            e.recipe.as_deref().unwrap_or(""),
            e.item.as_deref().or(e.fluid.as_deref()).unwrap_or(""),
            e.net.map_or("-".to_string(), |n| n.to_string())
        )
    };
    for seed in a.first..a.first + a.seeds {
        let setup = TrialSetup::new(&data, &plan, &config, &tuning, w, h, seed);
        let r = run_trial(&setup, &mut |_| {});
        let score = if r.success { format!(" score {}", fixed(r.score, 1)) } else { String::new() };
        println!("seed {seed}: {} {}ms{score}", r.stage, r.millis);
        for n in &r.notes {
            // (A routing round's note carries its whole trace: the start of it says enough.)
            let short: String = n.chars().take(600).collect();
            println!("  note {short}{}", if short.len() < n.len() { " ..." } else { "" });
        }
        if let Some(rt) = &r.route {
            for l in rt.log.iter().filter(|l| l.contains("split")) {
                println!("  log {l}");
            }
        }
        for e in r.errors.iter().take(8) {
            println!("  error {e}");
        }
        if let (Some(net), Some(l)) = (a.net, &r.layout) {
            for e in l.entities.iter().filter(|e| e.net == Some(net)) {
                println!("  net {net}: {}", show(e));
            }
        }
        if let (Some((x, y, rad)), Some(l)) = (at, &r.layout) {
            for e in l.entities.iter().filter(|e| near(e, x, y, rad)) {
                println!("  at: {}", show(e));
            }
        }
        if let (true, Some(l)) = (a.near_errors, &r.layout) {
            let picked = r
                .errors
                .iter()
                .filter(|e| e.type_ == ErrorType::Unreachable || e.type_.to_string().starts_with("FLUID"))
                .take(2);
            for err in picked {
                let mut es: Vec<&PlacedEntity> = l.entities.iter().filter(|e| near(e, err.tile.x, err.tile.y, 3)).collect();
                es.sort_by_key(|e| (e.y, e.x));
                for e in es {
                    println!("  near {}: {}", err.tile, show(e));
                }
            }
        }
        if let Some(rt) = &r.route {
            let failed: Vec<&str> =
                rt.failed_nets.iter().filter_map(|&n| plan.nets.get(n as usize).map(|n| n.item.as_str())).collect();
            println!(
                "  failed nets {:?} overuse {} iterations {} chains {}",
                failed, rt.overuse, rt.iterations, rt.chains
            );
            for l in rt.log.iter().skip(rt.log.len().saturating_sub(8)) {
                println!("  log {l}");
            }
            if let Some(item) = &a.item {
                println!("  item log ({} lines in all)", rt.log.len());
                let mut seen = HashSet::new();
                for l in rt.log.iter().filter(|l| l.contains(item.as_str())).filter(|l| seen.insert(*l)).take(6) {
                    println!("  item log {l}");
                }
            }
            for l in rt.log.iter().filter(|l| l.starts_with("shared belt")) {
                println!("  {l}");
            }
            // The routing iteration closest to a solution (with trace detail), and the last.
            let iters: Vec<&String> = rt.log.iter().filter(|l| l.starts_with("iter ")).collect();
            let total = |l: &str| -> i64 {
                match (num_after(l, "tile "), num_after(l, "dead "), num_after(l, "chan "), num_after(l, "unrouted ")) {
                    (Some(t), Some(d), Some(c), Some(u)) => t + d + c + 10 * u,
                    _ => i64::MAX,
                }
            };
            if let Some(b) = iters.iter().min_by_key(|l| total(l)) {
                println!("  best {b}");
            }
            if let Some(l) = iters.last() {
                println!("  last {l}");
            }
            let mut counts: IndexMap<String, usize> = IndexMap::new();
            for l in rt.log.iter().filter(|l| l.starts_with("fluid") || l.starts_with("net ")) {
                *counts.entry(without_backtracks(l)).or_default() += 1;
            }
            for (l, n) in counts {
                println!("  count {n} x {l}");
            }
        }
        let dir = run.root.join("diag").join(format!("{label}_{w}x{h}_s{seed}"));
        let title = format!("{label} {w}x{h} seed {seed}: {}", r.stage);
        write_trial(Some(&run), &dir, &data, &config, &plan, &r, title)?;
        println!("  layout {}", dir.join("layout.json").display());
    }
    Ok(())
}

// --------------------------------------------------------------------------------------------------------- recheck

#[derive(Args)]
pub struct RecheckArgs {
    /// A factory run's folder.
    run: PathBuf,
    /// Only this block (1-based).
    #[arg(long)]
    block: Option<usize>,
    /// Each layout also as the stitched factory sees it: the full plan (global machine ids) and the job's own config.
    #[arg(long)]
    factory: bool,
    /// Cracking control (fluids.surplus_only) on each block's first layout: the tanks and wires it would add.
    #[arg(long)]
    surplus: bool,
}

fn recheck(a: &RecheckArgs) -> Result<()> {
    let run = RunDir::open(&a.run)?;
    let (config, tuning, data, _) = setting_of(&run)?;
    let (split, bps) = split_and_plans_in(&run, &data, &config, &tuning)?;
    let bconf = block_config(&config, config.search.time_budget_s, 1.0, None);
    let reshape_dir = run.dir(Phase::Reshape);
    let split_hash = fo_run::rundir::hash_file(&run.dir(Phase::Split).join("split.json"));
    let reshaped_here = split_hash.is_some() && std::fs::read_to_string(reshape_dir.join("split.sha")).ok() == split_hash;
    let mut bad = 0;
    let mut checked = 0;
    for (b, bp) in bps.iter().enumerate() {
        if a.block.is_some_and(|o| o != b + 1) {
            continue;
        }
        let mut sets = vec![("blocks", load_block(&run.dir(Phase::Blocks), b)?)];
        if reshaped_here {
            sets.push(("reshape", load_block(&reshape_dir, b)?));
        }
        if sets.iter().all(|(_, ls)| ls.is_empty()) {
            println!("block {}: no layout", b + 1);
            continue;
        }
        for (from, ls) in &sets {
            for (v, r) in ls.iter().enumerate() {
                let (Some(l), Some(p)) = (&r.layout, &r.placement) else { continue };
                let outside = outside_tiles(l);
                let spec = validation_spec(&data, &bp.plan, &bconf, p, &r.sources, false, &outside, &r.outputs);
                let errors = validate(l, &spec);
                checked += 1;
                if !errors.is_empty() {
                    bad += 1;
                }
                println!("block {} {from} layout {} ({}x{}): {} errors", b + 1, v + 1, l.w, l.h, errors.len());
                print_errors("  ", &errors);
                if a.factory {
                    factory_check(&data, &split.plan, &config, bp, r, l, &outside, &spec.machines);
                }
            }
        }
        if a.surplus {
            surplus_check(&config, bp, &sets[0].1);
        }
    }
    println!("{bad} of {checked} block layouts fail");
    Ok(())
}

/// [r] validated as the stitched factory sees it, and where the block's machine spec differs from the factory's.
#[allow(clippy::too_many_arguments)]
fn factory_check(
    data: &RootData,
    full: &ProductionPlan,
    config: &RunConfiguration,
    bp: &BlockPlan,
    r: &TrialResult,
    l: &Layout,
    outside: &HashSet<Tile>,
    block_machines: &HashMap<Tile, fo_core::validate::MachineSpec>,
) {
    let Some(p) = &r.placement else { return };
    let mut gp = p.clone();
    for m in &mut gp.machines {
        m.id = bp.global_ids[m.id as usize] as i32;
    }
    let g = validation_spec(data, full, config, &gp, &r.sources, false, outside, &r.outputs);
    let errors = validate(l, &g);
    println!("  with the factory's plan and config: {} errors", errors.len());
    print_errors("    ", &errors);
    let mut tiles: Vec<&Tile> = block_machines.keys().collect();
    tiles.sort_by_key(|t| (t.y, t.x));
    if let Some(t) = tiles.into_iter().find(|t| g.machines.get(*t) != block_machines.get(*t)) {
        println!("  machine spec differs at {t}:\n    block   {:?}\n    factory {:?}", block_machines.get(t), g.machines.get(t));
    }
}

/// Cracking control on a block's first layout (SurplusDiagTest).
fn surplus_check(config: &RunConfiguration, bp: &BlockPlan, ls: &[TrialResult]) {
    let Some(l) = ls.first().and_then(|r| r.layout.as_ref()) else { return };
    let crackers = l.entities.iter().filter(|e| e.recipe.as_deref().is_some_and(|r| r.contains("cracking"))).count();
    let mut pipes: IndexMap<String, usize> = IndexMap::new();
    for e in l.entities.iter().filter(|e| matches!(e.kind, Kind::Pipe | Kind::PipeUg)) {
        *pipes.entry(format!("{:?}:{}", e.kind, e.fluid.as_deref().unwrap_or("-"))).or_default() += 1;
    }
    println!(
        "  surplus: control {:?} mode {}; crackers {crackers}; pipes {:?}",
        config.fluids.surplus_only, config.fluids.mode, pipes
    );
    let ctl = fo_core::route::surplus_control::add_surplus_control(
        &l.entities,
        &bp.plan,
        config,
        l.w,
        l.h,
        &[fo_core::geom::Rect::new(0, 0, l.w, l.h)],
    );
    println!(
        "  surplus: tanks {} wires {} notes {:?}",
        ctl.entities.iter().filter(|e| e.kind == Kind::Tank).count(),
        ctl.circuit_wires.len(),
        ctl.notes
    );
}

// ----------------------------------------------------------------------------------------------------------- sweep

#[derive(Args)]
pub struct SweepArgs {
    /// The spec: tab-separated lines of label, tuning file or "-", job file, box side, first-last seed ("#": comment).
    spec: PathBuf,
    /// Trials at once (default: every core).
    #[arg(long)]
    threads: Option<usize>,
    /// Results are appended here.
    #[arg(long, default_value = "runs/sweep.tsv")]
    out: PathBuf,
}

struct SweepTask {
    label: String,
    tuning: String,
    job: String,
    size: i32,
    seed: i64,
}

type Planned = Arc<(RunConfiguration, Tuning, Arc<RootData>, ProductionPlan)>;

fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

fn sweep(a: &SweepArgs) -> Result<()> {
    let text = read(&a.spec)?;
    let mut per_line: Vec<Vec<SweepTask>> = vec![];
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let p: Vec<&str> = line.split('\t').collect();
        if p.len() < 5 {
            bail!("spec line {}: want label, tuning, job, size, seeds (tab-separated)", i + 1);
        }
        let (s0, s1) = p[4].split_once('-').with_context(|| format!("spec line {}: seeds as first-last", i + 1))?;
        let (s0, s1): (i64, i64) = (s0.trim().parse()?, s1.trim().parse()?);
        let size: i32 = p[3].trim().parse().with_context(|| format!("spec line {}: size", i + 1))?;
        per_line.push(
            (s0..=s1)
                .map(|seed| SweepTask { label: p[0].into(), tuning: p[1].into(), job: p[2].into(), size, seed })
                .collect(),
        );
    }
    // Round-robin over the lines, so partial results cover every variant.
    let longest = per_line.iter().map(|l| l.len()).max().unwrap_or(0);
    let mut tasks: Vec<SweepTask> = vec![];
    let mut iters: Vec<std::vec::IntoIter<SweepTask>> = per_line.into_iter().map(|l| l.into_iter()).collect();
    for _ in 0..longest {
        for it in &mut iters {
            if let Some(t) = it.next() {
                tasks.push(t);
            }
        }
    }
    if let Some(d) = a.out.parent() {
        std::fs::create_dir_all(d)?;
    }
    let out = Mutex::new(OpenOptions::new().create(true).append(true).open(&a.out)?);
    let planned: Mutex<HashMap<String, Planned>> = Mutex::new(HashMap::new());
    let next = AtomicUsize::new(0);
    let threads = a.threads.unwrap_or_else(cores).max(1);
    println!("{} trials on {threads} threads, results to {}", tasks.len(), a.out.display());
    let job_name = |j: &str| j.rsplit('/').next().unwrap_or(j).to_string();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(t) = tasks.get(i) else { break };
                let outcome = catch_unwind(AssertUnwindSafe(|| -> Result<String> {
                    let key = format!("{}|{}", t.job, t.tuning);
                    // (Planned once per job and tuning; the lock keeps two threads from planning the same.)
                    let p = {
                        let mut m = planned.lock().unwrap();
                        match m.get(&key) {
                            Some(p) => p.clone(),
                            None => {
                                let tuning = (t.tuning != "-").then(|| PathBuf::from(&t.tuning));
                                let (config, tuning, data) = job_setting(Path::new(&t.job), tuning.as_deref())?;
                                let plan = build_plan(&data, &config, &tuning)?;
                                let p: Planned = Arc::new((config, tuning, data, plan));
                                m.insert(key, p.clone());
                                p
                            }
                        }
                    };
                    let (config, tuning, data, plan) = &*p;
                    let r = run_trial(&TrialSetup::new(data, plan, config, tuning, t.size, t.size, t.seed), &mut |_| {});
                    Ok([
                        t.label.clone(),
                        job_name(&t.job),
                        t.size.to_string(),
                        t.seed.to_string(),
                        r.stage.clone(),
                        r.millis.to_string(),
                        r.route.as_ref().map_or(-1, |rt| rt.overuse).to_string(),
                        r.route.as_ref().map_or(-1, |rt| rt.failed_nets.len() as i64).to_string(),
                        if r.success { fixed(r.score, 1) } else { "-".into() },
                        r.summary.as_ref().map_or(-1, |s| s.overuse).to_string(),
                        r.summary.as_ref().map_or(-1, |s| s.failed_nets.len() as i64).to_string(),
                    ]
                    .join("\t"))
                }));
                let line = match outcome {
                    Ok(Ok(l)) => l,
                    Ok(Err(e)) => error_line(t, &format!("{e:#}")),
                    Err(p) => error_line(t, &panic_text(&p)),
                };
                let mut f = out.lock().unwrap();
                let _ = writeln!(f, "{line}");
            });
        }
    });
    Ok(())
}

fn error_line(t: &SweepTask, msg: &str) -> String {
    let job = t.job.rsplit('/').next().unwrap_or(&t.job);
    let msg: String = msg.replace(['\t', '\n'], " ").chars().take(200).collect();
    format!("{}\t{job}\t{}\t{}\terror\t0\t-1\t-1\t{msg}", t.label, t.size, t.seed)
}

fn panic_text(p: &Box<dyn std::any::Any + Send>) -> String {
    p.downcast_ref::<String>()
        .cloned()
        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
        .map_or_else(|| "panic".to_string(), |s| format!("panic: {s}"))
}

// ------------------------------------------------------------------------------------------------------------ fuzz

#[derive(Args)]
pub struct FuzzArgs {
    /// Minutes to keep starting jobs.
    #[arg(long)]
    minutes: f64,
    /// Jobs at once (default: every core).
    #[arg(long)]
    threads: Option<usize>,
    /// The random stream's seed: the same seed makes the same jobs.
    #[arg(long, default_value_t = 1)]
    seed: i64,
    #[arg(long, default_value = "runs/fuzz")]
    out: PathBuf,
    /// Rates are cut while a plan has more machines than this.
    #[arg(long, default_value_t = 45)]
    max_machines: usize,
}

const BASE_TARGETS: &[&str] = &[
    "iron-gear-wheel", "electronic-circuit", "advanced-circuit", "processing-unit", "plastic-bar", "sulfur",
    "sulfuric-acid", "battery", "engine-unit", "electric-engine-unit", "flying-robot-frame", "low-density-structure",
    "rocket-fuel", "solid-fuel", "lubricant", "automation-science-pack", "logistic-science-pack",
    "military-science-pack", "chemical-science-pack", "production-science-pack", "utility-science-pack",
    "steel-plate", "stone-brick", "concrete", "rail", "inserter", "fast-inserter", "transport-belt",
    "fast-transport-belt", "express-transport-belt", "pipe", "medium-electric-pole", "explosives", "grenade",
    "firearm-magazine", "piercing-rounds-magazine", "uranium-fuel-cell", "uranium-235", "speed-module",
    "productivity-module", "efficiency-module", "copper-cable", "iron-stick", "steel-chest", "small-lamp",
];
const SA_TARGETS: &[&str] = &[
    "tungsten-carbide", "tungsten-plate", "metallurgic-science-pack", "holmium-plate", "superconductor",
    "supercapacitor", "electromagnetic-science-pack", "electrolyte", "bioflux", "nutrients",
    "agricultural-science-pack", "carbon-fiber", "lithium-plate", "lithium", "fluoroketone-cold",
    "cryogenic-science-pack", "quantum-processor", "space-science-pack", "carbon", "thruster-fuel",
    "thruster-oxidizer", "iron-plate", "copper-plate", "turbo-transport-belt", "big-mining-drill",
    "foundation", "processing-unit", "low-density-structure", "electronic-circuit",
];
const PLATFORM_TARGETS: &[&str] = &[
    "iron-gear-wheel", "copper-cable", "electronic-circuit", "space-science-pack", "thruster-fuel",
    "thruster-oxidizer", "steel-plate", "iron-plate", "copper-plate", "carbon", "ice", "calcite", "sulfur",
    "low-density-structure", "rocket-fuel",
];
const SA_RAW: &[&str] = &[
    "iron-ore", "copper-ore", "stone", "coal", "crude-oil", "water", "uranium-ore", "wood", "raw-fish", "calcite",
    "tungsten-ore", "lava", "holmium-ore", "scrap", "heavy-oil", "sulfuric-acid", "lithium-brine", "fluorine",
    "ammoniacal-solution", "yumako", "jellynut", "spoilage", "pentapod-egg",
    "metallic-asteroid-chunk", "carbonic-asteroid-chunk", "oxide-asteroid-chunk",
];
const SA_MACHINES: &[&str] = &["foundry", "electromagnetic-plant", "cryogenic-plant", "biochamber"];
const BASE_MACHINES: &[&str] =
    &["assembling-machine-3", "electric-furnace", "chemical-plant", "oil-refinery", "centrifuge"];

struct FuzzJob {
    id: usize,
    kind: &'static str,
    /// The job as JSON (it is saved as is when it fails).
    job: serde_json::Value,
}

fn pick<'a, T>(rnd: &mut JavaRandom, v: &'a [T]) -> &'a T {
    &v[rnd.next_int_bound(v.len() as i32) as usize]
}

fn fuzz_job(id: usize, rnd: &mut JavaRandom, data: &RootData) -> FuzzJob {
    let kind = *pick(rnd, &["base", "base", "sa", "sa-am-first", "platform"]);
    let mut pool: Vec<&str> = match kind {
        "base" => BASE_TARGETS.to_vec(),
        "platform" => PLATFORM_TARGETS.to_vec(),
        _ => SA_TARGETS.iter().chain(BASE_TARGETS).copied().collect(),
    };
    pool.retain(|t| data.items.contains_key(*t) || data.fluids.contains_key(*t));
    // Fisher-Yates, then the first one or two.
    for i in (1..pool.len()).rev() {
        let j = rnd.next_int_bound(i as i32 + 1) as usize;
        pool.swap(i, j);
    }
    let n = if rnd.next_double() < 0.25 { 2 } else { 1 };
    let targets: Vec<serde_json::Value> = pool
        .iter()
        .take(n)
        .map(|t| json!({ "name": t, "amount": *pick(rnd, &[0.25, 0.5, 1.0, 2.0, 4.0]) }))
        .collect();
    let machines: Option<Vec<&str>> = match kind {
        "base" => None,
        "sa" => Some(SA_MACHINES.iter().chain(BASE_MACHINES).copied().chain(["crusher"]).collect()),
        "sa-am-first" => Some(
            BASE_MACHINES[..1]
                .iter()
                .chain(SA_MACHINES)
                .chain(&BASE_MACHINES[1..])
                .copied()
                .chain(["crusher"])
                .collect(),
        ),
        _ => Some(vec!["crusher", "assembling-machine-3", "electric-furnace", "chemical-plant", "foundry"]),
    };
    let tiers: &[&str] = if kind == "base" { &["fast", "express"] } else { &["fast", "express", "turbo"] };
    let belt = *pick(rnd, tiers);
    let lane_sharing = rnd.next_double() < 0.3;
    let mut job = json!({ "targets": targets, "belt_tier": belt, "lane_sharing": lane_sharing });
    if let Some(m) = machines {
        job["machines"] = json!(m);
    }
    match kind {
        "base" => {}
        "platform" => {
            job["raw_resources"] = json!([]);
            job["sources"] = json!([
                { "name": "metallic-asteroid-chunk", "edge": "west" },
                { "name": "carbonic-asteroid-chunk", "edge": "west" },
                { "name": "oxide-asteroid-chunk", "edge": "north" },
            ]);
            job["forbidden_recipes"] = json!([
                "metallic-asteroid-reprocessing",
                "carbonic-asteroid-reprocessing",
                "oxide-asteroid-reprocessing"
            ]);
        }
        _ => job["raw_resources"] = json!(SA_RAW),
    }
    FuzzJob { id, kind, job }
}

enum PlanOutcome {
    Planned(Box<(RunConfiguration, Arc<RootData>, ProductionPlan)>, serde_json::Value),
    Failed(&'static str, String),
}

/// Plans [job], cutting its rates while it needs more than [max_machines] machines (at most six tries).
fn fuzz_plan(job: &serde_json::Value, base: &RootData, tuning: &Tuning, max_machines: usize) -> PlanOutcome {
    let mut job = job.clone();
    for _ in 0..6 {
        let r = catch_unwind(AssertUnwindSafe(|| -> Result<_> {
            let config0 = RunConfiguration::parse(&job.to_string())?;
            let (data, config) = prepare(base, &config0);
            let plan = build_plan(&data, &config, tuning)?;
            Ok((config, Arc::new(data), plan))
        }));
        let (config, data, plan) = match r {
            Ok(Ok(p)) => p,
            Ok(Err(e)) => {
                let msg = format!("{e:#}");
                let outcome = if msg.starts_with("No production plan") { "noplan" } else { "plan-error" };
                return PlanOutcome::Failed(outcome, msg);
            }
            Err(p) => return PlanOutcome::Failed("plan-error", panic_text(&p)),
        };
        if plan.machines.len() <= max_machines {
            return PlanOutcome::Planned(Box::new((config, data, plan)), job);
        }
        let f = f64::max(0.1, max_machines as f64 * 0.8 / plan.machines.len() as f64);
        if let Some(ts) = job["targets"].as_array_mut() {
            for t in ts {
                let a = t["amount"].as_f64().unwrap_or(1.0);
                t["amount"] = json!(a * f);
            }
        }
    }
    PlanOutcome::Failed("too-big", "too big".into())
}

/// Entities as a blueprint keeps them: furnaces take their recipe from what they are fed and pipes their fluid from
/// what they touch, so blueprints leave both out.
fn blueprint_kept(e: &PlacedEntity) -> PlacedEntity {
    let mut it = e.stripped();
    if it.kind == Kind::Machine && !game().takes_recipe(&it.name) {
        it.recipe = None;
    }
    if matches!(it.kind, Kind::Pipe | Kind::PipeUg) {
        it.fluid = None;
    }
    it
}

fn fuzz(a: &FuzzArgs) -> Result<()> {
    std::fs::create_dir_all(&a.out)?;
    let tsv = Mutex::new(OpenOptions::new().create(true).append(true).open(a.out.join("results.tsv"))?);
    let base = load_root_data("recipes.json")?;
    let tuning = Tuning::defaults();
    let stop = Instant::now() + Duration::from_secs_f64(a.minutes * 60.0);
    // Jobs are made up front from one random stream, so a run is repeatable; the workers take them in order.
    let mut rnd = JavaRandom::new(a.seed);
    let jobs: Vec<FuzzJob> = (1..=5000).map(|id| fuzz_job(id, &mut rnd, &base)).collect();
    let next = AtomicUsize::new(0);
    let threads = a.threads.unwrap_or_else(cores).max(1);
    println!("fuzzing for {} min on {threads} threads, results to {}", a.minutes, a.out.join("results.tsv").display());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while Instant::now() < stop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(j) = jobs.get(i) else { break };
                    let line = fuzz_one(j, &base, &tuning, a.max_machines, stop, &a.out);
                    println!("{line}");
                    let _ = writeln!(tsv.lock().unwrap(), "{line}");
                }
            });
        }
    });
    Ok(())
}

fn fuzz_one(j: &FuzzJob, base: &RootData, tuning: &Tuning, max_machines: usize, stop: Instant, out: &Path) -> String {
    let t0 = Instant::now();
    let label = j.job["targets"]
        .as_array()
        .map(|ts| {
            ts.iter()
                .map(|t| format!("{}@{}", t["name"].as_str().unwrap_or("?"), t["amount"]))
                .collect::<Vec<_>>()
                .join("+")
        })
        .unwrap_or_default();
    let line = |outcome: &str, plan: Option<&ProductionPlan>, size: i32, seed: i64, detail: &str| {
        let detail: String = detail.replace(['\t', '\n'], " ").chars().take(400).collect();
        [
            j.id.to_string(),
            j.kind.to_string(),
            label.clone(),
            plan.map_or(-1, |p| p.machines.len() as i64).to_string(),
            plan.map_or(-1, |p| p.nets.len() as i64).to_string(),
            j.job["belt_tier"].as_str().unwrap_or("").to_string(),
            j.job["lane_sharing"].to_string(),
            outcome.to_string(),
            size.to_string(),
            seed.to_string(),
            t0.elapsed().as_millis().to_string(),
            detail,
        ]
        .join("\t")
    };
    let save = |job: &serde_json::Value, r: Option<(&TrialResult, &RunConfiguration, &RootData, &ProductionPlan)>, name: &str| {
        let _ = std::fs::write(out.join(format!("job_{}.json", j.id)), serde_json::to_string_pretty(job).unwrap_or_default());
        if let Some((r, config, data, plan)) = r {
            let title = format!("job {} {label} {}", j.id, r.stage);
            let _ = write_trial(None, &out.join(format!("job_{}_{name}", j.id)), data, config, plan, r, title);
        }
    };
    let (planned, job) = match fuzz_plan(&j.job, base, tuning, max_machines) {
        PlanOutcome::Planned(p, job) => (p, job),
        PlanOutcome::Failed(outcome, msg) => {
            if outcome == "plan-error" {
                save(&j.job, None, "plan");
            }
            return line(outcome, None, 0, 0, &msg);
        }
    };
    let (config, data, plan) = &*planned;
    if plan.machines.is_empty() {
        return line("empty", Some(plan), 0, 0, "");
    }
    let area: i32 = plan.machines.iter().map(|m| m.w * m.h).sum();
    let mut failures: Vec<String> = vec![];
    let mut last: Option<TrialResult> = None;
    for factor in [4.0, 6.0] {
        let size = i32::max(10, (area as f64 * factor).sqrt().ceil() as i32);
        for seed in 1..=3i64 {
            if Instant::now() > stop + Duration::from_secs(600) {
                return line("timeout", Some(plan), size, seed, &failures.join("; "));
            }
            let mut setup = TrialSetup::new(data, plan, config, tuning, size, size, seed);
            setup.deadline = Some(Instant::now() + Duration::from_secs(360));
            let r = match catch_unwind(AssertUnwindSafe(|| run_trial(&setup, &mut |_| {}))) {
                Ok(r) => r,
                Err(p) => {
                    save(&job, None, "trial");
                    return line("trial-error", Some(plan), size, seed, &panic_text(&p));
                }
            };
            if r.stage == "validate" || r.stage == "power" {
                // An invalid layout is a bug whatever later seeds do.
                save(&job, Some((&r, config, data, plan)), &format!("{size}_{seed}"));
                let errs: Vec<String> = r.errors.iter().take(4).map(|e| e.to_string()).collect();
                return line(&r.stage, Some(plan), size, seed, &errs.join("; "));
            }
            if r.success {
                // The layout must also survive a blueprint round trip unchanged.
                let l = r.layout.as_ref().expect("a successful trial has a layout");
                let q = config.build_quality();
                let back = fo_core::emit::to_layout(&l.to_blueprint(&q), l.w, l.h);
                let problem = match &back {
                    Err(e) => Some(format!("blueprint round trip failed: {e:#}")),
                    Ok(b) if b.entities.len() != l.entities.len() => {
                        Some(format!("blueprint round trip: {} entities, back {}", l.entities.len(), b.entities.len()))
                    }
                    Ok(b) => l.entities.iter().map(blueprint_kept).zip(b.entities.iter().map(blueprint_kept)).find(|(x, y)| x != y).map(
                        |(x, y)| format!("blueprint round trip changed {x:?} into {y:?}"),
                    ),
                };
                if let Some(p) = problem {
                    save(&job, Some((&r, config, data, plan)), "roundtrip");
                    return line("roundtrip", Some(plan), size, seed, &p);
                }
                let outcome = if failures.is_empty() { "ok" } else { "ok-retry" };
                return line(outcome, Some(plan), size, seed, &failures.join("; "));
            }
            let failed: Vec<&str> = r.route.as_ref().map_or(vec![], |rt| {
                let mut v: Vec<&str> =
                    rt.failed_nets.iter().filter_map(|&n| plan.nets.get(n as usize).map(|n| n.item.as_str())).collect();
                v.dedup();
                v
            });
            failures.push(format!("{size}/{seed} {} {failed:?}", r.stage));
            last = Some(r);
        }
    }
    let tail = last.as_ref().and_then(|r| r.notes.last()).map_or(String::new(), |n| n.chars().take(150).collect());
    save(&job, last.as_ref().map(|r| (r, config, &**data, plan)), "route");
    line(
        "fail",
        Some(plan),
        last.as_ref().map_or(0, |r| r.w),
        last.as_ref().map_or(0, |r| r.seed),
        &format!("{} {tail}", failures.join("; ")),
    )
}

// ------------------------------------------------------------------------------------------------------- templates

#[derive(Args)]
pub struct TemplatesArgs {
    /// A factory run's folder (split, or at least planned for --caps).
    run: PathBuf,
    /// Only this block (1-based).
    #[arg(long)]
    block: Option<usize>,
    /// The recipes of the run's plan the split keeps in blocks of their own, each with the most machines a block of
    /// it holds ("all", or "-": not kept apart), and the machines one column of them could hold.
    #[arg(long)]
    caps: bool,
}

fn templates_diag(a: &TemplatesArgs) -> Result<()> {
    use fo_core::blocks::templates;
    let run = RunDir::open(&a.run)?;
    let (config, tuning, data, _) = setting_of(&run)?;
    if a.caps {
        let plan = ProductionPlan::parse(&read(&run.dir(Phase::Plan).join("plan.json"))?)?;
        let Some(cfg) = config.blocks.as_ref() else { bail!("the run's job has no blocks section: no split, no caps") };
        let caps = templates::column_recipes(
            &plan,
            &config,
            cfg.template_ingredients,
            cfg.template_min_machines,
            cfg.max_machines / 2,
            cfg.template_columns,
        );
        let mut by: IndexMap<&str, Vec<fo_core::plan::MachineInstance>> = IndexMap::new();
        for m in &plan.machines {
            by.entry(m.recipe.as_str()).or_default().push(m.clone());
        }
        for (r, ms) in &by {
            let cap = caps.get(*r).map_or_else(|| "-".to_string(), |c| if *c == i32::MAX { "all".into() } else { c.to_string() });
            let capacity =
                if ms.iter().all(templates::column_machine) { templates::column_capacity(ms, &config, 0.95, 1) } else { -1 };
            println!("{r}: {} x {} {}x{} -> {cap} (a column holds {capacity})", ms.len(), ms[0].machine, ms[0].w, ms[0].h);
        }
        return Ok(());
    }
    let (_, bps) = split_and_plans_in(&run, &data, &config, &tuning)?;
    for bp in &bps {
        if a.block.is_some_and(|b| b != bp.index + 1) {
            continue;
        }
        // As the blocks phase asks: the block's own config (no blocks section, its box free).
        let bc = block_config(&config, 1e7, 1.0, None);
        let mut notes: Vec<String> = vec![];
        let t0 = Instant::now();
        let found = fo_run::phases::templates::layouts_noted(&data, &bc, &bp.plan, &mut |n| notes.push(n));
        let ms = t0.elapsed().as_millis();
        let mut recipes: IndexMap<&str, usize> = IndexMap::new();
        for m in &bp.plan.machines {
            *recipes.entry(m.recipe.as_str()).or_default() += 1;
        }
        let machines: Vec<String> = recipes.iter().map(|(r, n)| format!("{n} {r}")).collect();
        let ports: Vec<String> = bp
            .plan
            .ports
            .iter()
            .map(|p| {
                let edges: Vec<&str> = p.specs.iter().map(|s| s.edge.as_deref().unwrap_or("any")).collect();
                format!("{} {} [{}]", if p.output { "out" } else { "in" }, p.item, edges.join(","))
            })
            .collect();
        println!("block {} ({ms} ms): {}; ports {}", bp.index + 1, machines.join(", "), ports.join("; "));
        match found {
            Err(e) => println!("  the templates failed: {e}"),
            Ok(ts) if ts.is_empty() => {
                println!("  no template{}", if notes.is_empty() { " (no note)" } else { ":" });
                for n in &notes {
                    println!("    {n}");
                }
            }
            Ok(ts) => {
                let sizes: Vec<String> = ts.iter().map(|t| format!("{}x{}", t.w, t.h)).collect();
                println!("  templates {}{}", sizes.join(" "), ts[0].notes.first().map_or(String::new(), |n| format!(": {n}")));
                for t in &ts {
                    let have: HashSet<i32> = t.sources.iter().map(|s| s.port).chain(t.outputs.iter().map(|o| o.port)).collect();
                    let missing: Vec<String> = bp
                        .plan
                        .ports
                        .iter()
                        .filter(|p| !have.contains(&p.id))
                        .map(|p| {
                            format!("{} {} {}{}", p.id, if p.output { "out" } else { "in" }, p.item, if p.fluid { " (fluid)" } else { "" })
                        })
                        .collect();
                    if !missing.is_empty() {
                        println!("  MISSING in {}x{}: {}", t.w, t.h, missing.join(", "));
                    }
                }
            }
        }
    }
    Ok(())
}
