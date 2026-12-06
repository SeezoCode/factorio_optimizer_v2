//! The run folder: everything one run of a job reads and writes, so a run can be stopped, looked at, and continued
//! phase by phase, from the CLI or the browser UI.
//!
//! ```text
//! <run>/job.json          the job as given
//!       tuning.json       the tuning the run uses (the defaults with the job's overrides)
//!       events.jsonl      the event log (events.rs)
//!       commands.jsonl    commands to the running phase (commands.rs)
//!       plan/             plan.json
//!       split/            split.json (the resume format), plan_rebalanced.json
//!       blocks/           block_<n>.json (every layout of block n, the resume format), block_<n>/ its outputs
//!       stitch/           the stitched factory (result/), its floorplan state
//!       search/           a single box's search (result/)
//!       emit/             the run's outputs: blueprint strings, test copy, ports.json, blocks.json, notes
//!       <phase>/manifest.json   how the phase ended, when, and the hashes of what it read
//!       <phase>/running.json    while it runs: its process id
//! ```
//!
//! A phase is stale when something it read has changed since it ran (another plan, a block's new layout): the UI
//! shows it, and running it again takes the new inputs.

use anyhow::{anyhow, bail, Context, Result};
use fo_core::config::{RunConfiguration, Tuning};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// The production plan: recipes, machines, ports, nets.
    Plan,
    /// A factory of blocks: the plan split into blocks and floorplanned.
    Split,
    /// A factory of blocks: every block searched, in turns (the block engine).
    Blocks,
    /// A factory of blocks (blocks.repack): blocks far from the shape a floorplan of their real areas asks for, searched
    /// again at it; the stitch then picks among every shape a block has.
    Reshape,
    /// A factory of blocks: floorplan the blocks' layouts and route between them (on command only).
    Stitch,
    /// A factory of blocks (blocks.merge): neighbouring blocks of the stitched factory made one and searched again from
    /// their placements; kept when the factory gets smaller.
    Merge,
    /// A job that fits one box: its search.
    Search,
    /// The run's outputs from the best result: blueprint strings, test copy, ports, notes.
    Emit,
    /// The flow model on the emitted layout.
    Sim,
    /// The in-game check (a headless server over RCON).
    Check,
}

impl Phase {
    pub const ALL: [Phase; 10] = [
        Phase::Plan,
        Phase::Split,
        Phase::Blocks,
        Phase::Reshape,
        Phase::Stitch,
        Phase::Merge,
        Phase::Search,
        Phase::Emit,
        Phase::Sim,
        Phase::Check,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::Plan => "plan",
            Phase::Split => "split",
            Phase::Blocks => "blocks",
            Phase::Reshape => "reshape",
            Phase::Stitch => "stitch",
            Phase::Merge => "merge",
            Phase::Search => "search",
            Phase::Emit => "emit",
            Phase::Sim => "sim",
            Phase::Check => "check",
        }
    }

    pub fn parse(s: &str) -> Option<Phase> {
        Phase::ALL.into_iter().find(|p| p.name() == s)
    }
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// How a phase ended and what it read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub phase: Phase,
    /// done, stopped (by a command or its time limit, with what it had so far), failed.
    pub state: String,
    pub started: f64,
    pub finished: f64,
    /// What it read: a name and the hash of its content.
    pub inputs: IndexMap<String, String>,
    /// One line: what came of it.
    pub summary: String,
}

/// The process running a phase now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Running {
    pub pid: u32,
    pub started: f64,
}

/// A phase as the UI shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct PhaseState {
    pub phase: Phase,
    /// "running", "done", "stopped", "failed", "stale" (done, but its inputs changed since), "ready" (its inputs are
    /// there), "waiting" (not yet: an earlier phase first).
    pub state: String,
    pub summary: String,
    /// Inputs changed since it ran.
    pub changed: Vec<String>,
    pub manifest: Option<Manifest>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash_file(p: &Path) -> Option<String> {
    std::fs::read(p).ok().map(|b| sha256_hex(&b))
}

/// Whether process [pid] exists (Linux: /proc; elsewhere `kill -0`). Until 2026-12-06 every process counted as alive
/// off Linux, so on a Mac a phase whose process died (killed from the Activity Monitor, or with the server) stayed
/// "running" for good: its queue item never ended and the phase could not be started again.
pub fn alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        // (A zombie, ended but not yet reaped by its parent, is not alive: state Z after the command's ")".)
        match std::fs::read_to_string(Path::new("/proc").join(pid.to_string()).join("stat")) {
            Ok(st) => st.rsplit_once(')').is_none_or(|(_, rest)| !rest.trim_start().starts_with('Z')),
            Err(_) => false,
        }
    } else {
        alive_by_signal(pid)
    }
}

