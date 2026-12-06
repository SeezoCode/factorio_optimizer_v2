//! `fo`: the optimizer's command line (port of Main.kt, with runs as phases, see docs/RUST_PORT.md).
//!
//! ```text
//! fo new <job.json> [--name N] [--runs DIR] [--tuning T]     a run folder for a job
//! fo run <job.json | run folder> [--until PHASE] [...]       its phases in order (stitch only when --until says so;
//!                                                           sim and check as the job's checks section says)
//! fo phase <run> <phase> [--limit S] [--until-stopped] [--threads N] [--fresh] [--level L] [--check-flags F]
//! fo status <run>                                            every phase and where it stands
//! fo cmd <run> <phase|*> <text...>                           a command to the running phase, and its answer
//! fo log <run> [--follow] [--all]                            the run's progress lines
//! fo serve [--port 8765] [--runs DIR] [--cores N]            the browser UI and its job queue
//! fo tuning [--job J] [--tuning T]                           every tuning knob with its value
//! fo verify-kit <dir>                                        the in-game verification blueprints
//! fo test-copy <dir> [--job J]                               a layout's test copy again, with this version's harness
//! fo diag | recheck | sweep | fuzz ...                       the diagnostic tools (tools.rs)
//! fo bp analyze | testcopy | benchmark | fetch ...           community blueprints (bp.rs)
//! fo export-data <out.json> [--mods a,b]                     the game data, exported from the local Factorio
//! ```

mod bp;
mod queue;
mod results;
mod server;
mod tools;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use fo_run::commands::send;
use fo_run::events::{read_from, EVENTS};
use fo_run::{run_phase, Phase, PhaseOptions, RunDir};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "fo", version, about = "Factorio layout optimizer: plans, searches, stitches and checks factories")]
struct Cli {
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Args, Clone, Default)]
struct PhaseFlags {
    /// Seconds the phase may run (default: the job's budget share).
    #[arg(long)]
    limit: Option<f64>,
    /// Block search or single search until stopped (fo cmd <run> blocks stop), not until a time limit.
    #[arg(long)]
    until_stopped: bool,
    /// Threads (default: the job's search.threads).
    #[arg(long)]
    threads: Option<i32>,
    /// Start afresh, without the saved layouts (a check: without its checkpoint).
    #[arg(long)]
    fresh: bool,
    /// sim and check: the help level (L5, L4, L3s, L2s, L3, L2, L1, L1c, L1s, L0; default: the job's checks.level,
    /// else L0).
    #[arg(long)]
    level: Option<String>,
    /// sim and check: the game check's flags on top of the level's, in one argument ("--measure 3600 --history-s 60":
    /// game seconds; `fo-check --help` lists them all).
    #[arg(long, allow_hyphen_values = true)]
    check_flags: Option<String>,
}

impl PhaseFlags {
    fn options(&self) -> PhaseOptions {
        PhaseOptions {
            limit_s: self.limit,
            until_stopped: self.until_stopped,
            threads: self.threads,
            fresh: self.fresh,
            level: self.level.clone(),
            check_flags: self.check_flags.as_deref().map(split_flags).unwrap_or_default(),
        }
    }
}

