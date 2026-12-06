//! Port of src/main/kotlin/blocks/Resume.kt: what a factory of blocks keeps so it can be picked up again, in the
//! Kotlin version's files (so its runs' `resume/` folders still load): the job (`job.json`), the split (`split.json`:
//! blocks, links with their port sides, the rebalanced plan, the preliminary floorplan) and every finished layout of
//! each block (`block_<n>.json`, 1-based). A resumed run searches only the blocks that have no layout yet.
//!
//! The split is saved before local sinks and robot links are marked (blocks::with_local_sinks, with_bot_links): those
//! are applied again after loading, from the job.

use crate::blocks::floorplan::{DirSet, FpState};
use crate::blocks::partition::Partition;
use crate::blocks::split::{BlockGeometry, BlockPlan, Link, Split};
use crate::config::RunConfiguration;
use crate::data::data_model::RootData;
use crate::geom::{Dir, Kind, Layout, PlacedEntity, Rect, Tile};
use crate::place::{PlacedMachine, Placement};
use crate::plan::ProductionPlan;
use crate::route::{add_loop_gates, add_sushi_gates, walled_port};
use crate::search::trial::{crowded_lane_pair, missing_link_ports, validation_spec, TrialResult};
use crate::validate::{validate, ErrorType, OutputSpec, SourceSpec};
use anyhow::{anyhow, Context, Result};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn minus_one() -> i32 {
    -1
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SEntity {
    name: String,
    kind: String,
    x: i32,
    y: i32,
    dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recipe: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fluid: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    net: Option<i32>,
    #[serde(default)]
    mirror: bool,
    #[serde(default)]
    drain: bool,
    w: i32,
    h: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modules: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blacklist: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    whitelist: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request: Option<i32>,
    #[serde(default)]
    read_belt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bar: Option<i32>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SMachine {
    id: i32,
    x: i32,
    y: i32,
    rot: String,
    #[serde(default)]
    mirror: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SPort {
    x: i32,
    y: i32,
    item: String,
    rate: f64,
    fluid: bool,
    #[serde(default = "minus_one")]
    lane: i32,
    port: i32,
    /// Its end built with the block (route::with_port_ends): a local sink or void, a robot link's provider or requester.
    #[serde(default)]
    local: bool,
    #[serde(default)]
    bot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sink_x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sink_y: Option<i32>,
    #[serde(default)]
    requester: bool,
}

/// One finished block layout: everything stitching needs.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SLayout {
    w: i32,
    h: i32,
    score: f64,
    seed: i64,
    entities: Vec<SEntity>,
    machines: Vec<SMachine>,
    sources: Vec<SPort>,
    outputs: Vec<SPort>,
    /// What made it ("template: machine column of ..."); files the Kotlin version saved have none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SLink {
    id: usize,
    item: String,
    rate: f64,
    from: i32,
    to: i32,
    fluid: bool,
    routed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from_side: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to_side: Option<String>,
    #[serde(default = "minus_one")]
    pair: i32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SSplit {
    machines: usize,
    blocks: Vec<Vec<usize>>,
    links: Vec<SLink>,
    warnings: Vec<String>,
    boxes: Vec<Rect>,
    w: i32,
    h: i32,
    touches: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plus: Option<Vec<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    minus: Option<Vec<usize>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shape: Option<Vec<usize>>,
    plan: ProductionPlan,
    ports: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partition_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    partition_ports: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    greedy_cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    greedy_ports: Option<usize>,
}

fn dir_of(out: &Path) -> Result<PathBuf> {
    let d = out.join("resume");
    std::fs::create_dir_all(&d).with_context(|| format!("cannot make {}", d.display()))?;
    Ok(d)
}

fn dir_names(s: &DirSet) -> Vec<String> {
    s.iter().map(|d| d.name().to_string()).collect()
}

fn side(s: &Option<String>) -> Result<Option<Dir>> {
    s.as_deref().map(|n| Dir::try_from_name(n).ok_or_else(|| anyhow!("unknown side {n}"))).transpose()
}

/// The split as split.json holds it.
pub fn split_json(split: &Split) -> Result<String> {
    let g = &split.geometry;
    let p = split.partition.as_ref();
    let s = SSplit {
        machines: split.plan.machines.len(),
        blocks: split.blocks.clone(),
        links: split
            .links
            .iter()
            .map(|l| SLink {
                id: l.id,
                item: l.item.clone(),
                rate: l.rate,
                from: l.from,
                to: l.to,
                fluid: l.fluid,
                routed: l.routed,
                from_side: l.from_side.map(|d| d.name().to_string()),
                to_side: l.to_side.map(|d| d.name().to_string()),
                pair: l.pair.map_or(-1, |p| p as i32),
            })
            .collect(),
        warnings: split.warnings.clone(),
        boxes: g.boxes.clone(),
        w: g.w,
        h: g.h,
        touches: g.touches.iter().map(dir_names).collect(),
        plus: g.state.as_ref().map(|s| s.plus.clone()),
        minus: g.state.as_ref().map(|s| s.minus.clone()),
        shape: g.state.as_ref().map(|s| s.shape.clone()),
        plan: split.plan.clone(),
        ports: split.ports,
        partition_cost: p.map(|p| p.cost),
        partition_ports: p.map(|p| p.ports),
        greedy_cost: p.map(|p| p.greedy_cost),
        greedy_ports: p.map(|p| p.greedy_ports),
    };
    Ok(serde_json::to_string_pretty(&s)?)
}

/// A split from split.json's text.
pub fn split_from_json(text: &str) -> Result<Split> {
    let s: SSplit = serde_json::from_str(text)?;
    let state = match (s.plus, s.minus, s.shape) {
        (Some(plus), Some(minus), Some(shape)) => Some(FpState { plus, minus, shape }),
        _ => None,
    };
    let touches = s
        .touches
        .iter()
        .map(|t| {
            let mut set = DirSet::default();
            for n in t {
                set.insert(Dir::try_from_name(n).ok_or_else(|| anyhow!("unknown side {n}"))?);
            }
            Ok(set)
        })
        .collect::<Result<Vec<_>>>()?;
    let geometry = BlockGeometry { boxes: s.boxes, w: s.w, h: s.h, touches, state };
    let links = s
        .links
        .iter()
        .map(|l| {
            Ok(Link {
                id: l.id,
                item: l.item.clone(),
                rate: l.rate,
                from: l.from,
                to: l.to,
                fluid: l.fluid,
                routed: l.routed,
                from_side: side(&l.from_side)?,
                to_side: side(&l.to_side)?,
                pair: (l.pair >= 0).then_some(l.pair as usize),
                local: false,
                bot: false,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let partition = s.partition_cost.map(|cost| Partition {
        blocks: s.blocks.clone(),
        cost,
        ports: s.partition_ports.unwrap_or(0),
        greedy_cost: s.greedy_cost.unwrap_or(0.0),
        greedy_ports: s.greedy_ports.unwrap_or(0),
        candidates: vec![s.blocks.clone()],
    });
    Ok(Split { blocks: s.blocks, links, warnings: s.warnings, geometry, plan: s.plan, partition, ports: s.ports })
}

/// Saves the job and the split, and removes block layouts of an earlier split.
pub fn save_split(out: &Path, config: &RunConfiguration, split: &Split) -> Result<()> {
    let d = dir_of(out)?;
    std::fs::write(d.join("job.json"), serde_json::to_string_pretty(config)?)?;
    for e in std::fs::read_dir(&d)? {
        let e = e?;
        if e.file_name().to_string_lossy().starts_with("block_") {
            std::fs::remove_file(e.path())?;
        }
    }
    std::fs::write(d.join("split.json"), split_json(split)?)?;
    Ok(())
}

fn port_of_source(s: &SourceSpec) -> SPort {
    SPort {
        x: s.tile.x,
        y: s.tile.y,
        item: s.item.clone(),
        rate: s.rate,
        fluid: s.fluid,
        lane: s.lane,
        port: s.port,
        local: false,
        bot: false,
        sink_x: None,
        sink_y: None,
        requester: s.requester,
    }
}

fn port_of_output(o: &OutputSpec) -> SPort {
    SPort {
        x: o.tile.x,
        y: o.tile.y,
        item: o.item.clone(),
        rate: o.rate,
        fluid: o.fluid,
        lane: -1,
        port: o.port,
        local: o.local,
        bot: o.bot,
        sink_x: o.sink.map(|t| t.x),
        sink_y: o.sink.map(|t| t.y),
        requester: false,
    }
}

/// A block's layouts as block_<n>.json holds them. Each must have its layout and placement.
pub fn block_json(layouts: &[impl std::borrow::Borrow<TrialResult>]) -> Result<String> {
    let ls = layouts
        .iter()
        .map(|r| {
            let r = r.borrow();
            let l = r.layout.as_ref().ok_or_else(|| anyhow!("a block result without a layout"))?;
            let p = r.placement.as_ref().ok_or_else(|| anyhow!("a block result without a placement"))?;
            Ok(SLayout {
                w: r.w,
                h: r.h,
                score: r.score,
                seed: r.seed,
                entities: l
                    .entities
                    .iter()
                    .map(|e| SEntity {
                        name: e.name.clone(),
                        kind: e.kind.name().to_string(),
                        x: e.x,
                        y: e.y,
                        dir: e.dir.name().to_string(),
                        recipe: e.recipe.clone(),
                        item: e.item.clone(),
                        fluid: e.fluid.clone(),
                        net: e.net,
                        mirror: e.mirror,
                        drain: e.drain,
                        w: e.w,
                        h: e.h,
                        modules: e.modules.clone(),
                        blacklist: e.blacklist.clone(),
                        whitelist: e.whitelist.clone(),
                        request: e.request,
                        read_belt: e.read_belt,
                        bar: e.bar,
                    })
                    .collect(),
                machines: p
                    .machines
                    .iter()
                    .map(|m| SMachine { id: m.id, x: m.x, y: m.y, rot: m.rot.name().to_string(), mirror: m.mirror })
                    .collect(),
                sources: r.sources.iter().map(port_of_source).collect(),
                outputs: r.outputs.iter().map(port_of_output).collect(),
                notes: r.notes.iter().filter(|n| *n != RESUMED).cloned().collect(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(serde_json::to_string_pretty(&ls)?)
}

/// The note a layout read back from a file ends with.
const RESUMED: &str = "resumed";

/// A block's layouts from block_<n>.json's text, as finished trial results (their saved notes, then "resumed").
pub fn block_from_json(text: &str) -> Result<Vec<TrialResult>> {
    let ls: Vec<SLayout> = serde_json::from_str(text)?;
    ls.into_iter()
        .map(|l| {
            let entities = l
                .entities
                .into_iter()
                .map(|e| {
                    let kind = Kind::try_from_name(&e.kind).ok_or_else(|| anyhow!("unknown kind {}", e.kind))?;
                    let dir = Dir::try_from_name(&e.dir).ok_or_else(|| anyhow!("unknown direction {}", e.dir))?;
                    Ok(PlacedEntity {
                        recipe: e.recipe,
                        item: e.item,
                        fluid: e.fluid,
                        net: e.net,
                        mirror: e.mirror,
                        drain: e.drain,
                        w: e.w,
                        h: e.h,
                        modules: e.modules,
                        blacklist: e.blacklist,
                        whitelist: e.whitelist,
                        request: e.request,
                        read_belt: e.read_belt,
                        bar: e.bar,
                        ..PlacedEntity::new(e.name, kind, e.x, e.y, dir)
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let machines = l
                .machines
                .iter()
                .map(|m| {
                    let rot = Dir::try_from_name(&m.rot).ok_or_else(|| anyhow!("unknown direction {}", m.rot))?;
                    Ok(PlacedMachine { id: m.id, x: m.x, y: m.y, rot, mirror: m.mirror })
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(TrialResult {
                success: true,
                w: l.w,
                h: l.h,
                seed: l.seed,
                layout: Some(Layout::new(l.w, l.h, entities)),
                placement: Some(Placement { w: l.w, h: l.h, machines }),
                errors: vec![],
                route: None,
                score: l.score,
                stage: "ok".into(),
                anneal_t0: 0.0,
                millis: 0,
                notes: l.notes.iter().cloned().chain([RESUMED.to_string()]).collect(),
                sources: l
                    .sources
                    .iter()
                    .map(|s| SourceSpec {
                        tile: Tile::new(s.x, s.y),
                        item: s.item.clone(),
                        rate: s.rate,
                        fluid: s.fluid,
                        lane: s.lane,
                        port: s.port,
                        requester: s.requester,
                    })
                    .collect(),
                outputs: l
                    .outputs
                    .iter()
                    .map(|o| OutputSpec {
                        tile: Tile::new(o.x, o.y),
                        item: o.item.clone(),
                        rate: o.rate,
                        fluid: o.fluid,
                        port: o.port,
                        local: o.local,
                        sink: match (o.sink_x, o.sink_y) {
                            (Some(x), Some(y)) => Some(Tile::new(x, y)),
                            _ => None,
                        },
                        bot: o.bot,
                    })
                    .collect(),
                summary: None,
                heat_ports: vec![],
            })
        })
        .collect()
}

/// Saves every layout block [b] has (the first is the one its search found; reshaped ones follow).
pub fn save_block(out: &Path, b: usize, layouts: &[impl std::borrow::Borrow<TrialResult>]) -> Result<()> {
    std::fs::write(dir_of(out)?.join(format!("block_{}.json", b + 1)), block_json(layouts)?)?;
    Ok(())
}

/// Saves a whole state: the split and every block's layouts (after a merge renumbers the blocks).
pub fn save_all(
    out: &Path,
    config: &RunConfiguration,
    split: &Split,
    variants: &[Vec<impl std::borrow::Borrow<TrialResult>>],
) -> Result<()> {
    save_split(out, config, split)?;
    for (b, vs) in variants.iter().enumerate() {
        save_block(out, b, vs)?;
    }
    Ok(())
}

/// The job a run in [out] was started with, or none.
pub fn saved_job(out: &Path) -> Result<Option<RunConfiguration>> {
    let f = out.join("resume/job.json");
    if !f.exists() {
        return Ok(None);
    }
    Ok(Some(RunConfiguration::parse(&std::fs::read_to_string(f)?)?))
}

/// Machines per recipe: a saved split fits a plan when these match.
pub fn recipe_counts(p: &ProductionPlan) -> IndexMap<String, usize> {
    let mut m = IndexMap::new();
    for inst in &p.machines {
        *m.entry(inst.recipe.clone()).or_insert(0) += 1;
    }
    m
}

/// Whether a saved split's plan is of the job's [plan]: the same recipes, each with at least as many machines (the
/// split may add machines so that the belts out of a block get whole machines, see blocks::whole_machines).
pub fn split_fits(saved: &ProductionPlan, plan: &ProductionPlan) -> bool {
    let a = recipe_counts(saved);
    let b = recipe_counts(plan);
    a.keys().collect::<HashSet<_>>() == b.keys().collect::<HashSet<_>>()
        && b.iter().all(|(r, n)| a.get(r).copied().unwrap_or(0) >= *n)
}

/// The split saved in [out], or none.
pub fn load_split(out: &Path) -> Result<Option<Split>> {
    let f = out.join("resume/split.json");
    if !f.exists() {
        return Ok(None);
    }
    Ok(Some(split_from_json(&std::fs::read_to_string(f)?)?))
}

/// Why a run in [out] cannot be resumed for [plan] (the job's plan before the split), or none when it can.
pub fn resume_problem(out: &Path, plan: &ProductionPlan) -> Option<String> {
    if !out.is_dir() {
        return Some(format!("{} does not exist", out.display()));
    }
    let saved = match load_split(out) {
        Err(e) => return Some(format!("{}/resume/split.json cannot be read ({e})", out.display())),
        Ok(None) => {
            return Some(format!(
                "nothing saved in {}/resume (only a factory of blocks saves its split and blocks there, from its split on)",
                out.display()
            ))
        }
        Ok(Some(s)) => s,
    };
    if !split_fits(&saved.plan, plan) {
        let a = recipe_counts(&saved.plan);
        let b = recipe_counts(plan);
        let mut keys: Vec<&String> = a.keys().collect();
        keys.extend(b.keys().filter(|k| !a.contains_key(*k)));
        let diff: Vec<String> = keys
            .into_iter()
            .filter(|k| a.get(*k) != b.get(*k))
            .take(4)
            .map(|k| format!("{k} {} -> {}", a.get(k).copied().unwrap_or(0), b.get(k).copied().unwrap_or(0)))
            .collect();
        return Some(format!(
            "the job's plan changed since that run (machines: {}); a resumed run keeps the old split, so start afresh instead",
            diff.join(", ")
        ));
    }
    None
}

/// The layouts saved for block [b] in [out] (empty if none).
pub fn load_block(out: &Path, b: usize) -> Result<Vec<TrialResult>> {
    let f = out.join(format!("resume/block_{}.json", b + 1));
    if !f.exists() {
        return Ok(vec![]);
    }
    block_from_json(&std::fs::read_to_string(&f)?).with_context(|| format!("reading {}", f.display()))
}

/// Why layout [r] of block [bp] cannot be stitched, or none: it leaves out a port between blocks, or a lane pair's
/// port has another port right beside it (where the pair's two belts may have to join). Layouts saved by older
/// versions can be like that; the search (search::trial::crowded_lane_pair) and templates no longer make them.
pub fn unstitchable(bp: &BlockPlan, r: &TrialResult) -> Option<String> {
    let missing = missing_link_ports(&bp.plan, &r.sources, &r.outputs);
    if !missing.is_empty() {
        let ps: Vec<String> = missing
            .iter()
            .map(|p| {
                let link = bp.link_of_port.get(&(p.id as usize)).map_or("null".to_string(), |l| l.to_string());
                format!("{} {} (link {link})", p.item, if p.output { "output" } else { "input" })
            })
            .collect();
        return Some(format!("missing its {}", ps.join(", ")));
    }
    // A port on a side its block's plan no longer gives it: the split moved it (a local sink off a side its block keeps
    // to the factory's edge, where its chest or void would stand outside the factory).
    let on_side = |t: Tile, edge: &str| match edge {
        "north" => t.y <= 0,
        "south" => t.y >= r.h - 1,
        "west" => t.x <= 0,
        "east" => t.x >= r.w - 1,
        _ => true,
    };
    let ends = r.outputs.iter().map(|o| (o.port, o.tile)).chain(r.sources.iter().map(|s| (s.port, s.tile)));
    for (port, t) in ends {
        let Some(p) = usize::try_from(port).ok().and_then(|i| bp.plan.ports.get(i)) else { continue };
        let free = |s: &crate::config::ConfigSource| {
            s.edge.is_none() || s.edge.as_deref() == Some("any") || s.x.is_some()
        };
        if p.specs.is_empty() || p.specs.iter().any(free) {
            continue;
        }
        if !p.specs.iter().any(|s| on_side(t, s.edge.as_deref().unwrap_or(""))) {
            let edges: Vec<&str> = p.specs.iter().map(|s| s.edge.as_deref().unwrap_or("")).collect();
            return Some(format!("its {} port is off the side its plan gives it ({})", p.item, edges.join(", ")));
        }
    }
    let port_of = |i: i32| usize::try_from(i).ok().and_then(|i| bp.plan.ports.get(i));
    // Ports whose end belongs to the block (route::with_port_ends) and that have none: laid out before ends did.
    if let Some(o) = r.outputs.iter().find(|o| port_of(o.port).is_some_and(|p| p.end != "edge") && !o.local) {
        return Some(format!("its {} port has no end ({})", o.item, bp.plan.ports[o.port as usize].end));
    }
    if let Some(s) = r.sources.iter().find(|s| port_of(s.port).is_some_and(|p| p.end == "requester") && !s.requester) {
        return Some(format!("its {} port has no requester", s.item));
    }
    if let Some(s) = crowded_lane_pair(&r.sources, &r.outputs) {
        return Some(format!("a port beside its {} lane pair's port", s.item));
    }
    if let Some(l) = &r.layout {
        if let Some(why) = walled_port(&l.entities, &r.sources, &r.outputs, &bp.plan, r.w, r.h) {
            return Some(why);
        }
    }
    None
}

/// Why resumed layout [r] of a block (of [plan]) would lock up in game, or none: a machine that gives back what it
/// takes fed back from a shared belt (see validate's DEADLOCK), which older versions of the router made. Its own
/// return loops and sushi loops are gated first (route::add_loop_gates, add_sushi_gates), as the search and the
/// factory gate them.
pub fn deadlock_of(data: &RootData, config: &RunConfiguration, plan: &ProductionPlan, r: &TrialResult) -> Option<String> {
    let lay = r.layout.as_ref()?;
    let placement = r.placement.as_ref()?;
    let mixed: HashSet<&String> = plan.mixed.values().chain(plan.sushi.values()).collect();
    let g = add_loop_gates(&lay.entities, &lay.circuit_wires, |n: i32| {
        usize::try_from(n).ok().and_then(|i| plan.nets.get(i)).map(|x| x.item.clone()).filter(|i| !mixed.contains(i))
    });
    let g = add_sushi_gates(&g.entities, &g.circuit_wires, plan);
    let spec = validation_spec(data, plan, config, placement, &r.sources, false, &HashSet::new(), &r.outputs);
    let layout = Layout { circuit_wires: g.circuit_wires, ..Layout::new(lay.w, lay.h, g.entities) };
    validate(&layout, &spec)
        .into_iter()
        .find(|e| e.type_ == ErrorType::Deadlock)
        .map(|e| format!("would lock up in game: {} (at {})", e.message, e.tile))
}
