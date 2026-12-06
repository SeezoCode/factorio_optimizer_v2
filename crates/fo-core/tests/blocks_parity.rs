//! Parity of the block pieces with the Kotlin version (tests/golden/blocks.json.gz, written by
//! tests/golden/src/BlocksDump.java): turned tiles and layouts, compaction, global routing and floorplans, each call
//! with its arguments and the Kotlin result. Global routes' paths are compared as a map (by link id); a global route
//! that differs on purpose (equally cheap cells leave the search in the order they were pushed, not in Java's heap
//! order) passes while it routes as blessed (common::Blessed, tests/golden/blessed/blocks_parity.json).

mod common;

use common::kotlin::*;
use fo_core::blocks::{
    clashes, compact_layout, global_route, soft_shapes, split_by_guides, turn_layout, turn_tile, CoarseLink, DirSet, Floorplanner, FpBlock, FpNet,
    FpParams, FpPlan, FpShape, FpState,
};
use fo_core::data::load_root_data;
use fo_core::geom::{Dir, GroundTile, Layout, Rect, Tile};
use fo_core::search::TrialResult;
use fo_core::validate::{ErrorType, ValidationError};
use serde_json::Value;
use std::collections::HashMap;

fn rect(v: &Value) -> Rect {
    Rect::new(int(&v["x"]), int(&v["y"]), int(&v["w"]), int(&v["h"]))
}
fn dirs(v: &Value) -> DirSet {
    v.as_array().unwrap().iter().map(|d| Dir::from_name(d.as_str().unwrap())).collect()
}
fn ground(v: &Value) -> Vec<GroundTile> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|g| GroundTile { name: g["name"].as_str().unwrap().to_string(), x: int(&g["x"]), y: int(&g["y"]) })
        .collect()
}
fn usizes(v: &Value) -> Vec<usize> {
    ints(v).into_iter().map(|x| x as usize).collect()
}

fn layout(v: &Value) -> Layout {
    Layout {
        w: int(&v["w"]),
        h: int(&v["h"]),
        entities: v["entities"].as_array().unwrap().iter().map(entity).collect(),
        wires: v["wires"].as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize)).collect(),
        label: v["label"].as_str().unwrap().to_string(),
        tiles: ground(&v["tiles"]),
        circuit_wires: v["circuitWires"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize, int(&p["third"])))
            .collect(),
    }
}

/// A trial result as the dump writes it (its routing run left out: turning drops it).
fn trial(v: &Value) -> TrialResult {
    TrialResult {
        success: v["success"].as_bool().unwrap(),
        w: int(&v["w"]),
        h: int(&v["h"]),
        seed: v["seed"].as_i64().unwrap(),
        layout: if v["layout"].is_null() { None } else { Some(layout(&v["layout"])) },
        placement: if v["placement"].is_null() { None } else { Some(placement(&v["placement"])) },
        errors: v["errors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| ValidationError {
                type_: ErrorType::from_name(e["type"].as_str().unwrap()).unwrap(),
                tile: tile(&e["tile"]),
                message: e["message"].as_str().unwrap().to_string(),
            })
            .collect(),
        route: None,
        score: num(&v["score"]),
        stage: v["stage"].as_str().unwrap().to_string(),
        anneal_t0: num(&v["annealT0"]),
        millis: 0,
        notes: strs(&v["notes"]).unwrap(),
        sources: v["sources"].as_array().unwrap().iter().map(source).collect(),
        outputs: v["outputs"].as_array().unwrap().iter().map(output).collect(),
        summary: None,
        heat_ports: tiles(&v["heatPorts"]),
    }
}

fn same<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: T, ours: T) -> Option<String> {
    (kotlin != ours).then(|| format!("{}: {:?} vs Kotlin's {:?}", what, ours, kotlin))
}

fn trial_diff(k: &TrialResult, r: &TrialResult) -> Option<String> {
    let (kl, rl) = (k.layout.as_ref().unwrap(), r.layout.as_ref().unwrap());
    same("box", (k.w, k.h), (r.w, r.h))
        .or_else(|| list_diff("entities", &kl.entities, &rl.entities))
        .or_else(|| same("layout box", (kl.w, kl.h), (rl.w, rl.h)))
        .or_else(|| list_diff("wires", &kl.wires, &rl.wires))
        .or_else(|| same("label", &kl.label, &rl.label))
        .or_else(|| list_diff("ground", &kl.tiles, &rl.tiles))
        .or_else(|| list_diff("circuit wires", &kl.circuit_wires, &rl.circuit_wires))
        .or_else(|| same("placement", &k.placement, &r.placement))
        .or_else(|| list_diff("sources", &k.sources, &r.sources))
        .or_else(|| list_diff("outputs", &k.outputs, &r.outputs))
        .or_else(|| same("rest", (k.seed, k.score, &k.stage, k.anneal_t0, &k.notes, &k.heat_ports), (r.seed, r.score, &r.stage, r.anneal_t0, &r.notes, &r.heat_ports)))
}