/// Whether `kill -0` finds process [pid] (how [alive] tells off Linux; it works on Linux too, so it is tested there).
fn alive_by_signal(pid: u32) -> bool {
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// When process [pid] started (seconds since the epoch, to the second: `ps`'s elapsed time); none when it is not
/// running or `ps` cannot tell.
pub fn started_at(pid: u32) -> Option<f64> {
    let out = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "etime="]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let etime = parse_etime(text.trim())?;
    Some(crate::events::now_s() - etime)
}

/// `ps`'s elapsed time, [[dd-]hh:]mm:ss, in seconds.
fn parse_etime(s: &str) -> Option<f64> {
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<f64>().ok()?, r),
        None => (0.0, s),
    };
    let mut secs = 0.0;
    for part in rest.split(':') {
        secs = secs * 60.0 + part.parse::<f64>().ok()?;
    }
    Some(days * 86400.0 + secs)
}

/// Whether [pid] is alive and is the process that was there at [since] (seconds since the epoch): one that started
/// later got the number after the first one ended (process ids come round again), so it is not the phase, and is
/// never killed for it.
pub fn alive_since(pid: u32, since: f64) -> bool {
    alive(pid) && started_at(pid).is_none_or(|s| s <= since + 2.0)
}

#[derive(Clone, Debug)]
pub struct RunDir {
    pub root: PathBuf,
}

impl RunDir {
    /// A new run folder [parent]/[name] for [job_text] (checked first), with the tuning the run is to use: [tuning_text]
    /// or the defaults, with the job's own overrides.
    pub fn create(parent: &Path, name: &str, job_text: &str, tuning_text: Option<&str>) -> Result<RunDir> {
        let config = RunConfiguration::parse(job_text).context("the job")?;
        let base = match tuning_text {
            Some(t) => Tuning::parse(t).context("the tuning")?,
            None => Tuning::defaults(),
        };
        let tuning = base.with_overrides(config.tuning.as_ref()).context("the job's tuning section")?;
        let root = parent.join(name);
        if root.join("job.json").exists() {
            bail!("{} already holds a run", root.display());
        }
        std::fs::create_dir_all(&root).with_context(|| format!("{}", root.display()))?;
        std::fs::write(root.join("job.json"), job_text)?;
        std::fs::write(root.join("tuning.json"), tuning.to_json())?;
        Ok(RunDir { root })
    }

    pub fn open(path: &Path) -> Result<RunDir> {
        if !path.join("job.json").is_file() {
            bail!("{} is not a run folder (no job.json)", path.display());
        }
        Ok(RunDir { root: path.to_path_buf() })
    }

    pub fn name(&self) -> String {
        self.root.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }

    pub fn job_text(&self) -> Result<String> {
        std::fs::read_to_string(self.root.join("job.json")).context("job.json")
    }

    pub fn config(&self) -> Result<RunConfiguration> {
        RunConfiguration::parse(&self.job_text()?).context("job.json")
    }

    pub fn tuning(&self) -> Result<Tuning> {
        let p = self.root.join("tuning.json");
        match std::fs::read_to_string(&p) {
            Ok(t) => Tuning::parse(&t).context("tuning.json"),
            Err(_) => Tuning::defaults().with_overrides(self.config()?.tuning.as_ref()),
        }
    }

    pub fn dir(&self, phase: Phase) -> PathBuf {
        self.root.join(phase.name())
    }

