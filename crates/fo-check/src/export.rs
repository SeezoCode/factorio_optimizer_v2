//! Port of tools/factorio-exporter/export.py: the game data the optimizer reads (recipes, items, fluids, quality,
//! crafting machines with their fluid boxes, belts, inserters, poles, pipes), exported from a local Factorio with any
//! mods (`fo export-data`).
//!
//! The in-game part stays Lua: the exporter mod (mods/factorio-optimizer-exporter, control.lua and info.json) walks
//! the game's prototypes and writes script-output/factorio-optimizer-data.json. This is the driver around it, as
//! export.py was: the mods asked for and their required dependencies are enabled in a mod folder of the export's own,
//! together with the exporter mod, so the user's own mod list is never changed; the game has a data folder of its own
//! too, so it runs beside a game the user has open and leaves its saves, logs and settings alone (mods.rs
//! `prepare_with`).
//!
//! What changed from export.py: it started the graphical game on a new map and the mod exported by itself once the
//! player was in, translating the names through the player. Here the game runs as a headless server, as the in-game
//! check does (launch.rs: it needs no display, so it works on a server or in a container), and the export is asked for
//! over RCON (`/export_optimizer_data`, which the mod runs without a player). Translations need a connected player, so
//! the names come from the game's own locale dump instead (`--dump-prototype-locale`, the names a player would see,
//! with the same mods); the mod leaves them out when it has no player.

use crate::inputs::GameEnv;
use crate::launch::{create_save, game_command, letters, log_tail, start_server};
use crate::mods::{mods_for, prepare_with, InGameMod, WorkDirs};
use crate::py::dumps_indent_unicode;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// The file the exporter mod writes into the game's script-output folder.
pub const OUTPUT: &str = "factorio-optimizer-data.json";

/// The exporter mod, in the repository.
pub const EXPORTER: InGameMod<'static> = InGameMod { dir: "mods/factorio-optimizer-exporter", ignore: &[] };

/// What to export: export.py's options.
#[derive(Clone, Debug)]
pub struct ExportOptions {
    /// Comma-separated mod names to enable (with their required dependencies), from the user's mods folder.
    pub mods: String,
    /// The base game only (no Space Age, quality, recycler, elevated rails).
    pub no_space_age: bool,
    /// Seconds to wait for the server to come up, and again for the export.
    pub timeout_s: u64,
    /// Keep the work folder (mods, save, the game's log) after a successful export; it is always kept after a failure.
    pub keep: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        ExportOptions { mods: String::new(), no_space_age: false, timeout_s: 300, keep: false }
    }
}

/// Which locale dump file holds the names of each section of the data, and which kind of prototype it names.
const LOCALE_FILES: [(&str, &str); 5] = [
    ("recipes", "recipe-locale.json"),
    ("items", "item-locale.json"),
    ("fluids", "fluid-locale.json"),
    ("entities", "entity-locale.json"),
    ("quality", "quality-locale.json"),
];

/// Names a player would see, by section of the data ("recipes", "items", ...) and prototype name.
pub type Names = BTreeMap<String, Map<String, Value>>;

/// The game's locale dump (`--dump-prototype-locale`) in [script_output]: each section's "names".
pub fn read_locale(script_output: &Path) -> Result<Names> {
    let mut out = Names::new();
    for (section, file) in LOCALE_FILES {
        let p = script_output.join(file);
        let text = std::fs::read_to_string(&p).with_context(|| format!("{}", p.display()))?;
        let v: Value = serde_json::from_str(&text).with_context(|| format!("{}", p.display()))?;
        let names = v.get("names").and_then(|n| n.as_object()).cloned().unwrap_or_default();
        out.insert(section.to_string(), names);
    }
    Ok(out)
}

/// Fills in `translated_name` where the export has none (the mod had no player to translate with): the locale
/// dump's name, else the prototype's own name (what the mod falls back to when a translation never arrives). A
/// recipe with no name of its own in the locale takes its main product's (as the game names it). Returns how many
/// names came from the locale.
pub fn add_names(data: &mut Value, names: &Names) -> usize {
    let mut found = 0;
    // A recipe's main product, to name a recipe the locale does not.
    let product_name = |data: &Value, r: &Value| -> Option<String> {
        let p = r.get("main_product").filter(|p| p.is_object()).or_else(|| {
            r.get("products").and_then(|ps| match ps {
                Value::Array(a) if a.len() == 1 => a.first(),
                _ => None,
            })
        })?;
        let (kind, name) = (p.get("type")?.as_str()?, p.get("name")?.as_str()?);
        let section = if kind == "fluid" { "fluids" } else { "items" };
        let named = names.get(section)?.get(name)?.as_str().map(str::to_string);
        named.or_else(|| data.get(section)?.get(name)?.get("translated_name")?.as_str().map(str::to_string))
    };
    let sections: Vec<&str> = LOCALE_FILES.iter().map(|(s, _)| *s).collect();
    for section in sections {
        let keys: Vec<String> =
            data.get(section).and_then(|s| s.as_object()).map(|m| m.keys().cloned().collect()).unwrap_or_default();
        for k in keys {
            if data[section][&k].get("translated_name").is_some() {
                continue;
            }
            let from_locale = names.get(section).and_then(|n| n.get(&k)).and_then(|v| v.as_str()).map(str::to_string);
            let name = match from_locale {
                Some(n) => {
                    found += 1;
                    n
                }
                None if section == "recipes" => {
                    let r = data[section][&k].clone();
                    product_name(data, &r).unwrap_or_else(|| k.clone())
                }
                None => k.clone(),
            };
            if let Some(o) = data[section][&k].as_object_mut() {
                o.insert("translated_name".into(), Value::String(name));
            }
        }
    }
    found
}

