//! Port of tools/flow-sim/dump_protos.py: the game's prototypes as the flow simulator's model builder needs them
//! (crates/flow-sim/src/model/protos.rs): fluid box volumes and connections, collision boxes, chest sizes, burners,
//! inserter vectors and speeds, belt speeds, wire reaches, items' fuel and burnt results, hidden flags, virtual
//! signals, and the force bonuses of inserter-capacity research.
//!
//! ```text
//! fo-check dump-protos <job.json or data file> -o crates/flow-sim/resources/protos_<name>.json.gz
//!                      [--timeout 900] [--by-recipe FILE]
//! ```
//!
//! Read from the game itself with the mods the check enables for that job (a job file's data file picks them; a game
//! data file names them itself; a job without one: the base game with Space Age), plus the flow-combinator mod and the
//! probe mod in tools/flow-sim/probe, asked over RCON (`/flow_sim_protos`) on one headless server, closed after. The
//! recipes keep only their names, hidden or shown (the rest comes from the optimizer's game data); --by-recipe writes
//! each crafting machine's fluid boxes for every recipe with a fluid apart (the measurements the builder's capacity
//! rule was checked against). Written gzipped, as the script wrote it: keys sorted, no spaces, ASCII only.
//!
//! Differences from the script: the game's folder is in the system's temporary folder as fo-check's other games
//! (removed after, as the script did); the reply's first 300 characters are printed as the script did.

use crate::inputs::GameEnv;
use crate::launch::{create_save, letters, log_tail, start_server};
use crate::mods::{mods_for, prepare_with, InGameMod, WorkDirs};
use crate::py::{dumps_tight, thousands};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// dump_protos.py's options.
#[derive(Clone, Debug)]
pub struct ProtosOptions {
    /// A job file (its data file picks the mods) or a game data file.
    pub job: PathBuf,
    pub output: PathBuf,
    /// How long the server may take to start, and the probe to answer (seconds).
    pub timeout_s: u64,
    pub by_recipe: Option<PathBuf>,
}

/// The probe mod (tools/flow-sim/probe) and the mods verify.py's prepare(circuit=True) installs beside the job's.
const OURS: [InGameMod<'static>; 3] = [
    InGameMod { dir: "tools/factorio-verify", ignore: &["*.py", "__pycache__"] },
    InGameMod { dir: "tools/flow-combinator", ignore: &["*.py", "__pycache__", "*.md", "test"] },
    InGameMod { dir: "tools/flow-sim/probe", ignore: &[] },
];

/// The file the probe writes in script-output.
pub const OUTPUT: &str = "flow-sim-protos.json";

/// [v] with every object's keys in sorted order (json.dump's sort_keys).
pub fn sort_keys(v: Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut kv: Vec<(String, Value)> = o.into_iter().map(|(k, x)| (k, sort_keys(x))).collect();
            kv.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(kv.into_iter().collect::<Map<String, Value>>())
        }
        Value::Array(a) => Value::Array(a.into_iter().map(sort_keys).collect()),
        x => x,
    }
}

/// What the script made of the probe's table [out]: the entities' by_recipe taken out (returned as the --by-recipe
/// document: the machines' and the recipes with an energy), and the recipes cut to their names, hidden and shown.
pub fn split(out: &mut Value) -> Value {
    let mut by_recipe = Map::new();
    if let Some(ents) = out.get_mut("entities").and_then(Value::as_object_mut) {
        for (n, e) in ents.iter_mut() {
            if let Some(b) = e.as_object_mut().and_then(|e| e.shift_remove("by_recipe")) {
                by_recipe.insert(n.clone(), b);
            }
        }
    }
    let recipes = out.as_object_mut().and_then(|o| o.shift_remove("recipes")).unwrap_or(json!({}));
    let recipes = recipes.as_object().cloned().unwrap_or_default();
    let with_energy: Map<String, Value> =
        recipes.iter().filter(|(_, r)| r.get("energy").is_some()).map(|(n, r)| (n.clone(), r.clone())).collect();
    let hidden = |r: &Value| r.get("hidden").is_some_and(crate::py::truthy);
    let names = |want: bool| {
        let mut v: Vec<&String> = recipes.iter().filter(|(_, r)| hidden(r) == want).map(|(n, _)| n).collect();
        v.sort();
        Value::Array(v.into_iter().map(|n| json!(n)).collect())
    };
    let (h, s) = (names(true), names(false));
    if let Some(o) = out.as_object_mut() {
        o.insert("recipes_hidden".into(), h);
        o.insert("recipes_shown".into(), s);
    }
    json!({"machines": Value::Object(by_recipe), "recipes": Value::Object(with_energy)})
}