    pub fn manifest(&self, phase: Phase) -> Option<Manifest> {
        let text = std::fs::read_to_string(self.dir(phase).join("manifest.json")).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn write_manifest(&self, m: &Manifest) -> Result<()> {
        let d = self.dir(m.phase);
        std::fs::create_dir_all(&d)?;
        std::fs::write(d.join("manifest.json"), serde_json::to_string_pretty(m)? + "\n")?;
        Ok(())
    }

    /// The process running [phase], if one is alive (and is the one that claimed it: [alive_since]).
    pub fn running(&self, phase: Phase) -> Option<Running> {
        let text = std::fs::read_to_string(self.dir(phase).join("running.json")).ok()?;
        let r: Running = serde_json::from_str(&text).ok()?;
        alive_since(r.pid, r.started).then_some(r)
    }

    /// Marks [phase] as running in this process; fails if another live process runs it.
    pub fn claim(&self, phase: Phase) -> Result<()> {
        if let Some(r) = self.running(phase) {
            if r.pid != std::process::id() {
                bail!("{phase} is already running (process {})", r.pid);
            }
        }
        let d = self.dir(phase);
        std::fs::create_dir_all(&d)?;
        let r = Running { pid: std::process::id(), started: crate::events::now_s() };
        std::fs::write(d.join("running.json"), serde_json::to_string(&r)?)?;
        Ok(())
    }

    pub fn release(&self, phase: Phase) {
        let _ = std::fs::remove_file(self.dir(phase).join("running.json"));
    }

    /// Is this a factory of blocks? From the plan once there is one (more machines than blocks.max_machines), else
    /// from the job (a blocks section).
    pub fn blocks_run(&self) -> Result<bool> {
        let config = self.config()?;
        let Some(cfg) = config.blocks.as_ref() else { return Ok(false) };
        match plan_machines(&self.dir(Phase::Plan).join("plan.json")) {
            Some(n) => Ok(n > cfg.max_machines as usize),
            None => Ok(true),
        }
    }

    /// The phases of this run, in order (reshape and merge only where the job's blocks section turns them on).
    pub fn phases(&self) -> Result<Vec<Phase>> {
        Ok(if self.blocks_run()? {
            let config = self.config()?;
            let (repack, merge) = config.blocks.as_ref().map_or((false, false), |b| (b.repack, b.merge));
            let mut v = vec![Phase::Plan, Phase::Split, Phase::Blocks];
            if repack {
                v.push(Phase::Reshape);
            }
            v.push(Phase::Stitch);
            if merge {
                v.push(Phase::Merge);
            }
            v.extend([Phase::Emit, Phase::Sim, Phase::Check]);
            v
        } else {
            vec![Phase::Plan, Phase::Search, Phase::Emit, Phase::Sim, Phase::Check]
        })
    }

    /// Hashes of what [phase] reads, as they are now (none for an input not there yet).
    pub fn inputs(&self, phase: Phase) -> Result<IndexMap<String, Option<String>>> {
        let job: Value = serde_json::from_str(&self.job_text()?)?;
        let tuning = hash_file(&self.root.join("tuning.json"));
        let file = |p: Phase, f: &str| hash_file(&self.dir(p).join(f));
        // What it reads of the job first ([job_inputs]), then the files.
        let mut m: IndexMap<String, Option<String>> =
            job_inputs(phase, &job).into_iter().map(|(k, v)| (k, Some(v))).collect();
        match phase {
            Phase::Plan => {
                m.insert("tuning".into(), tuning);
            }
            Phase::Split => {
                m.insert("plan".into(), file(Phase::Plan, "plan.json"));
                m.insert("tuning".into(), tuning);
            }
            Phase::Blocks => {
                m.insert("split".into(), file(Phase::Split, "split.json"));
                m.insert("tuning".into(), tuning);
            }
            Phase::Search => {
                m.insert("plan".into(), file(Phase::Plan, "plan.json"));
                m.insert("tuning".into(), tuning);
            }
            Phase::Reshape => {
                m.insert("split".into(), file(Phase::Split, "split.json"));
                m.insert("blocks".into(), self.blocks_hash());
            }
            Phase::Stitch => {
                m.insert("split".into(), file(Phase::Split, "split.json"));
                m.insert("blocks".into(), self.blocks_hash());
                // Reshaped layouts, once there are some (the stitch does not wait for them).
                if let Some(h) = self.reshape_hash() {
                    m.insert("reshape".into(), Some(h));
                }
            }
            Phase::Merge => {
                m.insert("stitch".into(), file(Phase::Stitch, "best.json"));
                m.insert("blocks".into(), self.blocks_hash());
                if let Some(h) = self.reshape_hash() {
                    m.insert("reshape".into(), Some(h));
                }
            }
            Phase::Emit => {
                if self.blocks_run()? {
                    m.insert("stitch".into(), file(Phase::Stitch, "result/layout.json"));
                    // A merged factory, once there is one: emit takes the smaller valid one.
                    if let Some(h) = file(Phase::Merge, "result/layout.json") {
                        m.insert("merge".into(), Some(h));
                    }
                } else {
                    m.insert("search".into(), file(Phase::Search, "result/layout.json"));
                }
            }
            Phase::Sim | Phase::Check => {
                m.insert("emit".into(), file(Phase::Emit, "best_output_string.txt"));
            }
        }
        Ok(m)
    }

    /// The phases a change of the job must leave alone: done or stopped (and not stale), or running. What they made
    /// stands, and later phases build on it.
    pub fn settled(&self) -> Result<Vec<Phase>> {
        Ok(self
            .states()?
            .into_iter()
            .filter(|s| matches!(s.state.as_str(), "done" | "stopped" | "running"))
            .map(|s| s.phase)
            .collect())
    }

    /// For each of [paths] (dotted, in the job: "search.time_budget_s", "power"), the first settled phase that reads
    /// it ([settled], [job_inputs]); none: it can change now without touching what they made.
    pub fn locks(&self, paths: &[String]) -> Result<IndexMap<String, Option<Phase>>> {
        let job: Value = serde_json::from_str(&self.job_text()?)?;
        let settled = self.settled()?;
        let now: Vec<IndexMap<String, String>> = settled.iter().map(|&p| job_inputs(p, &job)).collect();
        Ok(paths
            .iter()
            .map(|path| {
                let mut probe = job.clone();
                set_path(&mut probe, path, Value::String("\u{1}probe".into()));
                let by = settled.iter().zip(&now).find(|(p, h)| job_inputs(**p, &probe) != **h).map(|(p, _)| *p);
                (path.clone(), by)
            })
            .collect())
    }

    /// Replaces the job with [text] (checked first), unless that changes what a settled phase read: then an error
    /// naming each such phase and what of it changed. The settled phases' manifests take their inputs as hashed now
    /// (a manifest written before [job_inputs] read its phase's settings more coarsely, [legacy_job_inputs]). A changed
    /// tuning section rewrites tuning.json (only before the plan: the plan reads it). Returns the settings changed.
    pub fn edit_job(&self, text: &str) -> Result<Vec<String>> {
        let config = RunConfiguration::parse(text).context("the job")?;
        let old: Value = serde_json::from_str(&self.job_text()?)?;
        let new: Value = serde_json::from_str(text)?;
        let settled = self.settled()?;
        let mut refused = vec![];
        for &p in &settled {
            let (a, b) = (job_inputs(p, &old), job_inputs(p, &new));
            if a != b {
                refused.push(format!("{p} ({})", read_by(p, &old, &new).join(", ")));
            }
        }
        if !refused.is_empty() {
            bail!(
                "these settings were read by phases that ran: {}; start a new run to change them",
                refused.join("; ")
            );
        }
        for &p in &settled {
            if let Some(mut m) = self.manifest(p) {
                for (k, v) in job_inputs(p, &old) {
                    m.inputs.insert(k, v);
                }
                self.write_manifest(&m)?;
            }
        }
        std::fs::write(self.root.join("job.json"), text)?;
        if old.get("tuning").map(canon) != new.get("tuning").map(canon) {
            let tuning =
                Tuning::defaults().with_overrides(config.tuning.as_ref()).context("the job's tuning section")?;
            std::fs::write(self.root.join("tuning.json"), tuning.to_json())?;
        }
        Ok(changed_paths(&old, &new))
    }

    /// One hash over every block's saved layouts (none: no block has one yet).
    fn blocks_hash(&self) -> Option<String> {
        let d = self.dir(Phase::Blocks);
        let mut all = vec![];
        for b in 1.. {
            let Ok(bytes) = std::fs::read(d.join(format!("block_{b}.json"))) else { break };
            all.extend(sha256_hex(&bytes).into_bytes());
        }
        (!all.is_empty()).then(|| sha256_hex(&all))
    }

    /// One hash over the reshaped layouts (reshape/block_<n>.json; none: there are none).
    pub fn reshape_hash(&self) -> Option<String> {
        let d = self.dir(Phase::Reshape);
        let mut names: Vec<String> = std::fs::read_dir(&d)
            .ok()?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("block_") && n.ends_with(".json"))
            .collect();
        names.sort();
        let mut all = vec![];
        for n in &names {
            let bytes = std::fs::read(d.join(n)).ok()?;
            all.extend(n.as_bytes());
            all.extend(sha256_hex(&bytes).into_bytes());
        }
        (!all.is_empty()).then(|| sha256_hex(&all))
    }

