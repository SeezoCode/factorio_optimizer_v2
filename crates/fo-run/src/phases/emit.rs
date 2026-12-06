//! The emit phase: the run's outputs in emit/, from the best result (the stitched factory or, when smaller, the merged
//! one; or a single box's search):
//! the blueprint strings, the test copy, ports.json, blocks.json, the factory's notes and its layout view.
//!
//! And the help levels' blueprints (emit/levels/): for each level whose help is real entities, the blueprint as the
//! in-game check leaves its test copy after building it at that level (the parts it builds from the layout, their
//! circuit settings and wires: flow_sim::model::parts), so nobody merges a check's export into a blueprint by hand:
//!
//! - `<level>.txt`: the player's factory (best_output_string.txt) with the level's parts: the overflow exits (an
//!   inserter, a steel chest and a decider at a machine that could stop on a product nobody takes) and the real voids
//!   at the output ports (Py's overflow valve with a sinkhole or gas vent behind it; the pipe end before them takes
//!   the place of the factory's own last entity at the port, where the test copy had its infinity pipe), the sinks a
//!   factory may have;
//!   the pull and reserve deciders, the flow combinators (L1c, each with its program as a tag for the
//!   flow-combinator mod), the helper poles the wires hop over, and the circuit settings of the machines, inserters
//!   and belts they work through. At L2 and L2s also the machines' tags for the factory-flow mod.
//! - `<level>_test.txt`: the test copy as the check leaves it after its build: the same with the test's feeds
//!   (loaders and infinity chests at the item ports, infinity pipes at the fluid inputs, which only a test has).
//! - `levels.json`: for each level its files, the parts by name, the entities given settings, the wires added, the
//!   test copy's entities the check took away, what the check does by script that no blueprint holds, the model's
//!   warnings; and the levels with no blueprint, each with the reason.
//!
//! Levels L1c, L1, L1s, L2 and L2s have one; L1s's parts are L1's and L2s's L2's (their starters all along are the
//! check's script). None for L0 (no parts: the blueprint as built), L3 and L3s (the flow rules are the check's
//! script; the parts it builds there are L2's), L4 (virtual robots and meters by script) and L5 (feeding and voiding
//! by script).

use super::{Ctx, Outcome};
use crate::rundir::Phase;
use anyhow::{anyhow, bail, Result};
use flow_sim::model::parts::{left_out, level_blueprint, onto_factory};
use flow_sim::model::{mods_of, raw_root_data, Protos, NOT_BUILT};
use fo_check::{build_params, CheckInputs, GameEnv, Level};
use serde_json::{json, Value};
use std::path::Path;

const FILES: [&str; 8] = [
    "best_output_string.txt",
    "best_blueprint.json",
    "test_output_string.txt",
    "test_feeds.txt",
    "ports.json",
    "blocks.json",
    "factory_notes.txt",
    "layout.json",
];

/// A result's size and whether it is valid (none: no result there).
fn result_of(ctx: &Ctx, p: Phase) -> Option<(i64, i64, bool)> {
    let v: Value =
        serde_json::from_str(&std::fs::read_to_string(ctx.run.dir(p).join("result/layout.json")).ok()?).ok()?;
    let valid = v["errors"].as_array().is_none_or(|e| e.is_empty());
    Some((v["w"].as_i64()?, v["h"].as_i64()?, valid))
}

pub fn run(ctx: &Ctx) -> Result<Outcome> {
    let src_phase = if !ctx.run.blocks_run()? {
        Phase::Search
    } else {
        match (result_of(ctx, Phase::Stitch), result_of(ctx, Phase::Merge)) {
            (Some((sw, sh, true)), Some((mw, mh, true))) => {
                ctx.say(&format!("stitched {sw} x {sh}, merged {mw} x {mh}"));
                if mw * mh < sw * sh {
                    Phase::Merge
                } else {
                    Phase::Stitch
                }
            }
            (s, Some((_, _, true))) if s.is_none_or(|s| !s.2) => Phase::Merge,
            _ => Phase::Stitch,
        }
    };
    let src = ctx.run.dir(src_phase).join("result");
    if !src.join("best_output_string.txt").is_file() {
        bail!("no result to emit: the {src_phase} phase has no valid layout yet");
    }
    let out = ctx.run.dir(Phase::Emit);
    std::fs::create_dir_all(&out)?;
    let mut copied = 0;
    for f in FILES {
        let from = src.join(f);
        let to = out.join(f);
        if from.is_file() {
            std::fs::copy(&from, &to)?;
            copied += 1;
        } else if to.exists() {
            std::fs::remove_file(&to)?;
        }
    }
    let view: Value = serde_json::from_str(&std::fs::read_to_string(out.join("layout.json"))?)?;
    let feeds = std::fs::read_to_string(out.join("test_feeds.txt")).unwrap_or_default();
    ctx.say(&format!("emitted {copied} files from {src_phase}/result to emit/"));
    if !feeds.trim().is_empty() && feeds.trim() != "every port fed" {
        ctx.say(&format!("test copy: {}", feeds.trim().replace('\n', "; ")));
    }
    let levels = match level_blueprints(ctx, &out) {
        Ok(names) if names.is_empty() => String::new(),
        Ok(names) => format!("; level blueprints {}", names.join(", ")),
        Err(e) => {
            ctx.say(&format!("no level blueprints: {e:#}"));
            String::new()
        }
    };
    Ok(Outcome::done(format!(
        "{} x {} from {src_phase}{}{levels}",
        view["w"],
        view["h"],
        if view["errors"].as_array().is_some_and(|e| !e.is_empty()) { " (not valid)" } else { "" }
    )))
}

