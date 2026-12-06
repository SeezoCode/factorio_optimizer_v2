//! The model document built from the optimizer's own layout, with no game: the factory as the in-game check
//! (mods/factorio-optimizer-verify/control.lua `start`) builds it and its export (`flow_sim_export`) writes it right
//! after the build. The game's rules it relies on (where a blueprint lands, unit numbers, fluid boxes, belt lanes,
//! inserter reach) were measured in the game (see the submodules); the game's numbers come from data: the prototype
//! tables read from the game ([protos], resources/protos_*.json.gz) and the optimizer's game data (fo-core RootData).
//!
//! - [model_from_blueprint]: from a blueprint string (or its JSON), the game data and the check's params.
//! - [model_from_layout]: from a fo-core Layout.
//! - [model_from_run]: from a run folder of the optimizer (its emitted test copy, test_output_string.txt).
//! - [compare]: the differences between two model documents (the calibration against the game's export).
//!
//! Built: the check's level-0 setup (loop starters, warm start, sources and sinks at the loaders' chests, fluid
//! drains, local sinks, overflow/target/mixed marks, plain pipe ends under the relief rules, real_voids' valves and
//! sinkholes), and the flow-control parts the check sets from real entities ([control]): params.circuit's flow
//! combinators (a cell beside each machine running the flow program, wired to the machine, its inserters and the
//! poles), the deciders and enable conditions of relief_built, pull_built, self_exit_built and relief_exits, the
//! helper poles the check sets where no pole reaches a port's belt, and reserve_built's gates (which the check sets
//! ten seconds into its run: [Options::reserve_gates]). Not built ([NOT_BUILT]): belt_hold (no level asks for it),
//! and the script rules of params.flow and the robots of params.bots, which the simulator does not run from params
//! either; a model asked for with them says so in [Built::warnings] and runs without them.

pub mod belts;
pub mod check;
pub mod compare;
pub mod control;
pub mod export;
pub mod fluids;
pub mod game;
pub mod geom;
pub mod parts;
pub mod protos;
pub mod surface;
mod voids;

use anyhow::{anyhow, bail, Context, Result};
use fo_core::data::data_model::RootData;
use fo_core::emit::blueprint::BuildQuality;
use fo_core::geom::Layout;
use serde_json::Value;
use std::path::Path;

pub use check::NOT_BUILT;
pub use protos::Protos;

/// What the game does not take from the layout (the clock at the build and the first free unit number), and whether
/// the model has the parts the check sets once its run is under way.
#[derive(Clone, Debug)]
pub struct Options {
    /// The game tick the check builds at (the export's tick and t0).
    pub tick: u64,
    /// The unit number the blueprint's first ghost gets.
    pub first_unit: u64,
    /// params.reserve_built's gates, which the check sets from the tenth second of its run on: on (the default), the
    /// model has them from the start, as a run of it should; off, the model is the factory as the check's export
    /// right after the build has it (the calibration against the game).
    pub reserve_gates: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { tick: 60, first_unit: 10, reserve_gates: true }
    }
}

/// A model document and what could not be built into it.
#[derive(Clone, Debug)]
pub struct Built {
    pub model: Value,
    pub warnings: Vec<String>,
}

/// Game data as the game has it: recipes not split by fluid temperature (fo-core's parse_root_data splits them).
pub fn raw_root_data(text: &str) -> Result<RootData> {
    serde_json::from_str(text).context("reading game data")
}

/// The mods a game data file was exported with (its "mods"; the built-in recipes.json has none: the base game).
pub fn mods_of(text: &str) -> Vec<String> {
    let v: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    // (a list of names, or an object of name -> version)
    let mods: Vec<String> = match v.get("mods") {
        Some(Value::Object(o)) => o.keys().cloned().collect(),
        m => protos::list(m).iter().filter_map(|m| m.as_str().map(|s| s.to_string())).collect(),
    };
    if mods.is_empty() {
        vec!["base".into()]
    } else {
        mods
    }
}

/// The blueprint object of a blueprint string or of its JSON ({"blueprint": ...} or the blueprint itself; a book's
/// active blueprint).
pub fn blueprint_json(v: &Value) -> Result<Value> {
    if let Some(s) = v.as_str() {
        let text = fo_core::emit::encode::decode_to_json(s)?;
        return blueprint_json(&serde_json::from_str(&text)?);
    }
    if let Some(b) = v.get("blueprint") {
        return Ok(b.clone());
    }
    if let Some(book) = v.get("blueprint_book") {
        let active = book.get("active_index").and_then(|x| x.as_u64()).unwrap_or(0);
        let list =
            book.get("blueprints").and_then(|x| x.as_array()).ok_or_else(|| anyhow!("an empty blueprint book"))?;
        let pick = list.iter().find(|b| b.get("index").and_then(|x| x.as_u64()) == Some(active)).or(list.first());
        return blueprint_json(pick.ok_or_else(|| anyhow!("an empty blueprint book"))?);
    }
    if v.get("entities").is_some() {
        return Ok(v.clone());
    }
    bail!("not a blueprint")
}