    /// Every phase of the run and where it stands.
    pub fn states(&self) -> Result<Vec<PhaseState>> {
        let phases = self.phases()?;
        let job: Value = serde_json::from_str(&self.job_text()?)?;
        let mut out: Vec<PhaseState> = vec![];
        for (i, &p) in phases.iter().enumerate() {
            let m = self.manifest(p);
            let now = self.inputs(p)?;
            let changed: Vec<String> = match &m {
                Some(m) => {
                    let legacy = legacy_job_inputs(p, &job);
                    now.iter()
                        .filter(|(k, v)| match m.inputs.get(*k) {
                            Some(h) => Some(h) != v.as_ref() && legacy.get(*k) != Some(h),
                            // (Read since: not by a phase that ran before.)
                            None => !OPTIONAL_INPUTS.contains(&k.as_str()),
                        })
                        .map(|(k, _)| k.clone())
                        .collect()
                }
                None => vec![],
            };
            let inputs_there = now.values().all(|v| v.is_some());
            let earlier_running = out.iter().any(|s| s.state == "running" && i > 0);
            // The game check needs the game (FACTORIO names its binary); one that ran keeps its state.
            let no_game = p == Phase::Check && m.is_none() && !fo_check::GameEnv::from_env().binary.is_file();
            let state = if no_game {
                "unavailable".to_string()
            } else if self.running(p).is_some() {
                "running".to_string()
            } else if let Some(m) = &m {
                if m.state == "done" && !changed.is_empty() {
                    "stale".to_string()
                } else {
                    m.state.clone()
                }
            } else if inputs_there && !(earlier_running && p != Phase::Stitch) {
                "ready".to_string()
            } else {
                "waiting".to_string()
            };
            out.push(PhaseState {
                phase: p,
                state,
                summary: match &m {
                    Some(m) => m.summary.clone(),
                    None if no_game => "no game here (FACTORIO names the game's binary)".into(),
                    None => String::new(),
                },
                changed,
                manifest: m,
            });
        }
        Ok(out)
    }

    /// The inputs of [phase] as hashes for its manifest; an input missing is an error naming the phase it comes from.
    pub fn require_inputs(&self, phase: Phase) -> Result<IndexMap<String, String>> {
        self.inputs(phase)?
            .into_iter()
            .map(|(k, v)| {
                v.map(|h| (k.clone(), h))
                    .ok_or_else(|| anyhow!("{phase} needs its input \"{k}\": run the phase that makes it first"))
            })
            .collect()
    }
}

