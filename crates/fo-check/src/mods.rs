//! Port of tools/factorio-exporter/export.py's mod helpers (BUILT_IN, mod_info, installed_mods, required) and of
//! tools/factorio-verify/verify.py mods_for and prepare: which mods a check enables, and the game's folders for it.
//!
//! The mods are taken from the game's user folder (install them in game first; they may stay disabled there). They
//! and their required dependencies are enabled in a mod folder of the check's own, together with the verify mod
//! (mods/factorio-optimizer-verify), so the user's own mod list is never changed. It has a data folder of its own
//! too, so it runs beside a game the user has open and leaves its saves, logs and settings alone.

use crate::inputs::{find_file, GameEnv};
use crate::py::dumps_indent;
use anyhow::{anyhow, bail, Context, Result};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The mods the game ships with.
pub const BUILT_IN: [&str; 5] = ["base", "elevated-rails", "quality", "recycler", "space-age"];

/// An installed mod: its version, where it is (a folder or a zip), its info.json.
#[derive(Clone, Debug)]
pub struct InstalledMod {
    pub version: Vec<i64>,
    pub path: PathBuf,
    pub info: Value,
}

/// The mods a check enables (in verify.py's order) and the installed ones.
#[derive(Clone, Debug)]
pub struct ModSelection {
    pub enabled: Vec<String>,
    pub have: IndexMap<String, InstalledMod>,
}

