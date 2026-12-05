//! A finished layout's files: what the Kotlin version wrote for a search's best (Search.writeFiles) and for a factory
//! (Factory.kt writeFactory), less the pictures (the UI draws layouts from layout.json), plus layout.json itself.
//!
//! ```text
//! best_output_string.txt   the blueprint string to paste into the game
//! best_blueprint.json      the same, as JSON
//! test_output_string.txt   the test copy: every port fed and drained (unless the job is a test-mode job)
//! test_feeds.txt           what the test copy could not feed
//! ports.json               where the inputs and outputs are
//! blocks.json              a factory's blocks: where each ended up and its turn
//! factory_notes.txt        what stitching could not do as asked
//! layout.json              the layout for the UI (see [layout_view])
//! ```

use anyhow::Result;
use fo_core::config::RunConfiguration;
use fo_core::data::RootData;
use fo_core::geom::{Kind, Layout, Rect};
use fo_core::plan::{Net, ProductionPlan};
use fo_core::power::harness::{
    has_overflow_valve, test_copy, with_farm_modules, with_overflow_valves, with_seed_requests,
};
use fo_core::validate::{OutputSpec, SourceSpec, ValidationError};
use indexmap::IndexSet;
use serde_json::{json, Map, Value};
use std::path::Path;

/// What a result is made of.
pub struct ResultInput<'a> {
    pub layout: &'a Layout,
    pub sources: &'a [SourceSpec],
    pub outputs: &'a [OutputSpec],
    /// ports.json (search::port_manifest or blocks::factory_manifest).
    pub ports: Value,
    /// A factory's blocks: where each ended up, and its turn.
    pub blocks: Option<(&'a [Rect], &'a [i32])>,
    pub notes: &'a [String],
    pub errors: &'a [ValidationError],
    /// One line for the UI: "21x19 score 512.3 seed 7".
    pub title: String,
    pub score: f64,
}

/// Writes [r]'s files into [dir] and returns the layout as written (valves, modules, seed requests added).
pub fn write_result(
    dir: &Path,
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    r: &ResultInput,
) -> Result<Layout> {
    std::fs::create_dir_all(dir)?;
    let targets: IndexSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let carriers: IndexSet<String> = plan.seed_carriers.iter().cloned().collect();
    // Overflow outputs get their valves (outside the box, on the port's side); a factory's farms their modules.
    let valved = with_overflow_valves(r.layout, r.outputs, has_overflow_valve(data), &targets);
    let moduled = if r.blocks.is_some() { with_farm_modules(&valved, data, config) } else { valved };
    let mut l = with_seed_requests(&moduled, &plan.seeds, data, &carriers);
    if r.blocks.is_none() {
        l.label = format!("factorio-optimizer {}x{}", r.layout.w, r.layout.h);
    }
    let q = config.build_quality();
    std::fs::write(dir.join("best_output_string.txt"), l.to_blueprint_string(&q))?;
    std::fs::write(dir.join("best_blueprint.json"), l.to_blueprint(&q).to_json())?;
    if !config.test_mode {
        let tc = test_copy(&l, r.sources, r.outputs, config);
        std::fs::write(dir.join("test_output_string.txt"), tc.layout.to_blueprint_string(&q))?;
        let feeds = if tc.warnings.is_empty() { "every port fed\n".to_string() } else { tc.warnings.join("\n") + "\n" };
        std::fs::write(dir.join("test_feeds.txt"), feeds)?;
    }
    std::fs::write(dir.join("ports.json"), serde_json::to_string_pretty(&r.ports)? + "\n")?;
    if let Some((rects, turns)) = r.blocks {
        let rows: Vec<String> = rects
            .iter()
            .enumerate()
            .map(|(b, r)| {
                format!(
                    "  {{\"block\": {}, \"x\": {}, \"y\": {}, \"w\": {}, \"h\": {}, \"turn\": {}}}",
                    b + 1,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    turns.get(b).copied().unwrap_or(0)
                )
            })
            .collect();
        std::fs::write(dir.join("blocks.json"), format!("[\n{}\n]\n", rows.join(",\n")))?;
        let notes = if r.notes.is_empty() { String::new() } else { r.notes.join("\n") + "\n" };
        std::fs::write(dir.join("factory_notes.txt"), notes)?;
    }
    let view = layout_view(&l, &plan.nets, r);
    std::fs::write(dir.join("layout.json"), serde_json::to_string(&view)?)?;
    Ok(l)
}

/// A layout as the UI draws it: the box, every entity (kind, direction, size; recipe, item, fluid, net), the nets'
/// items and planned rates (the item overlay on belts), ports, blocks, validation errors.
pub fn layout_view(l: &Layout, nets: &[Net], r: &ResultInput) -> Value {
    let entities: Vec<Value> = l
        .entities
        .iter()
        .map(|e| {
            let mut o = Map::new();
            o.insert("name".into(), json!(e.name));
            o.insert("kind".into(), json!(e.kind.name()));
            o.insert("x".into(), json!(e.x));
            o.insert("y".into(), json!(e.y));
            o.insert("dir".into(), json!(e.dir.name()));
            if e.w != 1 || e.h != 1 {
                o.insert("w".into(), json!(e.w));
                o.insert("h".into(), json!(e.h));
            }
            if let Some(v) = &e.recipe {
                o.insert("recipe".into(), json!(v));
            }
            if let Some(v) = &e.item {
                o.insert("item".into(), json!(v));
            }
            if let Some(v) = &e.fluid {
                o.insert("fluid".into(), json!(v));
            }
            if let Some(v) = e.net {
                o.insert("net".into(), json!(v));
            }
            if e.mirror {
                o.insert("mirror".into(), json!(true));
            }
            if let Some(m) = &e.modules {
                o.insert("modules".into(), json!(m));
            }
            Value::Object(o)
        })
        .collect();
    // Only the nets the layout uses.
    let used: std::collections::HashSet<i32> = l.entities.iter().filter_map(|e| e.net).collect();
    let mut net_items = Map::new();
    for n in nets.iter().filter(|n| used.contains(&n.id)) {
        net_items.insert(
            n.id.to_string(),
            json!({ "item": n.item, "rate": n.flow, "fluid": n.fluid, "belts": n.belt_count }),
        );
    }
    let counts = |k: &[Kind]| l.entities.iter().filter(|e| k.contains(&e.kind)).count();
    json!({
        "w": l.w,
        "h": l.h,
        "title": r.title,
        "score": r.score,
        "entities": entities,
        "nets": net_items,
        "ports": r.ports,
        "blocks": r.blocks.map(|(rects, turns)| rects.iter().enumerate().map(|(b, x)| json!({
            "block": b + 1, "x": x.x, "y": x.y, "w": x.w, "h": x.h, "turn": turns.get(b).copied().unwrap_or(0)
        })).collect::<Vec<_>>()),
        "errors": r.errors.iter().map(|e| json!({ "type": e.type_.to_string(), "x": e.tile.x, "y": e.tile.y, "message": e.message })).collect::<Vec<_>>(),
        "notes": r.notes,
        "counts": {
            "belts": counts(&[Kind::Belt]),
            "undergrounds": counts(&[Kind::UgIn, Kind::UgOut]),
            "splitters": counts(&[Kind::Splitter]),
            "inserters": counts(&[Kind::Inserter]),
            "pipes": counts(&[Kind::Pipe, Kind::PipeUg]),
        },
    })
}