/// The hash of game data file [name] (built in, or a path): remembered per file size and time, so listing runs does
/// not read Pyanodon's data again and again.
pub fn data_hash(name: &str) -> Option<String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    /// Per file: its size and time when hashed, and the hash.
    type Seen = (u64, Option<std::time::SystemTime>, String);
    static CACHE: OnceLock<Mutex<HashMap<String, Seen>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let meta = std::fs::metadata(name).ok();
    let key = (meta.as_ref().map_or(0, |m| m.len()), meta.as_ref().and_then(|m| m.modified().ok()));
    if let Some((len, t, h)) = cache.lock().unwrap().get(name) {
        if (*len, *t) == key {
            return Some(h.clone());
        }
    }
    let text = fo_core::data::loader::read_resource_or_file(name).ok()?;
    let h = sha256_hex(text.as_bytes());
    cache.lock().unwrap().insert(name.to_string(), (key.0, key.1, h.clone()));
    Some(h)
}

/// Settings that only say how long or how hard a phase works (time budgets, threads, how the block search spreads its
/// turns), and the checks after emit: no phase's inputs hash them ([job_inputs]), so they can change at any time.
pub const EFFORT: [&str; 17] = [
    "search.time_budget_s",
    "search.threads",
    "search.seeds_per_size",
    "search.verbose",
    "search.stop_after",
    "blocks.lanes",
    "blocks.park_after",
    "blocks.restitch_share",
    "blocks.refine_s",
    "blocks.compact_s",
    "blocks.shape_variant_s",
    "blocks.block_time_share",
    "blocks.template_share",
    "blocks.floorplan_tries",
    "blocks.repack_share",
    "blocks.merge_share",
    "checks",
];

/// Settings every phase that lays machines out follows (the searches, the reshape, the stitch, the merge); the plan
/// reads none of them.
pub const RULES: [&str; 10] = [
    "engine",
    "score",
    "power",
    "fluids",
    "tricks",
    "weave_tier",
    "lane_sharing",
    "test_mode",
    "forbidden_tiles",
    "forbidden_places",
];

/// The blocks settings only the stitch and the merge read (the split reads the rest that is not [EFFORT]).
const STITCHING: [&str; 6] = [
    "blocks.stitch",
    "blocks.compact",
    "blocks.wire_blocks",
    "blocks.repack",
    "blocks.merge",
    "blocks.merge_max_machines",
];

/// Inputs a phase's manifest may lack (they are read since its manifests were first written): not a change.
const OPTIONAL_INPUTS: [&str; 2] = ["rules", "stitching"];

/// The hash of settings: of [canon]'s form, so the same settings hash the same however the job is written.
fn hash_json(v: &Value) -> String {
    raw_hash_json(&canon(v))
}

/// The hash of [v] as it is written ([legacy_job_inputs]: key order and number form count).
fn raw_hash_json(v: &Value) -> String {
    sha256_hex(serde_json::to_string(v).unwrap_or_default().as_bytes())
}

/// [v] as settings mean it: the keys of each object in order, a whole number one way ("1.0" as "1"), and no null
/// settings (a null setting is its default, as one left out). A job the browser's form wrote back (other key order,
/// "1" for "1.0") is the same job; so is one with a key taken out and put back (serde_json's `remove` moves the last
/// key into its place).
fn canon(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().filter(|k| !o[*k].is_null()).collect();
            keys.sort();
            Value::Object(keys.into_iter().map(|k| (k.clone(), canon(&o[k]))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(canon).collect()),
        Value::Number(n) => match n.as_f64() {
            // (Below 2^53: every such float is a whole number exactly.)
            Some(x) if n.is_f64() && x.fract() == 0.0 && x.abs() < 9.0e15 => Value::from(x as i64),
            _ => v.clone(),
        },
        _ => v.clone(),
    }
}

/// [job] with [paths] (dotted) left out.
fn without(job: &Value, paths: &[&str]) -> Value {
    fn remove(v: &mut Value, ks: &[&str]) {
        match ks {
            [last] => {
                if let Some(o) = v.as_object_mut() {
                    o.remove(*last);
                }
            }
            [k, rest @ ..] => {
                if let Some(next) = v.get_mut(*k) {
                    remove(next, rest);
                }
            }
            [] => {}
        }
    }
    let mut v = job.clone();
    for p in paths {
        remove(&mut v, &p.split('.').collect::<Vec<_>>());
    }
    v
}

/// [job]'s values at [paths] (dotted; null where not set), in order.
fn picked(job: &Value, paths: &[&str]) -> Value {
    Value::Array(
        paths.iter().map(|p| p.split('.').try_fold(job, |v, k| v.get(k)).cloned().unwrap_or(Value::Null)).collect(),
    )
}

