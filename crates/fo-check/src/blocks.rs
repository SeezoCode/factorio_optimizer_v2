//! Port of tools/factorio-verify/blocks.py: each block of a factory run checked in the game on its own, looking for
//! machines that lock up.
//!
//! A factory's check only shows the first thing that stops it: everything after waits on that. Each block's test copy
//! gets every input from an infinity chest and every output taken off (without limit unless `capped`), so a machine
//! standing with a full output there is stuck by its own wiring, not by what other blocks do: most often a machine
//! that gives back what it takes (Py's catalysts) whose returns cannot get back to it. Per block this lists the
//! machines standing with a full output for most of the measured time (those holding one of their own ingredients in
//! their output are deadlocked), and the machines that crafted nothing while measured though their plan has them craft.
//!
//! Both run folder layouts are read: the Kotlin version's (block_<n>/ with test_output_string.txt and plan.json; the
//! check writes into block_<n>/) and the Rust one's (blocks/block_<n>/plan.json and result/test_output_string.txt; the
//! check writes into blocks/block_<n>/check/). Each block's check prints to verify.txt in that folder.
//!
//! Differences from blocks.py: a block whose check runs over its time is stopped (it saves a checkpoint and its game
//! ends) where blocks.py killed verify.py and left its game running. Its bug: a machine whose plan names its recipe
//! with a tag (a fluid's temperature: "agar#150") was never found idle, the report naming the recipe without it.

use crate::analysis::{list, num, py_str, read_json_opt, s};
use crate::inputs::{built_plan_path, is_rust_run, CheckInputs, GameEnv};
use crate::launch::{check, CheckEnd, Control};
use crate::options::Options;
use crate::py::{base, repr_value, PyNum};
use anyhow::{Context, Result};
use indexmap::IndexMap;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// blocks.py's options.
#[derive(Clone, Debug)]
pub struct BlocksArgs {
    /// The job (default: the run's).
    pub job: Option<PathBuf>,
    /// Blocks checked at once.
    pub parallel: usize,
    /// Game seconds before measuring.
    pub warmup: f64,
    /// Game seconds measured.
    pub measure: f64,
    /// The check's flow control (--flow).
    pub flow: bool,
    /// Outputs taken at their planned rate (default: without limit, so a machine standing full is stuck by its own
    /// block, not by making more than the plan takes off).
    pub capped: bool,
    /// Only these blocks.
    pub only: Option<Vec<i64>>,
    /// How long one block's check may take.
    pub timeout: Duration,
    /// Only summarize the block reports already there.
    pub report_only: bool,
}

impl Default for BlocksArgs {
    fn default() -> Self {
        BlocksArgs {
            job: None,
            parallel: 3,
            warmup: 1800.0,
            measure: 600.0,
            flow: false,
            capped: false,
            only: None,
            timeout: Duration::from_secs(3600),
            report_only: false,
        }
    }
}

/// One block of a run: its number and files.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub n: i64,
    /// The test copy's blueprint string.
    pub test_copy: PathBuf,
    /// ports.json of the block's result.
    pub ports: PathBuf,
    /// The block's plan (blocks.py judged against plan.json; the check reads the rebalanced one where there is one).
    pub plan: PathBuf,
    /// Where its check writes (the report, the checkpoint, verify.txt).
    pub out: PathBuf,
}

/// The blocks of [run] that have a test copy, by number.
pub fn blocks_of(run: &Path) -> Vec<Block> {
    let rust = is_rust_run(run);
    let parent = if rust { run.join("blocks") } else { run.to_path_buf() };
    let mut out: Vec<Block> = std::fs::read_dir(&parent)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let n: i64 = name.strip_prefix("block_")?.parse().ok()?;
                    // (block_12 only, as blocks.py's fullmatch: not block_12.json, not block_+3.)
                    if !name["block_".len()..].chars().all(|c| c.is_ascii_digit()) {
                        return None;
                    }
                    let d = e.path();
                    let b = if rust {
                        Block {
                            n,
                            test_copy: d.join("result/test_output_string.txt"),
                            ports: d.join("result/ports.json"),
                            plan: d.join("plan.json"),
                            out: d.join("check"),
                        }
                    } else {
                        Block {
                            n,
                            test_copy: d.join("test_output_string.txt"),
                            ports: d.join("ports.json"),
                            plan: d.join("plan.json"),
                            out: d.clone(),
                        }
                    };
                    b.test_copy.exists().then_some(b)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|b| b.n);
    out
}