/// The levels with a blueprint of their own (see the module's doc), and those without, with the reason.
pub const LEVELS: [&str; 5] = ["L1c", "L1", "L1s", "L2", "L2s"];
const NO_BLUEPRINT: [(&str, &str); 5] = [
    ("L0", "no parts: the blueprint as built, with a warm start and loop starters by script"),
    ("L3", "the flow rules are the check's script; the parts it builds are L2's"),
    ("L3s", "the flow rules are the check's script; the parts it builds are L2's"),
    ("L4", "virtual robots and meters by script"),
    ("L5", "feeding and voiding by script"),
];

/// The levels' blueprints in emit/levels/ (see the module's doc): the names of the levels written.
fn level_blueprints(ctx: &Ctx, out: &Path) -> Result<Vec<String>> {
    let dir = out.join("levels");
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    if !out.join("test_output_string.txt").is_file() {
        ctx.say("no level blueprints: no test copy");
        return Ok(vec![]);
    }
    let inputs = CheckInputs::from_run_folder(&ctx.run.root)?;
    let env = GameEnv::from_env();
    let data_path = ctx.run.config()?.data.unwrap_or_else(|| "recipes.json".into());
    let data_text = fo_check::inputs::data_text(&data_path, &env.repo)
        .ok_or_else(|| anyhow!("no game data file {data_path} (on disk or built in)"))?;
    let data = raw_root_data(&data_text)?;
    let protos = Protos::built_in(&mods_of(&data_text))?;
    let factory = Value::String(std::fs::read_to_string(out.join("best_output_string.txt"))?.trim().to_string());
    std::fs::create_dir_all(&dir)?;
    let mut written = vec![];
    let mut index = vec![];
    for name in LEVELS {
        let level = Level::parse(name)?;
        let made = (|| -> Result<Value> {
            let options = level.options();
            let prepared = build_params(&inputs, &options, &env)?;
            let lb = level_blueprint(
                &Value::String(prepared.blueprint.clone()),
                &data,
                &protos,
                &prepared.params,
                &flow_sim::model::Options::default(),
            )?;
            let label = |bp: &Value| -> Value {
                let mut bp = bp.clone();
                let was = bp["blueprint"]["label"].as_str().unwrap_or("factory").to_string();
                bp["blueprint"]["label"] = json!(format!("{was} {} ({})", level.name, level.label));
                bp
            };
            let test_file = format!("{name}_test.txt");
            std::fs::write(dir.join(&test_file), fo_check::tag::encode(&label(&lb.blueprint)))?;
            // (The factory form, unless the factory is not the test copy's.)
            let factory_file = format!("{name}.txt");
            let mut factory_entry = json!(null);
            match onto_factory(&factory, &lb, options.flow_mod) {
                Ok((bp, carried)) => {
                    std::fs::write(dir.join(&factory_file), fo_check::tag::encode(&label(&bp)))?;
                    factory_entry = json!({
                        "file": factory_file,
                        "parts": carried.added,
                        "replaced": carried.replaced,
                        "settings": carried.settings,
                        "wires": carried.wires,
                        "wires_left_out": carried.wires_left,
                    });
                }
                Err(e) => ctx.say(&format!("{name}: no factory blueprint: {e:#}")),
            }
            // (What no blueprint holds is in left_out; the model's own warnings say the same of the script's params.)
            let warnings: Vec<&String> = lb
                .warnings
                .iter()
                .filter(|w| !NOT_BUILT.iter().any(|k| w.starts_with(&format!("params.{k} is not built"))))
                .collect();
            let parts: Vec<String> = lb.added.iter().map(|(n, c)| format!("{c} {n}")).collect();
            ctx.say(&format!(
                "{name} ({}): {}; settings on {} entities, {} wires{}{} -> levels/{}{test_file}",
                level.label,
                if parts.is_empty() { "no parts".to_string() } else { parts.join(", ") },
                lb.settings.len(),
                lb.wires,
                if lb.removed.is_empty() {
                    String::new()
                } else {
                    let r: Vec<String> = lb.removed.iter().map(|(n, c)| format!("{c} {n}")).collect();
                    format!(", {} taken away", r.join(", "))
                },
                if warnings.is_empty() { String::new() } else { format!(", {} warnings", warnings.len()) },
                if factory_entry.is_null() { String::new() } else { format!("{factory_file}, ") },
            ));
            Ok(json!({
                "level": name,
                "label": level.label,
                "factory": factory_entry,
                "test": {
                    "file": test_file,
                    "parts": lb.added,
                    "settings": lb.settings.len(),
                    "wires": lb.wires,
                    "removed": lb.removed,
                },
                "left_out": left_out(&prepared.params),
                "warnings": warnings,
            }))
        })();
        match made {
            Ok(v) => {
                index.push(v);
                written.push(name.to_string());
            }
            Err(e) => ctx.say(&format!("{name}: no level blueprint: {e:#}")),
        }
    }
    let none: serde_json::Map<String, Value> =
        NO_BLUEPRINT.iter().map(|(l, why)| (l.to_string(), json!(why))).collect();
    std::fs::write(dir.join("levels.json"), serde_json::to_string_pretty(&json!({ "levels": index, "none": none }))?)?;
    Ok(written)
}