/// Flags given in one argument, split at whitespace.
/// `--check-flags`' one string as arguments: split at whitespace, except within double or single quotes (a value with
/// spaces: `--seed-add "iron-plate, water"`).
pub fn split_flags(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut any = false;
    for ch in s.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                any = true;
            }
            None if ch.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            None => {
                cur.push(ch);
                any = true;
            }
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[derive(Subcommand)]
enum Command {
    /// A new run folder for a job.
    New {
        job: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, default_value = "runs")]
        runs: PathBuf,
        #[arg(long)]
        tuning: Option<PathBuf>,
    },
    /// A job's phases in order: plan, then split and blocks (a factory of blocks) or search (one box), then emit,
    /// then the flow model and the game check as the job's checks section says. Stitching runs on command only: give
    /// --until stitch or --until emit to include it.
    Run {
        /// A job file (a new run folder is made for it) or a run folder.
        target: PathBuf,
        /// The last phase to run.
        #[arg(long)]
        until: Option<String>,
        #[arg(long, default_value = "runs")]
        runs: PathBuf,
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        flags: PhaseFlags,
    },
    /// One phase of a run, in this process.
    Phase {
        run: PathBuf,
        phase: String,
        #[command(flatten)]
        flags: PhaseFlags,
    },
    /// Every phase of a run and where it stands.
    Status { run: PathBuf },
    /// A command to a run's phase ("*": whichever runs), and its answer.
    Cmd {
        run: PathBuf,
        to: String,
        #[arg(trailing_var_arg = true, required = true)]
        text: Vec<String>,
    },
    /// The run's progress lines.
    Log {
        run: PathBuf,
        /// Keep printing new lines.
        #[arg(long)]
        follow: bool,
        /// Every event as JSON, not only progress lines.
        #[arg(long)]
        all: bool,
    },
    /// The browser UI and its job queue.
    Serve {
        #[arg(long, default_value_t = 8765)]
        port: u16,
        #[arg(long, default_value = "runs")]
        runs: PathBuf,
        /// Cores the queue may keep busy (default: all).
        #[arg(long)]
        cores: Option<i32>,
        /// The Results tab also shows the campaign's old check folders here (solves).
        #[arg(long)]
        legacy: Option<PathBuf>,
        /// The campaign file for the Results tab (the items in order, notes; see `fo results`).
        #[arg(long)]
        campaign: Option<PathBuf>,
    },
    /// Every layout's verdicts by help level, grouped by what the layouts make, with each level's best: a markdown
    /// table, or JSON. With --write, the table goes into each file between <!-- campaign:start --> and
    /// <!-- campaign:end -->.
    Results {
        #[arg(long, default_value = "runs")]
        runs: PathBuf,
        /// Also the campaign's old check folders (solves): layouts with best_blueprint.json, checks with cmd.txt,
        /// level.txt and verify.out.
        #[arg(long)]
        legacy: Option<PathBuf>,
        /// The items to show, in order, with a note for those without a layout:
        /// {"items": [{"item": "py-science-pack-4", "note": "stitch not run"}]}.
        #[arg(long)]
        campaign: Option<PathBuf>,
        #[arg(long)]
        json: bool,
        /// Markdown files to write the table into (between the campaign markers).
        #[arg(long)]
        write: Vec<PathBuf>,
    },
    /// Every tuning knob with its value (after a job's overrides).
    Tuning {
        #[arg(long)]
        job: Option<PathBuf>,
        #[arg(long)]
        tuning: Option<PathBuf>,
    },
    /// Refits the placer's q(k) table and the search's area factor from short searches of [jobs]: every chain they
    /// route, and each job's best box against its machine area. Writes the tuning (built in from
    /// data/tuning.json) unless --write says where.
    Calibrate {
        #[arg(required = true)]
        jobs: Vec<PathBuf>,
        /// Seconds of search per job.
        #[arg(long, default_value_t = 60.0)]
        budget: f64,
        /// The tuning to start from (default: the built-in one).
        #[arg(long)]
        tuning: Option<PathBuf>,
        /// Each job's search log goes to <out>/<job>/log.txt.
        #[arg(long, default_value = "runs/calibration")]
        out: PathBuf,
        #[arg(long, default_value = "data/tuning.json")]
        write: PathBuf,
    },
    /// The in-game verification blueprints (docs/VERIFY.md).
    VerifyKit { dir: PathBuf },
    /// A finished layout's test copy (test_output_string.txt) again, with this version's harness.
    TestCopy {
        dir: PathBuf,
        #[arg(long)]
        job: Option<PathBuf>,
    },
    #[command(flatten)]
    Tool(tools::Tool),
    #[command(flatten)]
    Bp(bp::BpTool),
}

fn main() {
    let cli = Cli::parse();
    if let Err(e) = real_main(cli) {
        eprintln!("error: {e:#}");
        std::process::exit(2);
    }
}

fn read(p: &Path) -> Result<String> {
    std::fs::read_to_string(p).with_context(|| format!("{}", p.display()))
}

/// A run name from a job file: its name and the time ("red_1_am1 2026-12-05 19-40-12").
fn run_name(job: &Path) -> String {
    let stem = job.file_stem().map_or_else(|| "run".into(), |s| s.to_string_lossy().into_owned());
    format!("{stem} {}", server::stamp())
}

fn new_run(job: &Path, name: Option<String>, runs: &Path, tuning: Option<&Path>) -> Result<RunDir> {
    let text = read(job)?;
    let tuning_text = tuning.map(read).transpose()?;
    let name = name.unwrap_or_else(|| run_name(job));
    RunDir::create(runs, &name, &text, tuning_text.as_deref())
}

fn phase_named(s: &str) -> Result<Phase> {
    Phase::parse(s).with_context(|| {
        format!("no phase \"{s}\" (phases: {})", Phase::ALL.iter().map(|p| p.name()).collect::<Vec<_>>().join(", "))
    })
}