/// Sets [path] (dotted) in [job] to [value], making the objects on the way.
fn set_path(job: &mut Value, path: &str, value: Value) {
    let ks: Vec<&str> = path.split('.').collect();
    let mut cur = job;
    for k in &ks[..ks.len() - 1] {
        if !cur.get(*k).is_some_and(|v| v.is_object()) {
            if let Some(o) = cur.as_object_mut() {
                o.insert(k.to_string(), Value::Object(Default::default()));
            }
        }
        match cur.get_mut(*k) {
            Some(next) => cur = next,
            None => return,
        }
    }
    if let Some(o) = cur.as_object_mut() {
        o.insert(ks[ks.len() - 1].to_string(), value);
    }
}

/// What [phase] reads of the job, as hashes: the plan everything but the search, the blocks, the checks, the box and
/// the [RULES]; the split the blocks settings but [EFFORT] and [STITCHING], with the seed and the box's aspect; the
/// searches the box and the [RULES]; the stitch and the merge the [RULES] and [STITCHING]. Each phase's file inputs
/// come on top ([RunDir::inputs]).
pub fn job_inputs(phase: Phase, job: &Value) -> IndexMap<String, String> {
    let mut m = IndexMap::new();
    let rules = || hash_json(&picked(job, &RULES));
    match phase {
        Phase::Plan => {
            let mut skip = vec!["search", "blocks", "checks", "box"];
            skip.extend(RULES);
            m.insert("job".into(), hash_json(&without(job, &skip)));
            let data = job.get("data").and_then(|d| d.as_str()).unwrap_or("recipes.json");
            m.insert(format!("data {data}"), data_hash(data).unwrap_or_else(|| "none".into()));
        }
        Phase::Split => {
            let mut skip: Vec<&str> = EFFORT.to_vec();
            skip.extend(STITCHING);
            let blocks = without(job, &skip).get("blocks").cloned().unwrap_or(Value::Null);
            let rest = picked(job, &["reserved", "search.seed", "box.aspect"]);
            m.insert("job".into(), hash_json(&Value::Array(vec![blocks, rest])));
        }
        Phase::Search => {
            m.insert("job".into(), hash_json(&job.get("box").cloned().unwrap_or(Value::Null)));
            m.insert("rules".into(), rules());
        }
        Phase::Blocks | Phase::Reshape => {
            m.insert("rules".into(), rules());
        }
        Phase::Stitch | Phase::Merge => {
            m.insert("rules".into(), rules());
            m.insert("stitching".into(), hash_json(&picked(job, &STITCHING)));
        }
        Phase::Emit | Phase::Sim | Phase::Check => {}
    }
    m
}