/// One file out of a zip (stored or deflated; no zip64), by its name.
pub(crate) fn zip_entries(bytes: &[u8]) -> Result<Vec<(String, usize)>> {
    let u16_at = |p: usize| -> Result<usize> {
        bytes.get(p..p + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize).ok_or_else(|| anyhow!("truncated zip"))
    };
    let u32_at = |p: usize| -> Result<usize> {
        bytes
            .get(p..p + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or_else(|| anyhow!("truncated zip"))
    };
    // The end of central directory record, within the last 64 KiB (its comment).
    let lo = bytes.len().saturating_sub(22 + 65535);
    let eocd = (lo..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&p| bytes[p..p + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or_else(|| anyhow!("not a zip file"))?;
    let count = u16_at(eocd + 10)?;
    let mut p = u32_at(eocd + 16)?;
    let mut out = vec![];
    for _ in 0..count {
        if bytes.get(p..p + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            bail!("bad zip central directory");
        }
        let (n, e, c) = (u16_at(p + 28)?, u16_at(p + 30)?, u16_at(p + 32)?);
        let local = u32_at(p + 42)?;
        let name = String::from_utf8_lossy(bytes.get(p + 46..p + 46 + n).ok_or_else(|| anyhow!("truncated zip"))?);
        out.push((name.into_owned(), local));
        p += 46 + n + e + c;
    }
    Ok(out)
}

pub(crate) fn zip_read(bytes: &[u8], local: usize) -> Result<Vec<u8>> {
    let u16_at = |p: usize| bytes.get(p..p + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let u32_at = |p: usize| bytes.get(p..p + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let bad = || anyhow!("bad zip entry");
    if bytes.get(local..local + 4) != Some(&[0x50, 0x4b, 0x03, 0x04]) {
        bail!("bad zip entry");
    }
    let method = u16_at(local + 8).ok_or_else(bad)?;
    let size = u32_at(local + 18).ok_or_else(bad)?;
    let start = local + 30 + u16_at(local + 26).ok_or_else(bad)? + u16_at(local + 28).ok_or_else(bad)?;
    let data = bytes.get(start..start + size).ok_or_else(bad)?;
    match method {
        0 => Ok(data.to_vec()),
        8 => {
            let mut out = vec![];
            flate2::read::DeflateDecoder::new(data).read_to_end(&mut out)?;
            Ok(out)
        }
        m => bail!("zip compression method {m} not read"),
    }
}

/// info.json of a mod zip or folder.
pub fn mod_info(path: &Path) -> Result<Value> {
    if path.is_dir() {
        let text = std::fs::read_to_string(path.join("info.json"))?;
        return Ok(serde_json::from_str(&text)?);
    }
    let bytes = std::fs::read(path)?;
    let entries = zip_entries(&bytes)?;
    let (_, local) = entries
        .iter()
        .find(|(n, _)| n.matches('/').count() == 1 && n.ends_with("/info.json"))
        .ok_or_else(|| anyhow!("no info.json in {}", path.display()))?;
    Ok(serde_json::from_slice(&zip_read(&bytes, *local)?)?)
}

/// Name -> the newest copy of each mod in the user's mods folder. (Python listed the folder in the order the system
/// gives; it is sorted here, so of two copies with the same version the first by file name wins.)
pub fn installed_mods(env: &GameEnv) -> Result<IndexMap<String, InstalledMod>> {
    let folder = env.user_dir.join("mods");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(&folder)
        .with_context(|| format!("{}", folder.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    let mut found: IndexMap<String, InstalledMod> = IndexMap::new();
    for path in entries {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !(name.ends_with(".zip") || path.is_dir()) {
            continue;
        }
        let Ok(info) = mod_info(&path) else { continue };
        let Some(mod_name) = info.get("name").and_then(|n| n.as_str()).map(str::to_string) else { continue };
        let version: Vec<i64> = info
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .split('.')
            .map(|x| x.parse::<i64>())
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| anyhow!("{}: version {}", path.display(), info["version"]))?;
        if found.get(&mod_name).is_none_or(|m| m.version < version) {
            found.insert(mod_name, InstalledMod { version, path, info });
        }
    }
    Ok(found)
}

/// The mod name of a required dependency, or None: "? x", "(?) x" are optional, "! x" incompatible; "~ x" and
/// "+ x" (2.1) are required.
pub fn required(dep: &str) -> Option<String> {
    let dep = dep.trim();
    let first = dep.chars().next();
    if matches!(first, None | Some('?' | '!' | '(')) {
        return None;
    }
    let dep = if matches!(first, Some('~' | '+')) { dep[1..].trim() } else { dep };
    dep.split_whitespace().next().map(str::to_string)
}

/// The mods to enable (names), from --mods/--no-space-age or the job's data file.
pub fn mods_for(mods: &str, no_space_age: bool, job: Option<&Value>, env: &GameEnv) -> Result<ModSelection> {
    let mut wanted: Vec<String> = mods.split(',').filter(|m| !m.is_empty()).map(str::to_string).collect();
    let mut no_space_age = no_space_age;
    let data = job.filter(|j| crate::py::truthy(j)).and_then(|j| j.get("data")).filter(|d| crate::py::truthy(d));
    if wanted.is_empty() {
        if let Some(data) = data {
            let name = data.as_str().unwrap_or_default();
            let text = match find_file(name, &env.repo) {
                Some(p) => std::fs::read_to_string(p)?,
                // (A data file built into the optimizer, which the Kotlin version read from its classpath.)
                None => fo_core::data::loader::built_in(name)
                    .map(str::to_string)
                    .ok_or_else(|| anyhow!("the job's data file {name} is missing; pass --mods instead"))?,
            };
            let d: Value = serde_json::from_str(&text)?;
            let data_mods: Vec<String> = match d.get("mods") {
                Some(Value::Object(m)) => m.keys().cloned().collect(),
                Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
                _ => vec![],
            };
            wanted = data_mods
                .iter()
                .filter(|m| !matches!(m.as_str(), "core" | "base") && !m.starts_with("factorio-optimizer-"))
                .cloned()
                .collect();
            if mods.is_empty() && !data_mods.iter().any(|m| m == "space-age") {
                no_space_age = true;
            }
        }
    }
    // (The user's mods folder is read only when a mod is asked for: a base game export or check needs none.)
    let have = if wanted.is_empty() { IndexMap::new() } else { installed_mods(env)? };
    let mut enabled: Vec<String> =
        if no_space_age { vec!["base".into()] } else { BUILT_IN.iter().map(|s| s.to_string()).collect() };
    let mut todo = wanted;
    while let Some(m) = todo.pop() {
        if enabled.contains(&m) || m == "core" {
            continue;
        }
        if BUILT_IN.contains(&m.as_str()) {
            enabled.push(m);
            continue;
        }
        let Some(inst) = have.get(&m) else {
            bail!("mod '{m}' is not in {}/mods: install it in game first (Mods -> Install)", env.user_dir.display());
        };
        let deps: Vec<String> = inst
            .info
            .get("dependencies")
            .and_then(|d| d.as_array())
            .map(|ds| ds.iter().filter_map(|d| d.as_str().and_then(required)).collect())
            .unwrap_or_default();
        enabled.push(m);
        todo.extend(deps);
    }
    Ok(ModSelection { enabled, have })
}

/// shutil.copytree with ignore_patterns: [ignore] names (exact) and suffixes ("*.md") left out at every level.
fn copy_tree(src: &Path, dst: &Path, ignore: &[&str]) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    let mut entries: Vec<_> = std::fs::read_dir(src)?.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().into_owned();
        let skip = ignore.iter().any(|p| match p.strip_prefix('*') {
            Some(suffix) => name.ends_with(suffix),
            None => name == *p,
        });
        if skip {
            continue;
        }
        let from = e.path();
        let to = dst.join(&name);
        if from.is_dir() {
            copy_tree(&from, &to, ignore)?;
        } else {
            std::fs::copy(&from, &to).with_context(|| format!("{}", from.display()))?;
        }
    }
    Ok(())
}

/// The game's command line start, its user (write-data) folder and its server settings file.
pub struct WorkDirs {
    pub base: Vec<String>,
    pub user: PathBuf,
    pub settings: PathBuf,
}

fn info_name_version(info: &Value) -> (String, String) {
    let s = |k: &str| info.get(k).and_then(|v| v.as_str()).unwrap_or_default().to_string();
    (s("name"), s("version"))
}

/// One of the repository's in-game mods to install beside the selected ones: its folder (relative to the repository)
/// and the files left out of the copy (exact names, or "*.md" for a suffix).
pub struct InGameMod<'a> {
    pub dir: &'a str,
    pub ignore: &'a [&'a str],
}

/// The check's own mod. Its probes and live queries are sent over RCON from the repository, so they stay out of the
/// copy (and with them the samples probes/out collects).
pub const VERIFY_MOD: InGameMod<'static> =
    InGameMod { dir: "mods/factorio-optimizer-verify", ignore: &["probes", "live"] };
/// The factory-flow mod (--flow-mod), without its notes.
pub const FLOW_MOD: InGameMod<'static> = InGameMod { dir: "mods/factory-flow", ignore: &["*.md"] };
/// The flow-combinator mod (--circuit), without its notes and its sandbox tests.
pub const CIRCUIT_MOD: InGameMod<'static> = InGameMod { dir: "mods/flow-combinator", ignore: &["*.md", "test"] };

/// verify.py prepare: the mod folder (the enabled mods copied in, the verify mod, and the factory-flow mod or the
/// flow-combinator mod when asked), mod-list.json, config.ini with a data folder of its own, server-settings.json.
pub fn prepare(work: &Path, sel: &ModSelection, env: &GameEnv, flow_mod: bool, circuit: bool) -> Result<WorkDirs> {
    let mut ours = vec![VERIFY_MOD];
    if flow_mod {
        ours.push(FLOW_MOD);
    }
    if circuit {
        ours.push(CIRCUIT_MOD);
    }
    prepare_with(work, sel, env, &ours, "factorio-optimizer verify")
}

/// The game's folders for a run of its own in [work]: the mod folder (the enabled mods of [sel] copied in, then the
/// repository's mods [ours], each as name_version), mod-list.json, config.ini with a data folder of its own and
/// server-settings.json for a server called [server_name]. (export.py and verify.py made the same folders.)
pub fn prepare_with(
    work: &Path,
    sel: &ModSelection,
    env: &GameEnv,
    ours: &[InGameMod],
    server_name: &str,
) -> Result<WorkDirs> {
    let mods_dir = work.join("mods");
    std::fs::create_dir(&mods_dir)?;
    for m in &sel.enabled {
        if !BUILT_IN.contains(&m.as_str()) {
            let src = &sel.have[m].path;
            let dst = mods_dir.join(src.file_name().unwrap_or_default());
            if src.is_dir() {
                copy_tree(src, &dst, &[])?;
            } else {
                std::fs::copy(src, &dst)?;
            }
        }
    }
    let mut mod_list: Vec<Value> =
        BUILT_IN.iter().map(|m| json!({"name": m, "enabled": sel.enabled.iter().any(|e| e == m)})).collect();
    mod_list.extend(
        sel.enabled.iter().filter(|m| !BUILT_IN.contains(&m.as_str())).map(|m| json!({"name": m, "enabled": true})),
    );
    for m in ours {
        let dir = env.repo.join(m.dir);
        let (n, v) = info_name_version(&mod_info(&dir).with_context(|| format!("the mod in {}", dir.display()))?);
        copy_tree(&dir, &mods_dir.join(format!("{n}_{v}")), m.ignore)?;
        mod_list.push(json!({"name": n, "enabled": true}));
    }
    std::fs::write(mods_dir.join("mod-list.json"), dumps_indent(&json!({ "mods": mod_list }), 1))?;
    let user = work.join("user");
    std::fs::create_dir_all(user.join("saves"))?; // /server-save (checkpoints) needs it
    let ini = work.join("config.ini");
    std::fs::write(&ini, format!("[path]\nread-data=__PATH__system-read-data__\nwrite-data={}\n", user.display()))?;
    let settings = work.join("server-settings.json");
    let s = json!({"name": server_name, "description": "", "visibility": {"public": false, "lan": false},
                   "require_user_verification": false, "auto_pause": false, "autosave_interval": 100000,
                   "autosave_slots": 1, "only_admins_can_pause_the_game": true});
    std::fs::write(&settings, crate::py::dumps(&s))?;
    let base = vec![
        env.binary.display().to_string(),
        "--config".into(),
        ini.display().to_string(),
        "--mod-directory".into(),
        mods_dir.display().to_string(),
    ];
    Ok(WorkDirs { base, user, settings })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependencies() {
        assert_eq!(required("? x"), None);
        assert_eq!(required("(?) x"), None);
        assert_eq!(required("! x"), None);
        assert_eq!(required(""), None);
        assert_eq!(required("~ pyalienlife >= 3.0"), Some("pyalienlife".into()));
        assert_eq!(required("base >= 2.1.0"), Some("base".into()));
    }
}