fn print_status(run: &RunDir) -> Result<()> {
    println!("{}", run.root.display());
    for s in run.states()? {
        let changed =
            if s.changed.is_empty() { String::new() } else { format!(" (changed: {})", s.changed.join(", ")) };
        println!("  {:<7} {:<8} {}{}", s.phase.name(), s.state, s.summary, changed);
    }
    Ok(())
}

fn real_main(cli: Cli) -> Result<()> {
    match cli.cmd {
        Command::New { job, name, runs, tuning } => {
            let run = new_run(&job, name, &runs, tuning.as_deref())?;
            println!("{}", run.root.display());
        }
        Command::Run { target, until, runs, name, flags } => {
            let run = if target.join("job.json").is_file() {
                RunDir::open(&target)?
            } else {
                new_run(&target, name, &runs, None)?
            };
            println!("run: {}", run.root.display());
            let until = until.as_deref().map(phase_named).transpose()?;
            let mut i = 0;
            loop {
                // (The phases are known once the plan says whether this is a factory of blocks.)
                let phases = run.phases()?;
                let Some(&p) = phases.get(i) else { break };
                i += 1;
                // The checks after emit: as the job's checks section says, or when --until names them.
                if matches!(p, Phase::Sim | Phase::Check) {
                    let checks = run.config()?.checks;
                    let asked = match p {
                        Phase::Sim => checks.as_ref().is_some_and(|c| c.sim),
                        _ => checks.as_ref().is_some_and(|c| c.game),
                    };
                    if !asked && until != Some(p) {
                        continue;
                    }
                    if p == Phase::Check && !fo_check::GameEnv::from_env().binary.is_file() {
                        println!("no game here for the game check (FACTORIO): left out");
                        continue;
                    }
                }
                // Stitching only on command: here, only when --until names it or a later phase.
                let wanted_stitch = until.is_some_and(|u| {
                    phases.iter().position(|&x| x == u) >= phases.iter().position(|&x| x == Phase::Stitch)
                });
                if p == Phase::Stitch && !wanted_stitch {
                    println!("blocks done; stitch them with: fo phase \"{}\" stitch", run.root.display());
                    break;
                }
                if p == Phase::Emit && phases.contains(&Phase::Stitch) && !wanted_stitch {
                    break;
                }
                let o = run_following(&run, p, flags.options())?;
                if o.state == "failed" {
                    bail!("{p} failed: {}", o.summary);
                }
                if o.state == "stopped" || until == Some(p) {
                    break;
                }
            }
        }
        Command::Phase { run, phase, flags } => {
            let run = RunDir::open(&run)?;
            let p = phase_named(&phase)?;
            let o = run_following(&run, p, flags.options())?;
            if o.state == "failed" {
                std::process::exit(1);
            }
        }
        Command::Status { run } => print_status(&RunDir::open(&run)?)?,
        Command::Cmd { run, to, text } => {
            let run = RunDir::open(&run)?;
            let text = text.join(" ");
            if to != "*" {
                let p = phase_named(&to)?;
                if run.running(p).is_none() {
                    bail!("{p} is not running");
                }
            }
            let path = run.root.join(EVENTS);
            let start = std::fs::metadata(&path).map_or(0, |m| m.len());
            let id = send(&run.root, &to, &text)?;
            // Its answer, within ten seconds.
            let t0 = Instant::now();
            let mut off = start;
            while t0.elapsed() < Duration::from_secs(10) {
                let (lines, next) = read_from(&path, off)?;
                off = next;
                for (_, v) in lines {
                    if v["kind"] == "command" && v["id"] == id.as_str() && v["state"] != "received" {
                        println!("{}: {}", v["state"].as_str().unwrap_or(""), v["message"].as_str().unwrap_or(""));
                        return Ok(());
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            bail!("no answer within 10 s (is the phase running?)");
        }
        Command::Log { run, follow: f, all } => {
            let run = RunDir::open(&run)?;
            let done = std::sync::atomic::AtomicBool::new(!f);
            follow_all(&run.root.join(EVENTS), all, &done);
        }
        Command::Serve { port, runs, cores, legacy, campaign } => {
            server::serve(port, &runs, cores, legacy, campaign)?
        }
        Command::Results { runs, legacy, campaign, json, write } => {
            let c = match &campaign {
                Some(p) => serde_json::from_str(&read(p)?).with_context(|| format!("the campaign file {}", p.display()))?,
                None => results::Campaign::default(),
            };
            let r = results::collect(&runs, legacy.as_deref(), &c)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&r)?);
            } else {
                let s = server::stamp();
                let when = format!("{} {}:{} UTC", &s[..10], &s[11..13], &s[14..16]);
                let table = format!(
                    "{}\n\nUpdated {}. Hours are game hours (warm-up included); a pass is the in-game check's verdict over \
                     the level's whole run. The layouts are drawn in the page's Results tab (`fo serve`).",
                    results::markdown(&r),
                    when
                );
                for f in &write {
                    let text = read(f)?;
                    match results::put_between_markers(&text, &table) {
                        Some(new) if new != text => std::fs::write(f, new)?,
                        Some(_) => {}
                        None => eprintln!("{}: no <!-- campaign:start --> ... <!-- campaign:end --> markers", f.display()),
                    }
                }
                println!("{table}");
            }
        }
        Command::Tuning { job, tuning } => {
            let base = match tuning {
                Some(t) => fo_core::config::Tuning::parse(&read(&t)?)?,
                None => fo_core::config::Tuning::defaults(),
            };
            let t = match job {
                Some(j) => {
                    base.with_overrides(fo_core::config::RunConfiguration::parse(&read(&j)?)?.tuning.as_ref())?
                }
                None => base,
            };
            println!("{}", t.to_json());
        }
        Command::Calibrate { jobs, budget, tuning, out, write } => {
            let data = fo_core::data::load_default_data();
            let base = match tuning {
                Some(t) => fo_core::config::Tuning::parse(&read(&t)?)?,
                None => fo_core::config::Tuning::defaults(),
            };
            let jobs: Vec<(String, fo_core::config::RunConfiguration)> = jobs
                .iter()
                .map(|j| -> Result<_> {
                    let name = j.file_stem().map_or("job".into(), |s| s.to_string_lossy().into_owned());
                    Ok((name, fo_core::config::RunConfiguration::parse(&read(j)?)?))
                })
                .collect::<Result<_>>()?;
            let say = |l: &str| eprintln!("{l}");
            let res = fo_core::search::calibrate(&data, &jobs, &base, budget, Some(&out), &say)?;
            for l in &res.report {
                println!("{l}");
            }
            if let Some(d) = write.parent().filter(|d| !d.as_os_str().is_empty()) {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&write, res.tuning.to_json())?;
            println!("wrote {} from {} routed chains", write.display(), res.samples);
        }
        Command::VerifyKit { dir } => {
            let kit = fo_core::emit::verify_kit::VerifyKit::load();
            kit.write(&dir)?;
            println!("wrote {} verification blueprints to {}", kit.cases.len(), dir.display());
        }
        Command::TestCopy { dir, job } => test_copy(&dir, job.as_deref())?,
        Command::Tool(t) => tools::run(t)?,
        Command::Bp(t) => bp::run(t)?,
    }
    Ok(())
}