fn shape(v: &Value) -> FpShape {
    let pins: HashMap<i32, Tile> = v["pins"]["$map"].as_array().unwrap().iter().map(|e| (int(&e[0]), tile(&e[1]))).collect();
    FpShape { w: int(&v["w"]), h: int(&v["h"]), pins, rot: int(&v["rot"]) }
}

fn floorplanner(a: &Value) -> Floorplanner {
    let blocks: Vec<FpBlock> = a["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| {
            let p = ints(&b["pad"]);
            FpBlock::new(b["shapes"].as_array().unwrap().iter().map(shape).collect(), [p[0], p[1], p[2], p[3]], dirs(&b["touch"]))
        })
        .collect();
    let nets: Vec<FpNet> = a["nets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| FpNet {
            pins: n["pins"].as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]))).collect(),
            edges: dirs(&n["edges"]),
            weight: num(&n["weight"]),
        })
        .collect();
    let p = &a["params"];
    let params = FpParams {
        aspect: num(&p["aspect"]),
        aspect_weight: num(&p["aspectWeight"]),
        wire_weight: num(&p["wireWeight"]),
        seed: p["seed"].as_i64().unwrap(),
        restarts: int(&p["restarts"]) as usize,
        moves_per_block: int(&p["movesPerBlock"]),
    };
    Floorplanner::new(blocks, nets, params)
}

fn state(v: &Value) -> FpState {
    FpState { plus: usizes(&v["plus"]), minus: usizes(&v["minus"]), shape: usizes(&v["shape"]) }
}

fn plan_diff(k: &Value, p: &FpPlan) -> Option<String> {
    let boxes: Vec<Rect> = k["boxes"].as_array().unwrap().iter().map(rect).collect();
    let touches: Vec<DirSet> = k["touches"].as_array().unwrap().iter().map(dirs).collect();
    same("state", state(&k["state"]), p.state.clone())
        .or_else(|| list_diff("boxes", &boxes, &p.boxes))
        .or_else(|| same("size", (int(&k["w"]), int(&k["h"])), (p.w, p.h)))
        .or_else(|| same("cost", num(&k["cost"]), p.cost))
        .or_else(|| same("wire", num(&k["wire"]), p.wire))
        .or_else(|| same("violations", int(&k["violations"]), p.violations))
        .or_else(|| list_diff("touches", &touches, &p.touches))
}