/// The model document for a blueprint (string or JSON), built with [data] (raw, see [raw_root_data]) and [protos],
/// under the check's [params] (the export's params block: warmup_s, measure_s, inserter_capacity, prime_all,
/// overflow_at, target_at, ...).
pub fn model_from_blueprint(
    bp: &Value,
    data: &RootData,
    protos: &Protos,
    params: &Value,
    opts: &Options,
) -> Result<Built> {
    let bp = blueprint_json(bp)?;
    let mut b = check::Builder::new(protos, data, params.clone(), opts.clone());
    b.start(&bp)?;
    let model = export::export(&mut b);
    Ok(Built { model, warnings: b.warnings })
}

/// The model document for a fo-core Layout as fo-run emits it for the check: its test copy (sources and sinks as
/// infinity chests and loaders, fluid ports as infinity pipes) is the blueprint fo-run writes to
/// test_output_string.txt; pass that copy's blueprint string when the layout has ports ([model_from_blueprint]).
/// This one builds the layout's own blueprint, for a layout without ports.
pub fn model_from_layout(
    layout: &Layout,
    q: &BuildQuality,
    data: &RootData,
    protos: &Protos,
    params: &Value,
    opts: &Options,
) -> Result<Built> {
    let s = layout.to_blueprint_string(q);
    model_from_blueprint(&Value::String(s), data, protos, params, opts)
}

/// The model document for a run folder of the optimizer: its emitted test copy (test_output_string.txt) under
/// [params]. [data_text] is the run's game data file's text (its recipes and its mods, which pick the built-in
/// prototype table).
pub fn model_from_run(dir: &Path, data_text: &str, params: &Value, opts: &Options) -> Result<Built> {
    let path = dir.join("test_output_string.txt");
    let text = std::fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    let data = raw_root_data(data_text)?;
    let protos = Protos::built_in(&mods_of(data_text))?;
    model_from_blueprint(&Value::String(text.trim().to_string()), &data, &protos, params, opts)
}

/// `flow-sim model (--blueprint FILE | --run DIR) --data FILE --params FILE [--tick N] [--first-unit N]
/// [--reserve-gates false] [-o OUT]`;
/// `flow-sim model compare A B`.
pub fn cli(args: &[String]) -> Result<()> {
    if args.first().map(|s| s.as_str()) == Some("compare") {
        let a = crate::json::read_file(Path::new(args.get(1).ok_or_else(|| anyhow!("compare A B"))?))?;
        let b = crate::json::read_file(Path::new(args.get(2).ok_or_else(|| anyhow!("compare A B"))?))?;
        let d = compare::compare(&a, &b);
        for l in d.lines() {
            println!("{}", l);
        }
        println!("{}", d.summary());
        return Ok(());
    }
    let mut get = std::collections::BTreeMap::new();
    let mut k = 0;
    while k < args.len() {
        get.insert(args[k].trim_start_matches('-').to_string(), args.get(k + 1).cloned().unwrap_or_default());
        k += 2;
    }
    let read = |k: &str| -> Result<String> {
        let p = get.get(k).ok_or_else(|| anyhow!("--{} is needed", k))?;
        std::fs::read_to_string(p).with_context(|| p.clone())
    };
    let data_text = match get.get("data") {
        Some(_) => read("data")?,
        None => fo_core::data::loader::read_resource_or_file("recipes.json")?,
    };
    let params: Value = serde_json::from_str(&read("params")?)?;
    let mut opts = Options::default();
    if let Some(t) = get.get("tick") {
        opts.tick = t.parse()?;
    }
    if let Some(t) = get.get("first-unit") {
        opts.first_unit = t.parse()?;
    }
    if let Some(t) = get.get("reserve-gates") {
        opts.reserve_gates = t.parse()?;
    }
    let built = if let Some(d) = get.get("run") {
        model_from_run(Path::new(d), &data_text, &params, &opts)?
    } else {
        let text = read("blueprint")?;
        let data = raw_root_data(&data_text)?;
        let protos = Protos::built_in(&mods_of(&data_text))?;
        model_from_blueprint(&Value::String(text.trim().to_string()), &data, &protos, &params, &opts)?
    };
    for w in &built.warnings {
        eprintln!("flow-sim model: {}", w);
    }
    let text = serde_json::to_string(&built.model)?;
    match get.get("o") {
        Some(p) => std::fs::write(p, text)?,
        None => println!("{}", text),
    }
    Ok(())
}