/// [v] gzipped to [path] as json.dump(v, f, sort_keys=True, separators=(",", ":")).
pub fn write_gz(v: &Value, path: &Path) -> Result<()> {
    let text = dumps_tight(&sort_keys(v.clone()));
    let f = std::fs::File::create(path).with_context(|| path.display().to_string())?;
    let mut e = flate2::write::GzEncoder::new(f, flate2::Compression::best());
    e.write_all(text.as_bytes())?;
    e.finish()?;
    Ok(())
}

/// The job the script made of [path]: a job file as it is, else {"data": path} (a game data file).
pub fn job_of(path: &Path) -> Result<Value> {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).with_context(|| path.display().to_string())?)
        .with_context(|| path.display().to_string())?;
    Ok(if doc.get("targets").is_some() { doc } else { json!({"data": path.display().to_string()}) })
}

/// dump_protos.py main(): the game's table, written to [ProtosOptions::output] (and --by-recipe). What the script
/// printed goes to [say].
pub fn dump_protos(o: &ProtosOptions, env: &GameEnv, say: &mut dyn FnMut(&str)) -> Result<()> {
    let job = job_of(&o.job)?;
    let sel = mods_for("", false, Some(&job), env)?;
    let work = std::env::temp_dir().join(format!("flow-sim-protos-{}", letters(8)));
    std::fs::create_dir_all(&work)?;
    let got = (|| {
        let dirs = prepare_with(&work, &sel, env, &OURS, "factorio-optimizer verify")?;
        probe(&work, &dirs, Duration::from_secs(o.timeout_s.max(1)), say)
    })();
    let _ = std::fs::remove_dir_all(&work);
    let mut out = got?;
    let by_recipe = split(&mut out);
    if let Some(p) = &o.by_recipe {
        write_gz(&by_recipe, p)?;
    }
    write_gz(&out, &o.output)?;
    let count = |k: &str| out.get(k).and_then(Value::as_object).map_or(0, |m| m.len());
    say(&format!(
        "wrote {} ({} bytes): {} entities, {} items",
        o.output.display(),
        thousands(std::fs::metadata(&o.output).map_or(0, |m| m.len())),
        count("entities"),
        count("items")
    ));
    Ok(())
}

/// The game run: a new map, the server, `/flow_sim_protos` over RCON, the file the probe writes.
fn probe(work: &Path, dirs: &WorkDirs, timeout: Duration, say: &mut dyn FnMut(&str)) -> Result<Value> {
    let save = work.join("probe.zip");
    let log = work.join("factorio.log");
    create_save(dirs, &save)?;
    let mut game = start_server(dirs, &save, &log)?;
    let result = (|| -> Result<Value> {
        if !game.connect(Instant::now() + timeout, &|| false)? {
            bail!("the server was stopped");
        }
        // (the per-recipe measurements take minutes with Pyanodon)
        game.rcon()?.set_timeout(timeout)?;
        let reply = game.rcon()?.command("/flow_sim_protos")?;
        say(&format!("probe: {}", reply.trim().chars().take(300).collect::<String>()));
        let src = game.user.join("script-output").join(OUTPUT);
        let text = std::fs::read_to_string(&src).map_err(|e| {
            anyhow!("{}: {e} (log in {}):\n{}", src.display(), game.log.display(), log_tail(&game.log, 3000))
        })?;
        serde_json::from_str(&text).with_context(|| src.display().to_string())
    })();
    game.shut_down();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_recipes_are_cut_to_names_and_by_recipe_taken_out() {
        let mut out = json!({
            "entities": {"chemical-plant": {"by_recipe": {"x": [1]}, "b": 1}, "pipe": {"b": 2}},
            "recipes": {"z": {"hidden": true}, "a": {"energy": 1.5}, "m": {"hidden": false, "energy": 2}},
            "items": {"é": {"fuel": 1e30, "w": 0.1}}
        });
        let br = split(&mut out);
        assert_eq!(
            br,
            json!({"machines": {"chemical-plant": {"x": [1]}}, "recipes": {"a": {"energy": 1.5}, "m": {"hidden": false, "energy": 2}}})
        );
        assert_eq!(out["recipes_hidden"], json!(["z"]));
        assert_eq!(out["recipes_shown"], json!(["a", "m"]));
        assert!(out.get("recipes").is_none() && out["entities"]["chemical-plant"].get("by_recipe").is_none());
        assert_eq!(
            dumps_tight(&sort_keys(out)),
            r#"{"entities":{"chemical-plant":{"b":1},"pipe":{"b":2}},"items":{"\u00e9":{"fuel":1e+30,"w":0.1}},"recipes_hidden":["z"],"recipes_shown":["a","m"]}"#
        );
    }
}