/// How the call differs from Kotlin's, and for calls that may be blessed, a digest of our result.
fn check(c: &Value, games: &mut HashMap<String, ()>, ours: &mut Option<String>) -> Option<String> {
    let a = &c["args"];
    let k = &c["result"];
    let fname = c["fn"].as_str().unwrap();
    if let Some(g) = a.get("game") {
        let d = g["data"].as_str().unwrap().to_string();
        // The game tables in use are the ones loaded last.
        if games.len() != 1 || !games.contains_key(&d) {
            load_root_data(&d).expect("game data");
            games.clear();
            games.insert(d, ());
        }
    }
    match fname {
        "turnTile" => {
            let ours: Vec<Tile> = tiles(&a["tiles"]).into_iter().map(|t| turn_tile(t, int(&a["w"]), int(&a["h"]), int(&a["r"]))).collect();
            list_diff("tiles", &tiles(k), &ours)
        }
        "turnLayout" => trial_diff(&trial(k), &turn_layout(&trial(&a["trial"]), int(&a["r"]))),
        "compactLayout" => {
            let es: Vec<_> = a["entities"].as_array().unwrap().iter().map(entity).collect();
            let (w, h) = (int(&a["w"]), int(&a["h"]));
            let r = compact_layout(&es, &ground(&a["tiles"]), w, h);
            let ke: Vec<_> = k["entities"].as_array().unwrap().iter().map(entity).collect();
            let xs: Vec<i32> = (-2..w + 2).map(|x| r.x(x)).collect();
            let ys: Vec<i32> = (-2..h + 2).map(|y| r.y(y)).collect();
            list_diff("entities", &ke, &r.entities)
                .or_else(|| list_diff("tiles", &ground(&k["tiles"]), &r.tiles))
                .or_else(|| same("size", (int(&k["w"]), int(&k["h"]), int(&k["rows"]), int(&k["cols"])), (r.w, r.h, r.rows_removed, r.cols_removed)))
                .or_else(|| list_diff("x map", &ints(&k["map"]["xs"]), &xs))
                .or_else(|| list_diff("y map", &ints(&k["map"]["ys"]), &ys))
        }
        "globalRoute" => {
            let blocked: Vec<Rect> = a["blocked"].as_array().unwrap().iter().map(rect).collect();
            let links: Vec<CoarseLink> = a["links"]
                .as_array()
                .unwrap()
                .iter()
                .map(|l| CoarseLink {
                    id: int(&l["id"]),
                    from: tile(&l["from"]),
                    to: if l["to"].is_null() { None } else { Some(tile(&l["to"])) },
                    edges: dirs(&l["edges"]).iter().collect(),
                })
                .collect();
            let r = global_route(int(&a["w"]), int(&a["h"]), &blocked, &links, int(&a["cell"]), int(&a["rounds"]));
            let overflow: Vec<(Tile, i32)> =
                k["overflow"].as_array().unwrap().iter().map(|p| (tile(&p["first"]), int(&p["second"]))).collect();
            *ours = Some(common::digest_of(&r));
            let mut paths: Vec<(i32, Vec<Tile>)> =
                k["paths"]["$map"].as_array().unwrap().iter().map(|e| (int(&e[0]), tiles(&e[1]))).collect();
            paths.sort_by_key(|p| p.0);
            let mut ours_paths: Vec<(i32, Vec<Tile>)> = r.paths.iter().map(|(id, p)| (*id, p.clone())).collect();
            ours_paths.sort_by_key(|p| p.0);
            list_diff("overflow", &overflow, &r.overflow)
                .or_else(|| same("rounds", (int(&k["rounds"]), int(&k["routed"]) as usize, int(&k["cell"])), (r.rounds, r.routed, r.cell)))
                .or_else(|| list_diff("unreachable", &ints(&k["unreachable"]), &r.unreachable))
                .or_else(|| list_diff("paths", &paths, &ours_paths))
        }
        "optimise" => {
            let fp = floorplanner(a);
            let start = if a["start"].is_null() { None } else { Some(state(&a["start"])) };
            plan_diff(k, &fp.optimise(start.as_ref()))
        }
        "pack" | "critical" => {
            let fp = floorplanner(a);
            let pads: Vec<[i32; 4]> = a["pads"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| {
                    let p = ints(p);
                    [p[0], p[1], p[2], p[3]]
                })
                .collect();
            let s = state(&a["state"]);
            if fname == "pack" {
                plan_diff(k, &fp.pack(&s, Some(&pads)))
            } else {
                let (x, y) = fp.critical(&s, &pads);
                same("critical", (usizes(&k["first"]), usizes(&k["second"])), (x, y))
            }
        }
        "softShapes" => {
            let ks: Vec<FpShape> = k.as_array().unwrap().iter().map(shape).collect();
            list_diff("shapes", &ks, &soft_shapes(num(&a["area"])))
        }
        "splitByGuides" => {
            let guides: HashMap<i32, Vec<Tile>> =
                a["guides"]["$map"].as_array().unwrap().iter().map(|e| (int(&e[0]), tiles(&e[1]))).collect();
            let ks: Vec<Vec<i32>> = k.as_array().unwrap().iter().map(ints).collect();
            list_diff("groups", &ks, &split_by_guides(&ints(&a["ids"]), &guides, int(&a["k"]) as usize))
        }
        "clashes" => {
            let es: Vec<_> = a["entities"].as_array().unwrap().iter().map(entity).collect();
            let mut why = vec![];
            let (nets, ts) = clashes(&es, Some(&mut why));
            let nets: Vec<i32> = nets.iter().copied().collect();
            list_diff("nets", &ints(&k["nets"]), &nets)
                .or_else(|| list_diff("tiles", &tiles(&k["tiles"]), &ts))
                .or_else(|| list_diff("why", &strs(&k["why"]).unwrap_or_default(), &why))
        }
        f => Some(format!("unknown function {}", f)),
    }
    .map(|d| format!("{}: {}", fname, d))
}

#[test]
fn block_pieces_match_kotlin() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            std::env::set_current_dir(common::root()).expect("cd to the repository");
            let g = common::golden("blocks.json.gz");
            let mut games = HashMap::new();
            let mut counts: indexmap::IndexMap<String, (usize, usize)> = indexmap::IndexMap::new();
            let mut failures = vec![];
            let mut blessed = common::Blessed::load("blocks_parity");
            for (i, c) in g.as_array().unwrap().iter().enumerate() {
                let f = c["fn"].as_str().unwrap().to_string();
                let mut ours: Option<String> = None;
                let mut d = check(c, &mut games, &mut ours);
                if let Some(digest) = ours {
                    d = blessed.check(&format!("call {} {}", i, f), d, digest);
                }
                let e = counts.entry(f).or_default();
                e.0 += 1;
                match d {
                    None => e.1 += 1,
                    Some(d) => {
                        eprintln!("  call {}: {}", i, d);
                        failures.push(d);
                    }
                }
            }
            blessed.save();
            for (f, (n, ok)) in &counts {
                eprintln!("{}: {}/{} identical or blessed", f, ok, n);
            }
            assert!(failures.is_empty(), "{} failures", failures.len());
        })
        .unwrap()
        .join()
        .unwrap();
}