/// A count of what a section holds (the mod writes an empty list as `{}`).
fn count(v: Option<&Value>) -> usize {
    match v {
        Some(Value::Array(a)) => a.len(),
        Some(Value::Object(o)) => o.len(),
        _ => 0,
    }
}

/// export.py's closing line: what the file holds.
pub fn summary(out: &Path, data: &Value) -> String {
    let machines = data
        .get("entities")
        .and_then(|e| e.as_object())
        .map_or(0, |es| es.values().filter(|e| count(e.get("crafting_categories")) > 0).count());
    let logistics = data.get("logistics");
    let mut mods: Vec<String> =
        data.get("mods").and_then(|m| m.as_object()).map(|m| m.keys().cloned().collect()).unwrap_or_default();
    mods.sort();
    format!(
        "wrote {}: {} recipes, {} items, {} crafting machines, {} belts, {} inserters (mods: {})",
        out.display(),
        count(data.get("recipes")),
        count(data.get("items")),
        machines,
        count(logistics.and_then(|l| l.get("belts"))),
        count(logistics.and_then(|l| l.get("inserters"))),
        mods.join(", ")
    )
}

/// The data as export.py wrote it: indented two spaces (as recipes.json has always been, so diffs between game
/// versions stay readable), characters beyond ASCII as they are, a newline at the end.
pub fn write_data(out: &Path, data: &Value) -> Result<()> {
    if let Some(d) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(d).with_context(|| format!("{}", d.display()))?;
    }
    std::fs::write(out, dumps_indent_unicode(data, 2) + "\n").with_context(|| format!("{}", out.display()))
}

/// The game's locale dump with the export's mods, into its user folder's script-output. A failure is not fatal (the
/// names are then the prototypes' own): the reason is returned.
fn dump_locale(dirs: &WorkDirs, timeout: Duration) -> std::result::Result<Names, String> {
    let mut child = game_command(dirs, &["--dump-prototype-locale".into()])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("starting the game: {e}"))?;
    let t = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if t.elapsed() < timeout => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the locale dump did not finish".into());
            }
        }
    }
    read_locale(&dirs.user.join("script-output")).map_err(|e| format!("{e:#}"))
}

/// export.py main(): starts the game with the mods asked for and the exporter mod, has it export, and returns the
/// data with the names filled in. What export.py printed goes to [say]. The work folder (in the system's temp folder)
/// is removed afterwards unless [ExportOptions::keep]; after a failure it stays, and the error says where its log is.
pub fn export_data(o: &ExportOptions, env: &GameEnv, say: &dyn Fn(&str)) -> Result<Value> {
    let sel = mods_for(&o.mods, o.no_space_age, None, env)?;
    let work = std::env::temp_dir().join(format!("factorio-export-{}", letters(8)));
    std::fs::create_dir_all(&work)?;
    let dirs = prepare_with(&work, &sel, env, &[EXPORTER], "factorio-optimizer export")?;
    say(&format!("mods: {}", sel.enabled.join(", ")));
    let timeout = Duration::from_secs(o.timeout_s.max(1));
    let names = match dump_locale(&dirs, timeout) {
        Ok(n) => Some(n),
        Err(why) => {
            say(&format!("no locale dump ({why}): names are the prototypes' own"));
            None
        }
    };
    let result = run_export(&work, &dirs, timeout);
    match result {
        Ok(mut data) => {
            add_names(&mut data, &names.unwrap_or_default());
            if o.keep {
                say(&format!("work folder kept: {}", work.display()));
            } else {
                let _ = std::fs::remove_dir_all(&work);
            }
            Ok(data)
        }
        Err(e) => Err(e.context(format!("work folder kept: {}", work.display()))),
    }
}

/// The game run: a new map, the server, `/export_optimizer_data` over RCON, the file it writes.
fn run_export(work: &Path, dirs: &WorkDirs, timeout: Duration) -> Result<Value> {
    let save = work.join("export.zip");
    let log = work.join("factorio.log");
    create_save(dirs, &save)?;
    let mut game = start_server(dirs, &save, &log)?;
    let result = (|| -> Result<Value> {
        if !game.connect(Instant::now() + timeout, &|| false)? {
            bail!("the server was stopped");
        }
        let reply = game.rcon()?.command("/export_optimizer_data")?;
        let file: PathBuf = game.user.join("script-output").join(OUTPUT);
        let deadline = Instant::now() + timeout;
        loop {
            // The mod writes the file as the command runs (no translations to wait for without a player).
            if let Ok(text) = std::fs::read_to_string(&file) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    return Ok(v);
                }
            }
            let tail = log_tail(&game.log, 3000);
            if game.exited() || tail.contains("Exception at tick") || tail.contains("non-recoverable error") {
                bail!("no export written: {} (log in {}):\n{}", reply.trim(), game.log.display(), tail);
            }
            if Instant::now() > deadline {
                bail!("no export written within {} s (log in {}):\n{}", timeout.as_secs(), game.log.display(), tail);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    })();
    game.shut_down();
    result.map_err(|e| anyhow!("{e:#}"))
}
