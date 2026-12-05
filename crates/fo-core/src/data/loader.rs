//! Port of src/main/kotlin/data/Loader.kt: reading game data and the built-in files.

use crate::data::data_model::RootData;
use crate::data::game_constants;
use crate::data::temperatures::with_fluid_temperatures;
use anyhow::{anyhow, Context, Result};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// The files the Kotlin version had on its classpath (src/main/resources), built into the program.
const BUILT_IN: [(&str, &str); 4] = [
    (
        "recipes.json",
        include_str!("../../../../src/main/resources/recipes.json"),
    ),
    (
        "config.json",
        include_str!("../../../../src/main/resources/config.json"),
    ),
    (
        "example_config.json",
        include_str!("../../../../src/main/resources/example_config.json"),
    ),
    (
        "tuning.json",
        include_str!("../../../../src/main/resources/tuning.json"),
    ),
];

/// A built-in file by name ("recipes.json", "/recipes.json"), if there is one.
pub fn built_in(name: &str) -> Option<&'static str> {
    let n = name.strip_prefix('/').unwrap_or(name);
    BUILT_IN.iter().find(|(k, _)| *k == n).map(|(_, v)| *v)
}

/// Reads a built-in file (as the Kotlin version read a classpath resource), or a file path if no such file is built
/// in.
pub fn read_resource_or_file(name: &str) -> Result<String> {
    if let Some(s) = built_in(name) {
        return Ok(s.to_string());
    }
    let p = std::path::Path::new(name);
    if p.exists() {
        return std::fs::read_to_string(p).with_context(|| format!("reading {}", name));
    }
    Err(anyhow!(
        "Could not find {} on the classpath or on disk",
        name
    ))
}

fn loaded() -> &'static Mutex<HashMap<String, Arc<RootData>>> {
    static L: OnceLock<Mutex<HashMap<String, Arc<RootData>>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Parses game data (recipes.json, or a file the exporter mod wrote) and splits fluids by temperature (see
/// temperatures.rs). Does not register its tables.
pub fn parse_root_data(text: &str) -> Result<RootData> {
    let data: RootData = serde_json::from_str(text).context("reading game data")?;
    Ok(with_fluid_temperatures(data))
}

/// Loads game data (recipes.json, or a file the exporter mod wrote); its machines, belts, inserters and poles set the
/// game tables ([game_constants::register]): one game's data is in use at a time, the one loaded last. Each file is
/// read once.
pub fn load_root_data(name: &str) -> Result<Arc<RootData>> {
    let cached = loaded().lock().expect("loaded").get(name).cloned();
    let data = match cached {
        Some(d) => d,
        None => {
            let d = Arc::new(
                parse_root_data(&read_resource_or_file(name)?)
                    .with_context(|| format!("game data {}", name))?,
            );
            loaded()
                .lock()
                .expect("loaded")
                .entry(name.to_string())
                .or_insert(d)
                .clone()
        }
    };
    // The tables follow the data loaded last.
    game_constants::register(&data);
    Ok(data)
}

/// The built-in game data (recipes.json).
pub fn load_default_data() -> Arc<RootData> {
    load_root_data("recipes.json").expect("the built-in recipes.json")
}

/// A building that destroys [fluid] and the recipe it does it with, or none (see GameTables::fluid_void).
pub fn fluid_void(fluid: &str) -> Option<(String, String)> {
    game_constants::game().fluid_void(fluid)
}