/// How [job_inputs] hashed the job before it told settings apart (a manifest of then holds these).
fn legacy_job_inputs(phase: Phase, job: &Value) -> IndexMap<String, String> {
    let section = |keys: &[&str]| -> String {
        let picked: serde_json::Map<String, Value> =
            keys.iter().filter_map(|k| job.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
        sha256_hex(serde_json::to_string(&picked).unwrap_or_default().as_bytes())
    };
    let mut m = IndexMap::new();
    match phase {
        Phase::Plan => {
            m.insert("job".into(), raw_hash_json(&without(job, &["search", "blocks"])));
        }
        Phase::Split => {
            let seed = job.get("search").and_then(|s| s.get("seed")).cloned().unwrap_or(Value::Null);
            let aspect = job.get("box").and_then(|s| s.get("aspect")).cloned().unwrap_or(Value::Null);
            m.insert(
                "job".into(),
                sha256_hex(format!("{}|{seed}|{aspect}", section(&["blocks", "reserved"])).as_bytes()),
            );
        }
        Phase::Search => {
            m.insert("job".into(), section(&["search", "box"]));
        }
        _ => {}
    }
    m
}

/// The settings (dotted, two levels deep) that differ between [a] and [b] and that [phase] reads.
fn read_by(phase: Phase, a: &Value, b: &Value) -> Vec<String> {
    let base = job_inputs(phase, a);
    changed_paths(a, b)
        .into_iter()
        .filter(|p| {
            let mut probe = a.clone();
            set_path(&mut probe, p, p.split('.').try_fold(b, |v, k| v.get(k)).cloned().unwrap_or(Value::Null));
            job_inputs(phase, &probe) != base
        })
        .collect()
}

/// The settings (dotted, two levels deep: "search.threads", "targets") that differ between two jobs.
fn changed_paths(a: &Value, b: &Value) -> Vec<String> {
    let (a, b) = (&canon(a), &canon(b));
    let empty = serde_json::Map::new();
    let (oa, ob) = (a.as_object().unwrap_or(&empty), b.as_object().unwrap_or(&empty));
    let mut keys: Vec<&String> = oa.keys().chain(ob.keys()).collect();
    keys.sort();
    keys.dedup();
    let mut out = vec![];
    for k in keys {
        let (x, y) = (oa.get(k), ob.get(k));
        if x == y {
            continue;
        }
        match (x.and_then(|v| v.as_object()), y.and_then(|v| v.as_object())) {
            (Some(xo), Some(yo)) => {
                let mut sub: Vec<&String> = xo.keys().chain(yo.keys()).collect();
                sub.sort();
                sub.dedup();
                out.extend(sub.into_iter().filter(|s| xo.get(*s) != yo.get(*s)).map(|s| format!("{k}.{s}")));
            }
            _ => out.push(k.clone()),
        }
    }
    out
}

/// The number of machines in a plan.json, read without parsing the whole plan.
fn plan_machines(p: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(p).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("machines").and_then(|m| m.as_array()).map(|a| a.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_is_alive_until_it_ends_and_a_later_one_is_not_taken_for_it() {
        assert_eq!(parse_etime("00:07"), Some(7.0));
        assert_eq!(parse_etime("01:02:03"), Some(3723.0));
        assert_eq!(parse_etime("2-01:00:00"), Some(2.0 * 86400.0 + 3600.0));
        assert_eq!(parse_etime(""), None);
        let me = std::process::id();
        assert!(alive(me));
        assert!(alive_since(me, crate::events::now_s()));
        // Claimed an hour ago: this test's process started since, so it would be another process with the number.
        assert!(!alive_since(me, crate::events::now_s() - 3600.0));
        let mut c = std::process::Command::new("true").spawn().unwrap();
        let pid = c.id();
        assert!(alive_by_signal(pid));
        c.wait().unwrap();
        assert!(!alive(pid));
        assert!(!alive_by_signal(pid));
        // A run folder whose phase process is gone: not running, and the phase can be claimed again.
        let run = run_with(job());
        std::fs::create_dir_all(run.dir(Phase::Plan)).unwrap();
        std::fs::write(run.dir(Phase::Plan).join("running.json"), format!("{{\"pid\":{pid},\"started\":1.0}}"))
            .unwrap();
        assert!(run.running(Phase::Plan).is_none());
        run.claim(Phase::Plan).unwrap();
        assert_eq!(run.running(Phase::Plan).map(|r| r.pid), Some(me));
        run.release(Phase::Plan);
    }

    fn run_with(job: Value) -> RunDir {
        // (A folder of its own for each test: [gone] removes it while the others run.)
        let test = std::thread::current().name().unwrap_or("t").replace(':', "_");
        let parent = std::env::temp_dir().join(format!("fo_rundir_{}_{test}", std::process::id()));
        let name = format!("r{test}");
        RunDir::create(&parent, &name, &serde_json::to_string_pretty(&job).unwrap(), None).unwrap()
    }

    /// [phase] done, its file outputs [files] written first.
    fn done(run: &RunDir, phase: Phase, files: &[(&str, &str)]) {
        for (f, text) in files {
            let p = run.dir(phase).join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let inputs = run.require_inputs(phase).unwrap();
        run.write_manifest(&Manifest {
            phase,
            state: "done".into(),
            started: 0.0,
            finished: 1.0,
            inputs,
            summary: "".into(),
        })
        .unwrap();
    }

    /// The run's folder (and the temporary one around it) gone, at a test's end.
    fn gone(run: RunDir) {
        let _ = std::fs::remove_dir_all(run.root.parent().unwrap());
    }

    fn state(run: &RunDir, phase: Phase) -> String {
        run.states().unwrap().into_iter().find(|s| s.phase == phase).unwrap().state
    }

    fn job() -> Value {
        serde_json::json!({
            "targets": [{ "name": "automation-science-pack", "amount": 1 }],
            "search": { "time_budget_s": 60, "threads": 2 },
            "blocks": { "max_machines": 4 },
        })
    }

    #[test]
    fn what_only_later_phases_read_can_change_after_the_plan() {
        let run = run_with(job());
        done(&run, Phase::Plan, &[("plan.json", r#"{"machines": [1, 2, 3, 4, 5, 6]}"#)]);
        let paths: Vec<String> =
            ["targets", "search.time_budget_s", "power", "box.aspect", "checks.level", "blocks.max_machines"]
                .map(String::from)
                .to_vec();
        let locks = run.locks(&paths).unwrap();
        assert_eq!(locks["targets"], Some(Phase::Plan));
        for p in &paths[1..] {
            assert_eq!(locks[p], None, "{p}");
        }
        let mut j = job();
        j["search"]["time_budget_s"] = serde_json::json!(600);
        j["power"] = serde_json::json!({ "mode": "lattice" });
        j["blocks"]["refine_s"] = serde_json::json!(30);
        let changed = run.edit_job(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!(changed, ["blocks.refine_s", "power", "search.time_budget_s"]);
        assert_eq!(state(&run, Phase::Plan), "done");
        // What the plan read: refused, the job as it was.
        j["targets"][0]["amount"] = serde_json::json!(2);
        let e = run.edit_job(&serde_json::to_string(&j).unwrap()).unwrap_err().to_string();
        assert!(e.contains("plan (targets)"), "{e}");
        assert_eq!(run.config().unwrap().targets[0].amount, 1.0);
        gone(run);
    }

    #[test]
    fn the_split_locks_its_blocks_settings_but_effort_and_the_stitch() {
        let run = run_with(job());
        done(&run, Phase::Plan, &[("plan.json", r#"{"machines": [1, 2, 3, 4, 5, 6]}"#)]);
        done(&run, Phase::Split, &[("split.json", "{}")]);
        let paths: Vec<String> = ["blocks.max_machines", "search.seed", "blocks.refine_s", "blocks.stitch", "power"]
            .map(String::from)
            .to_vec();
        let locks = run.locks(&paths).unwrap();
        assert_eq!(locks["blocks.max_machines"], Some(Phase::Split));
        assert_eq!(locks["search.seed"], Some(Phase::Split));
        assert_eq!(locks["blocks.refine_s"], None);
        assert_eq!(locks["blocks.stitch"], None);
        assert_eq!(locks["power"], None);
        // Once the blocks ran, their rules too.
        std::fs::write(run.dir(Phase::Blocks).join("block_1.json"), "{}").ok();
        done(&run, Phase::Blocks, &[]);
        assert_eq!(run.locks(&paths).unwrap()["power"], Some(Phase::Blocks));
        gone(run);
    }

    #[test]
    fn a_manifest_hashed_the_old_way_stays_done_and_takes_the_new_way_on_an_edit() {
        let run = run_with(job());
        done(&run, Phase::Plan, &[("plan.json", "{}")]);
        let job0: Value = serde_json::from_str(&run.job_text().unwrap()).unwrap();
        let mut m = run.manifest(Phase::Plan).unwrap();
        m.inputs.insert("job".into(), legacy_job_inputs(Phase::Plan, &job0)["job"].clone());
        run.write_manifest(&m).unwrap();
        assert_eq!(state(&run, Phase::Plan), "done");
        let mut j = job0.clone();
        j["search"]["threads"] = serde_json::json!(8);
        run.edit_job(&serde_json::to_string(&j).unwrap()).unwrap();
        assert_eq!(state(&run, Phase::Plan), "done");
        assert_eq!(run.manifest(Phase::Plan).unwrap().inputs["job"], job_inputs(Phase::Plan, &j)["job"]);
        gone(run);
    }

    #[test]
    fn the_flow_model_is_ready_once_the_blueprint_is_there() {
        let run = run_with(job());
        assert_eq!(state(&run, Phase::Sim), "waiting");
        std::fs::create_dir_all(run.dir(Phase::Emit)).unwrap();
        std::fs::write(run.dir(Phase::Emit).join("best_output_string.txt"), "0eN...").unwrap();
        assert_eq!(state(&run, Phase::Sim), "ready");
        // (The game check too, where a game is installed.)
        let check = state(&run, Phase::Check);
        let game = fo_check::GameEnv::from_env().binary.is_file();
        assert_eq!(check, if game { "ready" } else { "unavailable" });
        gone(run);
    }

    #[test]
    fn the_job_as_the_browser_writes_it_back_is_the_same_job() {
        // As fo writes a job: "1.0", a null setting, sections after the search (which the plan's hash leaves out).
        let job = serde_json::json!({
            "targets": [{ "name": "automation-science-pack", "amount": 1.0 }],
            "search": { "time_budget_s": 60.0, "threads": 2, "seed": 7 },
            "raw_resources": null,
            "blocks": { "max_machines": 4, "link_cost": 1.0 },
            "box": { "aspect": 1.0 },
            "lane_sharing": false,
        });
        let run = run_with(job);
        done(&run, Phase::Plan, &[("plan.json", r#"{"machines": [1, 2, 3, 4, 5, 6]}"#)]);
        done(&run, Phase::Split, &[("split.json", "{}")]);
        // Settings no phase that ran reads: free, whatever comes before or after them in the job.
        let paths: Vec<String> =
            ["checks", "checks.level", "search.time_budget_s", "blocks.refine_s"].map(String::from).to_vec();
        for (p, by) in run.locks(&paths).unwrap() {
            assert_eq!(by, None, "{p}");
        }
        // Written back by the form: keys in another order, "1" for "1.0", the null gone; with the time budget and the
        // checks changed.
        let back = r#"{"lane_sharing": false, "box": {"aspect": 1}, "checks": {"level": "L1"},
            "blocks": {"link_cost": 1, "max_machines": 4}, "search": {"seed": 7, "threads": 2, "time_budget_s": 600},
            "targets": [{"amount": 1, "name": "automation-science-pack"}]}"#;
        assert_eq!(run.edit_job(back).unwrap(), ["checks", "search.time_budget_s"]);
        assert_eq!((state(&run, Phase::Plan), state(&run, Phase::Split)), ("done".into(), "done".into()));
        // What the split read is still locked, however it is written.
        let e = run.edit_job(&back.replace(r#""aspect": 1"#, r#""aspect": 1.5"#)).unwrap_err().to_string();
        assert!(e.contains("split (box.aspect)"), "{e}");
        gone(run);
    }
}
