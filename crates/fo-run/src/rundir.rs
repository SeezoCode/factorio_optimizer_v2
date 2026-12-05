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

/// Whether process [pid] is alive (Linux: /proc; elsewhere it is taken to be).
pub fn alive(pid: u32) -> bool {
    if cfg!(target_os = "linux") {
        Path::new("/proc").join(pid.to_string()).exists()
    } else {
        true
    }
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

    /// The process running [phase], if one is alive.
    pub fn running(&self, phase: Phase) -> Option<Running> {
        let text = std::fs::read_to_string(self.dir(phase).join("running.json")).ok()?;
        let r: Running = serde_json::from_str(&text).ok()?;
        alive(r.pid).then_some(r)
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
        let config = self.config()?;
        let job: Value = serde_json::from_str(&self.job_text()?)?;
        let section = |keys: &[&str]| -> String {
            let picked: serde_json::Map<String, Value> =
                keys.iter().filter_map(|k| job.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
            sha256_hex(serde_json::to_string(&picked).unwrap().as_bytes())
        };
        let tuning = hash_file(&self.root.join("tuning.json"));
        let mut m: IndexMap<String, Option<String>> = IndexMap::new();
        match phase {
            Phase::Plan => {
                // The job but its search and blocks sections (what planning reads), the tuning, the game data.
                let mut planning = job.clone();
                if let Some(o) = planning.as_object_mut() {
                    o.remove("search");
                    o.remove("blocks");
                }
                m.insert("job".into(), Some(sha256_hex(serde_json::to_string(&planning)?.as_bytes())));
                m.insert("tuning".into(), tuning);
                let data = config.data.clone().unwrap_or_else(|| "recipes.json".into());
                m.insert(format!("data {data}"), data_hash(&data));
            }
            Phase::Split => {
                m.insert("plan".into(), hash_file(&self.dir(Phase::Plan).join("plan.json")));
                // The split reads the blocks section, the seed, the box's aspect and the reserved areas.
                let seed = job.get("search").and_then(|s| s.get("seed")).cloned().unwrap_or(Value::Null);
                let aspect = job.get("box").and_then(|s| s.get("aspect")).cloned().unwrap_or(Value::Null);
                m.insert(
                    "job".into(),
                    Some(sha256_hex(format!("{}|{seed}|{aspect}", section(&["blocks", "reserved"])).as_bytes())),
                );
                m.insert("tuning".into(), tuning);
            }
            Phase::Blocks => {
                m.insert("split".into(), hash_file(&self.dir(Phase::Split).join("split.json")));
                m.insert("tuning".into(), tuning);
            }
            Phase::Search => {
                m.insert("plan".into(), hash_file(&self.dir(Phase::Plan).join("plan.json")));
                m.insert("job".into(), Some(section(&["search", "box"])));
                m.insert("tuning".into(), tuning);
            }
            Phase::Reshape => {
                m.insert("split".into(), hash_file(&self.dir(Phase::Split).join("split.json")));
                m.insert("blocks".into(), self.blocks_hash());
            }
            Phase::Stitch => {
                m.insert("split".into(), hash_file(&self.dir(Phase::Split).join("split.json")));
                m.insert("blocks".into(), self.blocks_hash());
                // Reshaped layouts, once there are some (the stitch does not wait for them).
                if let Some(h) = self.reshape_hash() {
                    m.insert("reshape".into(), Some(h));
                }
            }
            Phase::Merge => {
                m.insert("stitch".into(), hash_file(&self.dir(Phase::Stitch).join("best.json")));
                m.insert("blocks".into(), self.blocks_hash());
                if let Some(h) = self.reshape_hash() {
                    m.insert("reshape".into(), Some(h));
                }
            }
            Phase::Emit => {
                if self.blocks_run()? {
                    m.insert("stitch".into(), hash_file(&self.dir(Phase::Stitch).join("result/layout.json")));
                    // A merged factory, once there is one: emit takes the smaller valid one.
                    if let Some(h) = hash_file(&self.dir(Phase::Merge).join("result/layout.json")) {
                        m.insert("merge".into(), Some(h));
                    }
                } else {
                    m.insert("search".into(), hash_file(&self.dir(Phase::Search).join("result/layout.json")));
                }
            }
            Phase::Sim | Phase::Check => {
                m.insert("emit".into(), hash_file(&self.dir(Phase::Emit).join("best_output_string.txt")));
            }
        }
        Ok(m)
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
        let mut out: Vec<PhaseState> = vec![];
        for (i, &p) in phases.iter().enumerate() {
            let m = self.manifest(p);
            let now = self.inputs(p)?;
            let changed: Vec<String> = match &m {
                Some(m) => now
                    .iter()
                    .filter(|(k, v)| m.inputs.get(*k).map(|h| Some(h) != v.as_ref()).unwrap_or(true))
                    .map(|(k, _)| k.clone())
                    .collect(),
                None => vec![],
            };
            let inputs_there = now.values().all(|v| v.is_some());
            let earlier_running = out.iter().any(|s| s.state == "running" && i > 0);
            let state = if matches!(p, Phase::Sim | Phase::Check) && m.is_none() {
                // (Their port is next: docs/RUST_PORT.md.)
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
                summary: m.as_ref().map_or_else(String::new, |m| m.summary.clone()),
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

/// The number of machines in a plan.json, read without parsing the whole plan.
fn plan_machines(p: &Path) -> Option<usize> {
    let text = std::fs::read_to_string(p).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("machines").and_then(|m| m.as_array()).map(|a| a.len())
}