/// The job blocks.py checks with by default: the run's own.
pub fn default_job(run: &Path) -> Option<PathBuf> {
    let p = if is_rust_run(run) { run.join("job.json") } else { run.join("resume/job.json") };
    p.exists().then_some(p)
}

/// verify.py's options for a block's check: `--warmup W --measure M --machines [--job J] [--flow] [--uncapped]`.
pub fn check_flags(a: &BlocksArgs) -> Vec<String> {
    let mut f = vec![
        "--warmup".to_string(),
        PyNum::Float(a.warmup).str(),
        "--measure".into(),
        PyNum::Float(a.measure).str(),
        "--machines".into(),
    ];
    if let Some(j) = &a.job {
        f.extend(["--job".into(), j.display().to_string()]);
    }
    if a.flow {
        f.push("--flow".into());
    }
    if !a.capped {
        f.push("--uncapped".into());
    }
    f
}

/// What a block's check reads: its test copy, the job, its ports and plan (the rebalanced one in a Kotlin block
/// folder when there is one, as verify.py read it).
fn block_inputs(b: &Block, job: Option<&Path>) -> Result<CheckInputs> {
    let text = std::fs::read_to_string(&b.test_copy).with_context(|| b.test_copy.display().to_string())?;
    let plan_file = if b.plan.parent() == Some(b.out.as_path()) { built_plan_path(&b.out) } else { b.plan.clone() };
    Ok(CheckInputs {
        blueprint: text.trim().to_string(),
        job: job.map(read_json_opt).transpose()?.flatten(),
        ports: read_json_opt(&b.ports)?,
        plan: read_json_opt(&plan_file)?,
        out: Some(b.out.clone()),
    })
}