/// Runs phase [p] with its progress lines on the terminal as it writes them to the event log.
fn run_following(run: &RunDir, p: Phase, opts: PhaseOptions) -> Result<fo_run::Outcome> {
    let done = std::sync::atomic::AtomicBool::new(false);
    let path = run.root.join(EVENTS);
    let start = std::fs::metadata(&path).map_or(0, |m| m.len());
    std::thread::scope(|s| {
        s.spawn(|| follow(&path, start, false, &done));
        let o = run_phase(run, p, opts);
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        o
    })
}

/// Prints progress lines from [start] until [done] (then what is left).
fn follow(path: &Path, start: u64, all: bool, done: &std::sync::atomic::AtomicBool) {
    let mut off = start;
    loop {
        let finished = done.load(std::sync::atomic::Ordering::Relaxed);
        if let Ok((lines, next)) = read_from(path, off) {
            off = next;
            for (_, v) in lines {
                print_event(&v, all);
            }
        }
        if finished {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

fn follow_all(path: &Path, all: bool, done: &std::sync::atomic::AtomicBool) {
    follow(path, 0, all, done)
}

/// A line to stdout; a closed pipe (`fo log | head`) ends the program quietly.
fn out(line: &str) {
    use std::io::Write;
    if writeln!(std::io::stdout().lock(), "{line}").is_err() {
        std::process::exit(0);
    }
}

fn print_event(v: &serde_json::Value, all: bool) {
    if all {
        out(&v.to_string());
        return;
    }
    let phase = v["phase"].as_str().unwrap_or("");
    match v["kind"].as_str() {
        Some("say") if v.get("job").is_none() => out(&format!("[{phase}] {}", v["text"].as_str().unwrap_or(""))),
        Some("command") if v["state"] != "received" => out(&format!(
            "[{phase}] command {}: {}",
            v["state"].as_str().unwrap_or(""),
            v["message"].as_str().unwrap_or("")
        )),
        _ => {}
    }
}

/// Main.kt writeTestCopy: <dir>/test_output_string.txt and test_feeds.txt again from its blueprint and ports.json.
fn test_copy(dir: &Path, job: Option<&Path>) -> Result<()> {
    use fo_core::geom::Tile;
    use fo_core::validate::{OutputSpec, SourceSpec};
    let ports: serde_json::Value = serde_json::from_str(&read(&dir.join("ports.json"))?)?;
    let num = |v: &serde_json::Value| -> Result<i32> {
        v.as_i64().map(|x| x as i32).or_else(|| v.as_str().and_then(|s| s.parse().ok())).context("ports.json: a number")
    };
    let (w, h) = (num(&ports["box"]["w"])?, num(&ports["box"]["h"])?);
    let config = match job {
        Some(j) => fo_core::config::RunConfiguration::parse(&read(j)?)?,
        None => {
            match ["resume/job.json", "../job.json", "../../job.json"].iter().map(|p| dir.join(p)).find(|p| p.is_file())
            {
                Some(p) => fo_core::config::RunConfiguration::parse(&read(&p)?)?,
                None => fo_core::config::RunConfiguration::parse(r#"{"targets": []}"#)?,
            }
        }
    };
    let data = fo_core::data::load_root_data(config.data.as_deref().unwrap_or("recipes.json"))?;
    let bp = fo_core::emit::blueprint::decode_blueprint(read(&dir.join("best_output_string.txt"))?.trim())?;
    let decoded = fo_core::emit::blueprint::to_layout(&bp, w, h)?;
    // Farms' modules chosen again for their recipes (an older run's may be ones the recipe refuses): the blueprint too.
    let layout = fo_core::power::harness::with_farm_modules(&decoded, &data, &config);
    let q = config.build_quality();
    if layout.entities != decoded.entities {
        let changed = layout.entities.iter().zip(&decoded.entities).filter(|(a, b)| a.modules != b.modules).count();
        std::fs::write(dir.join("best_output_string.txt"), layout.to_blueprint_string(&q))?;
        std::fs::write(dir.join("best_blueprint.json"), layout.to_blueprint(&q).to_json())?;
        println!("modules of {changed} farm(s) chosen again for their recipes; best_output_string.txt rewritten");
    }
    let list = |k: &str| ports[k].as_array().cloned().unwrap_or_default();
    let s = |o: &serde_json::Value, k: &str| o[k].as_str().map(|x| x.to_string()).unwrap_or_else(|| o[k].to_string());
    let f = |o: &serde_json::Value, k: &str| {
        o[k].as_f64().or_else(|| o[k].as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
    };
    let b = |o: &serde_json::Value, k: &str| o[k].as_bool().unwrap_or(o[k].as_str() == Some("true"));
    let sources: Vec<SourceSpec> = list("inputs")
        .iter()
        .map(|o| -> Result<SourceSpec> {
            Ok(SourceSpec {
                tile: Tile::new(num(&o["x"])?, num(&o["y"])?),
                item: s(o, "item"),
                rate: f(o, "rate"),
                fluid: b(o, "fluid"),
                lane: match o["lane"].as_str() {
                    Some("left") => 0,
                    Some("right") => 1,
                    _ => -1,
                },
                port: -1,
                requester: false,
            })
        })
        .collect::<Result<_>>()?;
    let outputs: Vec<OutputSpec> = list("outputs")
        .iter()
        .map(|o| -> Result<OutputSpec> {
            Ok(OutputSpec {
                tile: Tile::new(num(&o["x"])?, num(&o["y"])?),
                item: s(o, "item"),
                rate: f(o, "rate"),
                fluid: b(o, "fluid"),
                port: -1,
                local: false,
                sink: None,
                bot: false,
            })
        })
        .collect::<Result<_>>()?;
    let tc = fo_core::power::harness::test_copy(&layout, &sources, &outputs, &config);
    std::fs::write(dir.join("test_output_string.txt"), tc.layout.to_blueprint_string(&q))?;
    let feeds = if tc.warnings.is_empty() { "every port fed\n".to_string() } else { tc.warnings.join("\n") + "\n" };
    std::fs::write(dir.join("test_feeds.txt"), &feeds)?;
    println!("wrote {}: {}", dir.join("test_output_string.txt").display(), feeds.trim().replace('\n', "; "));
    Ok(())
}
