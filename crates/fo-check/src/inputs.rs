//! Port of tools/factorio-verify/verify.py load_inputs, built_plan_path and find_file: what a check reads (the test
//! copy's blueprint string, the job, ports.json, the plan the factory was built from), as data, and where the game and
//! the repository's mod folders are.
//!
//! Two run folder layouts are read:
//!
//! ```text
//! the Kotlin version's out folder      the Rust run folder (crates/fo-run rundir.rs)
//!   resume/job.json                      job.json
//!   ports.json                           emit/ports.json
//!   plan_rebalanced.json or plan.json    split/plan_rebalanced.json or plan/plan.json
//!   test_output_string.txt               emit/test_output_string.txt
//!   (the check writes here)              check/ (the check writes here)
//! ```

use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Where the game is, where its user folder with the mods is, and the repository (for the check's own mod and the
/// mods it installs beside it: mods/factorio-optimizer-verify, mods/factory-flow, mods/flow-combinator; and data
/// files a job names by a relative path).
#[derive(Clone, Debug)]
pub struct GameEnv {
    /// The game binary (FACTORIO).
    pub binary: PathBuf,
    /// The game's user data folder, whose mods/ holds the installed mods (FACTORIO_USER_DIR).
    pub user_dir: PathBuf,
    /// The repository root.
    pub repo: PathBuf,
}

impl GameEnv {
    /// From the environment as export.py and go.sh read it: FACTORIO and FACTORIO_USER_DIR (else the cloud
    /// container's /opt/factorio/bin/x64/factorio and /opt/factorio-user, docs/CLOUD_SETUP.md; on macOS Steam's
    /// folders, export.py's defaults), FO_REPO (else the repository this program was built from).
    pub fn from_env() -> GameEnv {
        let home = std::env::var("HOME").unwrap_or_default();
        let mac = cfg!(target_os = "macos");
        let binary = std::env::var("FACTORIO").map(PathBuf::from).unwrap_or_else(|_| {
            if mac {
                PathBuf::from(&home).join(
                    "Library/Application Support/Steam/steamapps/common/Factorio/factorio.app/Contents/MacOS/factorio",
                )
            } else {
                PathBuf::from("/opt/factorio/bin/x64/factorio")
            }
        });
        let user_dir = std::env::var("FACTORIO_USER_DIR").map(PathBuf::from).unwrap_or_else(|_| {
            if mac {
                PathBuf::from(&home).join("Library/Application Support/factorio")
            } else {
                PathBuf::from("/opt/factorio-user")
            }
        });
        let repo = std::env::var("FO_REPO").map(PathBuf::from).unwrap_or_else(|_| default_repo());
        GameEnv { binary, user_dir, repo }
    }
}

/// The repository this crate was built in.
pub fn default_repo() -> PathBuf {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    p.canonicalize().unwrap_or(p)
}

/// What a check reads, as data.
#[derive(Clone, Debug, Default)]
pub struct CheckInputs {
    /// The blueprint string to build (the run's test copy).
    pub blueprint: String,
    /// The job (verify.py: resume/job.json), if there is one.
    pub job: Option<Value>,
    /// ports.json (the planned rates of the ports), if there is one.
    pub ports: Option<Value>,
    /// The plan the factory was built from (built_plan_path: the blocks' rebalanced plan when the run wrote one, else
    /// plan.json), if there is one.
    pub plan: Option<Value>,
    /// Where the check writes its report, checkpoints and the flow model (verify.py's out folder; a Rust run folder's
    /// check/). None for a bare blueprint.
    pub out: Option<PathBuf>,
}

fn read_json(p: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(p).with_context(|| format!("{}", p.display()))?;
    serde_json::from_str(&text).with_context(|| format!("{}", p.display()))
}

/// The plan a factory was built from in folder [dir]: plan_rebalanced.json when there is one (a block that got more
/// machines of a recipe runs each of them slower: copper plate 0.30 crafts/s a machine where plan.json has 0.37, so
/// quotas and caps counted from plan.json were that much too loose), else plan.json.
pub fn built_plan_path(dir: &Path) -> PathBuf {
    for name in ["plan_rebalanced.json", "plan.json"] {
        let p = dir.join(name);
        if p.exists() {
            return p;
        }
    }
    dir.join("plan.json")
}

/// Is [dir] a Rust run folder (job.json at its root)?
pub fn is_rust_run(dir: &Path) -> bool {
    dir.join("job.json").is_file() && !dir.join("test_output_string.txt").exists()
}

/// The files of a run folder in either layout: (test copy, job, ports, built plan, out folder).
pub fn run_files(dir: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    if is_rust_run(dir) {
        let split = dir.join("split/plan_rebalanced.json");
        let plan = if split.exists() { split } else { dir.join("plan/plan.json") };
        (
            dir.join("emit/test_output_string.txt"),
            dir.join("job.json"),
            dir.join("emit/ports.json"),
            plan,
            dir.join("check"),
        )
    } else {
        (
            dir.join("test_output_string.txt"),
            dir.join("resume/job.json"),
            dir.join("ports.json"),
            built_plan_path(dir),
            dir.to_path_buf(),
        )
    }
}

impl CheckInputs {
    /// verify.py load_inputs: [target] is a run folder (either layout) or a file with a blueprint string; [job] and
    /// [ports] files given apart win over the run folder's.
    pub fn load(target: &Path, job: Option<&Path>, ports: Option<&Path>) -> Result<CheckInputs> {
        let (bp_file, job_file, ports_file, plan_file, out) = if target.is_dir() {
            let (bp, j, p, plan, out) = run_files(target);
            if !bp.exists() {
                bail!(
                    "{} is missing: verify needs the test copy a run writes (not written in test mode)",
                    bp.display()
                );
            }
            (bp, Some(j), Some(p), Some(plan), Some(out))
        } else {
            (target.to_path_buf(), None, None, None, None)
        };
        let blueprint =
            std::fs::read_to_string(&bp_file).with_context(|| format!("{}", bp_file.display()))?.trim().to_string();
        let job_file = job.map(Path::to_path_buf).or(job_file);
        let ports_file = ports.map(Path::to_path_buf).or(ports_file);
        let opt = |p: Option<PathBuf>| -> Result<Option<Value>> {
            match p {
                Some(p) if p.exists() => Ok(Some(read_json(&p)?)),
                _ => Ok(None),
            }
        };
        Ok(CheckInputs { blueprint, job: opt(job_file)?, ports: opt(ports_file)?, plan: opt(plan_file)?, out })
    }

    /// A run folder (either layout) as verify.py reads its out folder.
    pub fn from_run_folder(dir: &Path) -> Result<CheckInputs> {
        if !dir.is_dir() {
            bail!("{} is not a run folder", dir.display());
        }
        CheckInputs::load(dir, None, None)
    }

    /// Inputs given as text: the blueprint string, and the job, ports.json and the built plan if there are any.
    pub fn from_texts(
        blueprint: &str,
        job: Option<&str>,
        ports: Option<&str>,
        plan: Option<&str>,
        out: Option<PathBuf>,
    ) -> Result<CheckInputs> {
        let parse = |t: Option<&str>, what: &str| -> Result<Option<Value>> {
            t.map(|t| serde_json::from_str(t).with_context(|| what.to_string())).transpose()
        };
        Ok(CheckInputs {
            blueprint: blueprint.trim().to_string(),
            job: parse(job, "the job")?,
            ports: parse(ports, "ports.json")?,
            plan: parse(plan, "the plan")?,
            out,
        })
    }

    /// The job's target names (empty without a job).
    pub fn targets(&self) -> std::collections::BTreeSet<String> {
        self.job
            .as_ref()
            .and_then(|j| j.get("targets"))
            .and_then(|t| t.as_array())
            .map(|ts| ts.iter().filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect())
            .unwrap_or_default()
    }
}

/// verify.py find_file: [path] as given, then in the working folder, then in the repository.
pub fn find_file(path: &str, repo: &Path) -> Option<PathBuf> {
    let p = Path::new(path);
    if p.exists() {
        return Some(p.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        if cwd.join(p).exists() {
            return Some(cwd.join(p));
        }
    }
    let r = repo.join(p);
    r.exists().then_some(r)
}

/// A game data file's text: a file found by [find_file], else one built into the optimizer ("recipes.json", which the
/// Kotlin version read from its classpath).
pub fn data_text(path: &str, repo: &Path) -> Option<String> {
    match find_file(path, repo) {
        Some(p) => std::fs::read_to_string(p).ok(),
        None => fo_core::data::loader::built_in(path).map(str::to_string),
    }
}