/// One block's check, its lines to verify.txt in its folder, stopped after [timeout]: its exit code as verify.py's
/// (0 passed, 1 failed or stopped).
fn check_block(b: &Block, a: &BlocksArgs, o: &Options, env: &GameEnv) -> Result<i32> {
    std::fs::create_dir_all(&b.out)?;
    let file = Mutex::new(std::fs::File::create(b.out.join("verify.txt"))?);
    let on_line = |l: &str| {
        let _ = writeln!(file.lock().unwrap_or_else(|e| e.into_inner()), "{l}");
    };
    let stop = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    let inputs = block_inputs(b, a.job.as_deref())?;
    std::thread::scope(|sc| {
        // (The watchdog: the check stops at its next look at the flag, after a checkpoint.)
        sc.spawn(|| {
            let t = Instant::now();
            while !done.load(Ordering::Relaxed) {
                if t.elapsed() >= a.timeout {
                    stop.store(true, Ordering::Relaxed);
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let ctl = Control { on_line: &on_line, stop: &stop };
        let end = check(&inputs, o, env, &ctl);
        done.store(true, Ordering::Relaxed);
        match end {
            Ok(CheckEnd::Done(r)) => Ok(if r.verdict.passed { 0 } else { 1 }),
            Ok(CheckEnd::Stopped) => {
                on_line(&format!("stopped after {} s (--timeout)", a.timeout.as_secs()));
                anyhow::bail!("block {}: stopped after {} s (--timeout)", b.n, a.timeout.as_secs())
            }
            Ok(CheckEnd::ExportOnly) => Ok(0),
            Err(e) => {
                on_line(&format!("{e:#}"));
                Err(e)
            }
        }
    })
}

/// A block's report judged: its machines, those standing full, the deadlocked ones and those idle.
#[derive(Debug, Default)]
pub struct BlockJudged {
    pub machines: usize,
    pub full: Vec<Value>,
    /// (recipe, x, y, its own ingredients in its output)
    pub deadlocked: Vec<(String, String, String, Vec<String>)>,
    /// (recipe, x, y, status)
    pub idle: Vec<(String, String, String, String)>,
}

/// blocks.py judge_block: None when the block has no report.
pub fn judge_block(b: &Block) -> Result<Option<BlockJudged>> {
    let Some(report) = read_json_opt(&b.out.join("verify_report.json"))? else { return Ok(None) };
    // (By the recipe's name without tag or quality: the plan names a fluid's temperature in it, "agar#150", the
    // report never.)
    let mut planned: IndexMap<String, usize> = IndexMap::new();
    if let Ok(Some(plan)) = read_json_opt(&b.plan) {
        for m in list(plan.get("machines")) {
            *planned.entry(base(s(m.get("recipe"))).to_string()).or_default() += 1;
        }
    }
    let mut j = BlockJudged { machines: list(report.get("machines")).len(), ..Default::default() };
    for m in list(report.get("machines")) {
        let statuses = m.get("statuses");
        let n = crate::py::fsum(crate::analysis::entries(statuses).map(|(_, v)| num(Some(v))));
        let n = if n == 0.0 { 1.0 } else { n };
        let recipe = s(m.get("recipe")).to_string();
        let (x, y) = (py_str(m.get("x")), py_str(m.get("y")));
        if num(statuses.and_then(|st| st.get("full_output"))) / n >= 0.5 {
            j.full.push(m.clone());
            let inputs: Vec<&String> = crate::analysis::entries(m.get("input")).map(|(k, _)| k).collect();
            let mut own: Vec<String> = crate::analysis::entries(m.get("output"))
                .map(|(k, _)| k)
                .filter(|k| inputs.contains(k))
                .cloned()
                .collect();
            own.sort();
            own.dedup();
            if !own.is_empty() {
                j.deadlocked.push((recipe.clone(), x.clone(), y.clone(), own));
            }
        }
        if num(m.get("crafts")) == 0.0 && planned.contains_key(base(&recipe)) && s(m.get("status")) != "working" {
            j.idle.push((recipe, x, y, py_str(m.get("status"))));
        }
    }
    Ok(Some(j))
}

/// The summary blocks.py prints and writes to blocks_check.txt, and whether some block has a deadlocked machine.
pub fn summary(blocks: &[Block]) -> Result<(String, bool)> {
    let (mut lines, mut any_dead) = (vec![], false);
    for b in blocks {
        let Some(j) = judge_block(b)? else {
            lines.push(format!("block {}: no report", b.n));
            continue;
        };
        any_dead |= !j.deadlocked.is_empty();
        lines.push(format!(
            "block {}: {} machines, {} standing full, {} deadlocked, {} crafted nothing while measured",
            b.n,
            j.machines,
            j.full.len(),
            j.deadlocked.len(),
            j.idle.len()
        ));
        for (recipe, x, y, items) in &j.deadlocked {
            lines.push(format!(
                "  DEADLOCK {recipe} at ({x},{y}): its output holds its own ingredient {}",
                items.join(", ")
            ));
        }
        for m in &j.full {
            let (recipe, x, y) = (s(m.get("recipe")), py_str(m.get("x")), py_str(m.get("y")));
            if !j.deadlocked.iter().any(|d| d.0 == recipe && d.1 == x && d.2 == y) {
                let output = m.get("output").map_or("None".to_string(), repr_value);
                lines.push(format!("  full {recipe} at ({x},{y}): output {output}"));
            }
        }
        for (recipe, x, y, st) in j.idle.iter().take(10) {
            lines.push(format!("  idle {recipe} at ({x},{y}): {st}"));
        }
        if j.idle.len() > 10 {
            lines.push(format!("  ... {} more idle", j.idle.len() - 10));
        }
    }
    Ok((lines.join("\n"), any_dead))
}

/// blocks.py main: the blocks of [run] checked ([a].parallel at once, each line of progress to [say]) unless
/// `report_only`, then summarized to [say] and <run>/blocks_check.txt. Returns the exit code (1: a block has a
/// deadlocked machine).
pub fn run(run: &Path, a: &BlocksArgs, env: &GameEnv, say: &(dyn Fn(&str) + Sync)) -> Result<i32> {
    let mut a = a.clone();
    if a.job.is_none() {
        a.job = default_job(run);
    }
    let mut bs = blocks_of(run);
    if let Some(want) = &a.only {
        bs.retain(|b| want.contains(&b.n));
    }
    if !a.report_only {
        let (_, o) = Options::parse_args(&check_flags(&a))?;
        let next = AtomicUsize::new(0);
        std::thread::scope(|sc| {
            for _ in 0..a.parallel.max(1) {
                sc.spawn(|| loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(b) = bs.get(i) else { break };
                    match check_block(b, &a, &o, env) {
                        Ok(code) => say(&format!("block {}: checked (exit {code})", b.n)),
                        Err(e) => say(&format!("a block check failed: {e:#}")),
                    }
                });
            }
        });
    }
    let (text, any_dead) = summary(&bs)?;
    say(&text);
    std::fs::write(run.join("blocks_check.txt"), format!("{text}\n"))?;
    Ok(if any_dead { 1 } else { 0 })
}
