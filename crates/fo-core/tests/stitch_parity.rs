//! Parity with the Kotlin version's stitching (src/main/kotlin/blocks/Factory.kt): the goldens of StitchDump.java
//! (tests/golden/stitch.json.gz) over small factories of blocks (tests/golden/jobs_stitch). Each case's split and
//! block layouts come from the Kotlin run, in its resume format (blocks::resume); from there everything is ours:
//!
//! - the split's local sinks and robot links, the block plans;
//! - the floorplan input (blocks: shapes with their pins and turns, pads, edges to touch; nets);
//! - each floorplan try as a [Stitching], one after another on one thread: start (route, widen where it fails, give
//!   back padding), then for the first try squeeze and two reshuffles. Every stitch routed is compared in order (its
//!   arrangement; the stitched factory entity by entity with its ports, block boxes and tile notes; or the trouble
//!   tiles, why, edges and lane pairs), and every line said, word for word (times taken out);
//! - finish_factory of the smallest stitched factories: the whole layout, validation errors, notes, ports;
//! - for cases marked so, the whole assemble_factory (one thread; no deadline reached).
//!
//! The router's endgame runs untimed, as the goldens were taken.
//!
//! A try stops at its first difference; the later tries, the finished factories and the assembly still run. A case
//! that differs on purpose (its router breaks a tie differently from Kotlin's) passes while everything it ran comes out
//! as blessed (common::Blessed, tests/golden/blessed/stitch_parity.json).

mod common;
use common::kotlin::{entity, int, list_diff, num, output, source, tile, tiles};
use fo_core::blocks::{
    assemble_factory, block_from_json, block_plan_of, floorplan_input, split_from_json, with_bot_links, with_local_sinks,
    Arrangement, AssembleContext, BlockPlan, DirSet, Factory, FpParams, FpState, StitchAttempt, Stitched, Stitching,
};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::data::loader::fluid_void;
use fo_core::geom::{Dir, PlacedEntity, Rect, Tile};
use fo_core::plan::{prepare, ProductionPlan};
use fo_core::power::harness::has_overflow_valve;
use fo_core::search::TrialResult;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// [line] with every time in seconds ("1.2 s", "3 s") as "_ s".
fn untimed(line: &str) -> String {
    let b = line.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.')) {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.') {
                j += 1;
            }
            let s_after = b.get(j) == Some(&b' ') && b.get(j + 1) == Some(&b's') && !b.get(j + 2).is_some_and(|c| c.is_ascii_alphanumeric());
            if s_after {
                out.push('_');
                i = j;
                continue;
            }
            out.push_str(&line[i..j]);
            i = j;
            continue;
        }
        let c = line[i..].chars().next().unwrap();
        out.push(c);
        i += c.len_utf8();
    }
    out
}

fn rect(v: &Value) -> Rect {
    Rect::new(int(&v["x"]), int(&v["y"]), int(&v["w"]), int(&v["h"]))
}
fn rects(v: &Value) -> Vec<Rect> {
    v.as_array().unwrap().iter().map(rect).collect()
}
fn usizes(v: &Value) -> Vec<usize> {
    v.as_array().unwrap().iter().map(|x| x.as_u64().unwrap() as usize).collect()
}
fn i32s(v: &Value) -> Vec<i32> {
    v.as_array().unwrap().iter().map(int).collect()
}
fn dirs(v: &Value) -> Vec<Dir> {
    v.as_array().unwrap().iter().map(|d| Dir::from_name(d.as_str().unwrap())).collect()
}
fn dir_set(v: &Value) -> DirSet {
    let mut s = DirSet::default();
    for d in dirs(v) {
        s.insert(d);
    }
    s
}
fn state(v: &Value) -> Option<FpState> {
    if v.is_null() {
        return None;
    }
    Some(FpState { plus: usizes(&v["plus"]), minus: usizes(&v["minus"]), shape: usizes(&v["shape"]) })
}
/// A Kotlin map ({"$map": [[k, v], ...]}) as pairs.
fn map_pairs(v: &Value) -> Vec<(Value, Value)> {
    v["$map"].as_array().unwrap().iter().map(|e| (e[0].clone(), e[1].clone())).collect()
}

fn same<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: T, ours: T) -> Option<String> {
    (kotlin != ours).then(|| format!("{what}: Kotlin {kotlin:?}, ours {ours:?}"))
}

fn arrangement_diff(k: &Value, a: &Arrangement) -> Option<String> {
    same("boxes", rects(&k["boxes"]), a.boxes.clone())
        .or_else(|| same("reserved", rects(&k["reserved"]), a.reserved.clone()))
        .or_else(|| same("size", (int(&k["w"]), int(&k["h"])), (a.w, a.h)))
        .or_else(|| same("shapes", usizes(&k["shape"]), a.shape.clone()))
        .or_else(|| same("turns", i32s(&k["rot"]), a.rot.clone()))
}

fn entities_diff(what: &str, k: &Value, ours: &[PlacedEntity]) -> Option<String> {
    let ke: Vec<PlacedEntity> = k.as_array().unwrap().iter().map(entity).collect();
    list_diff(what, &ke, ours)
}

fn stitched_diff(k: &Value, s: &Stitched) -> Option<String> {
    same("stitched size", (int(&k["w"]), int(&k["h"])), (s.w, s.h))
        .or_else(|| entities_diff("stitched entities", &k["entities"], &s.entities))
        .or_else(|| {
            let km: Vec<(i32, i32, i32, String, bool)> = k["machines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| (int(&m["id"]), int(&m["x"]), int(&m["y"]), m["rot"].as_str().unwrap().to_string(), m["mirror"].as_bool().unwrap()))
                .collect();
            let om: Vec<(i32, i32, i32, String, bool)> =
                s.machines.iter().map(|m| (m.id, m.x, m.y, m.rot.name().to_string(), m.mirror)).collect();
            list_diff("stitched machines", &km, &om)
        })
        .or_else(|| list_diff("stitched sources", &k["sources"].as_array().unwrap().iter().map(source).collect::<Vec<_>>(), &s.sources))
        .or_else(|| list_diff("stitched outputs", &k["outputs"].as_array().unwrap().iter().map(output).collect::<Vec<_>>(), &s.outputs))
        .or_else(|| same("block rects", rects(&k["blockRects"]), s.block_rects.clone()))
        .or_else(|| same("reserved rects", rects(&k["reservedRects"]), s.reserved_rects.clone()))
        .or_else(|| same("block turns", i32s(&k["rot"]), s.rot.clone()))
        .or_else(|| {
            let kn: HashMap<Tile, Vec<String>> = map_pairs(&k["tileNotes"])
                .into_iter()
                .map(|(t, ns)| (tile(&t), ns.as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect()))
                .collect();
            if kn == s.tile_notes {
                return None;
            }
            let mut keys: Vec<&Tile> = kn.keys().chain(s.tile_notes.keys()).collect();
            keys.sort_by_key(|t| (t.y, t.x));
            keys.dedup();
            keys.into_iter()
                .find(|t| kn.get(t) != s.tile_notes.get(t))
                .map(|t| format!("tile notes at {t}: Kotlin {:?}, ours {:?}", kn.get(t), s.tile_notes.get(t)))
        })
}

fn attempt_diff(k: &Value, arr: &Arrangement, r: &StitchAttempt) -> Option<String> {
    if let Some(d) = arrangement_diff(&k["arr"], arr) {
        return Some(format!("arrangement {d}"));
    }
    match (k["stitched"].is_null(), &r.stitched) {
        (true, Some(_)) => return Some(format!("Kotlin did not route ({}), ours did", k["why"].as_str().unwrap())),
        (false, None) => return Some(format!("Kotlin routed, ours did not ({})", r.why)),
        (false, Some(s)) => {
            if let Some(d) = stitched_diff(&k["stitched"], s) {
                return Some(d);
            }
        }
        (true, None) => {}
    }
    same("why", k["why"].as_str().unwrap().to_string(), r.why.clone())
        .or_else(|| list_diff("trouble", &tiles(&k["trouble"]), &r.trouble))
        .or_else(|| same("edges", dirs(&k["edges"]), r.edges.iter().copied().collect()))
        .or_else(|| same("lane pairs", usizes(&k["badPairs"]), r.bad_pairs.iter().copied().collect()))
}

/// What a stitching said and routed, in order.
enum Event {
    Say(String),
    Attempt(Box<Arrangement>, Box<StitchAttempt>),
}

/// [s] as compared with Kotlin's, for a digest: the block layouts are the inputs and left out, the tile notes sorted.
fn add_stitched(dg: &mut common::Digest, s: &Stitched) {
    let mut notes: Vec<(&Tile, &Vec<String>)> = s.tile_notes.iter().collect();
    notes.sort_by_key(|(t, _)| (t.y, t.x));
    dg.add_debug(&(
        s.w,
        s.h,
        &s.entities,
        &s.machines,
        &s.sources,
        &s.outputs,
        &s.block_rects,
        &s.reserved_rects,
        &s.rot,
        notes,
    ));
}

/// [events] for a digest: lines without their times, stitches as compared with Kotlin's.
fn add_events(dg: &mut common::Digest, events: &[Event]) {
    for e in events {
        match e {
            Event::Say(line) => dg.add(&untimed(line)),
            Event::Attempt(a, r) => {
                dg.add_debug(&(a, &r.why, &r.trouble, &r.edges, &r.bad_pairs));
                match &r.stitched {
                    Some(st) => add_stitched(dg, st),
                    None => dg.add("not routed"),
                }
            }
        }
    }
}

/// [f] as compared with Kotlin's, for a digest.
fn add_factory(dg: &mut common::Digest, f: &Factory) {
    let l = &f.layout;
    let tiles: Vec<(&str, i32, i32)> = l.tiles.iter().map(|t| (t.name.as_str(), t.x, t.y)).collect();
    let errors: Vec<String> =
        f.errors.iter().map(|e| format!("{} {:?} {}", e.type_.name(), e.tile, e.message)).collect();
    dg.add_debug(&(l.w, l.h, &l.label, &l.entities, &l.wires, &l.circuit_wires, tiles, errors, f.score));
    dg.add_debug(&(&f.sources, &f.outputs, &f.notes, &f.block_rects, &f.block_rot, &f.heat_ports));
}

/// The first difference between Kotlin's events and ours.
fn events_diff(k: &Value, ours: &[Event]) -> Option<String> {
    let ks = k.as_array().unwrap();
    for (i, ke) in ks.iter().enumerate() {
        let Some(oe) = ours.get(i) else {
            return Some(format!("event {i}: ours ended; Kotlin: {}", short(ke)));
        };
        let d = match (ke.get("say"), oe) {
            (Some(line), Event::Say(o)) => same("line", untimed(line.as_str().unwrap()), untimed(o)),
            (None, Event::Attempt(arr, r)) => attempt_diff(&ke["attempt"], arr, r),
            (Some(line), Event::Attempt(arr, r)) => Some(format!(
                "Kotlin said {:?}, ours stitched at {} x {} ({})",
                line.as_str().unwrap(),
                arr.w,
                arr.h,
                if r.stitched.is_some() { "routed" } else { r.why.as_str() }
            )),
            (None, Event::Say(o)) => Some(format!("Kotlin stitched ({}), ours said {o:?}", short(ke))),
        };
        if let Some(d) = d {
            return Some(format!("event {i}: {d}"));
        }
    }
    (ours.len() > ks.len()).then(|| {
        format!(
            "ours has {} more events, first: {}",
            ours.len() - ks.len(),
            match &ours[ks.len()] {
                Event::Say(s) => s.clone(),
                Event::Attempt(a, r) => format!("a stitch at {} x {} ({})", a.w, a.h, if r.stitched.is_some() { "routed" } else { &r.why }),
            }
        )
    })
}

fn short(ke: &Value) -> String {
    if let Some(s) = ke.get("say") {
        return s.as_str().unwrap().to_string();
    }
    let a = &ke["attempt"];
    format!(
        "a stitch at {} x {} ({})",
        a["arr"]["w"],
        a["arr"]["h"],
        if a["stitched"].is_null() { a["why"].as_str().unwrap() } else { "routed" }
    )
}

fn standing_diff(k: &Value, s: &Stitching) -> Option<String> {
    let fp = &k["fp"];
    same("floorplan state", state(&fp["state"]).map(|s| (s.plus, s.minus, s.shape)), Some((s.fp.state.plus.clone(), s.fp.state.minus.clone(), s.fp.state.shape.clone())))
        .or_else(|| same("floorplan size", (int(&fp["w"]), int(&fp["h"])), (s.fp.w, s.fp.h)))
        .or_else(|| same("floorplan boxes", rects(&fp["boxes"]), s.fp.boxes.clone()))
        .or_else(|| same("floorplan violations", int(&fp["violations"]), s.fp.violations))
        .or_else(|| {
            let kp: Vec<Vec<i32>> = k["pads"].as_array().unwrap().iter().map(i32s).collect();
            same("pads", kp, s.pads.iter().map(|p| p.to_vec()).collect())
        })
        .or_else(|| same("stitches routed", k["ok"].as_u64().unwrap() as usize, s.ok.len()))
}

fn factory_diff(k: &Value, f: &Factory) -> Option<String> {
    let l = &f.layout;
    same("factory size", (int(&k["w"]), int(&k["h"])), (l.w, l.h))
        .or_else(|| same("label", k["label"].as_str().unwrap().to_string(), l.label.clone()))
        .or_else(|| entities_diff("factory entities", &k["entities"], &l.entities))
        .or_else(|| {
            let kw: Vec<(usize, usize)> =
                k["wires"].as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize)).collect();
            list_diff("wires", &kw, &l.wires)
        })
        .or_else(|| {
            let kc: Vec<(usize, usize, i32)> = k["circuitWires"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| (int(&p["first"]) as usize, int(&p["second"]) as usize, int(&p["third"])))
                .collect();
            list_diff("circuit wires", &kc, &l.circuit_wires)
        })
        .or_else(|| {
            let kt: Vec<(String, i32, i32)> = k["tiles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| (t["name"].as_str().unwrap().to_string(), int(&t["x"]), int(&t["y"])))
                .collect();
            let ot: Vec<(String, i32, i32)> = l.tiles.iter().map(|t| (t.name.clone(), t.x, t.y)).collect();
            list_diff("ground tiles", &kt, &ot)
        })
        .or_else(|| {
            let ke: Vec<String> = k["errors"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| format!("{} {:?} {}", e["type"].as_str().unwrap(), tile(&e["tile"]), e["message"].as_str().unwrap()))
                .collect();
            let oe: Vec<String> = f.errors.iter().map(|e| format!("{} {:?} {}", e.type_.name(), e.tile, e.message)).collect();
            list_diff("errors", &ke, &oe)
        })
        .or_else(|| (num(&k["score"]) != f.score).then(|| format!("score: Kotlin {}, ours {}", num(&k["score"]), f.score)))
        .or_else(|| list_diff("factory sources", &k["sources"].as_array().unwrap().iter().map(source).collect::<Vec<_>>(), &f.sources))
        .or_else(|| list_diff("factory outputs", &k["outputs"].as_array().unwrap().iter().map(output).collect::<Vec<_>>(), &f.outputs))
        .or_else(|| {
            let kn: Vec<String> = k["notes"].as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect();
            list_diff("notes", &kn, &f.notes)
        })
        .or_else(|| same("factory block rects", rects(&k["blockRects"]), f.block_rects.clone()))
        .or_else(|| same("factory block turns", i32s(&k["blockRot"]), f.block_rot.clone()))
        .or_else(|| list_diff("heat ports", &tiles(&k["heatPorts"]), &f.heat_ports))
}

fn bps_diff(k: &Value, bps: &[BlockPlan]) -> Option<String> {
    let ks = k.as_array().unwrap();
    if ks.len() != bps.len() {
        return Some(format!("block plans: Kotlin {}, ours {}", ks.len(), bps.len()));
    }
    for (b, (kb, bp)) in ks.iter().zip(bps).enumerate() {
        let kp: ProductionPlan = serde_json::from_value(kb["plan"].clone()).expect("block plan");
        let d = (kp != bp.plan)
            .then(|| format!("plan differs ({} vs {} ports)", kp.ports.len(), bp.plan.ports.len()))
            .or_else(|| same("global ids", usizes(&kb["globalIds"]), bp.global_ids.clone()))
            .or_else(|| {
                let mut kl: Vec<(usize, usize)> = map_pairs(&kb["linkOfPort"])
                    .iter()
                    .map(|(a, b)| (a.as_u64().unwrap() as usize, b.as_u64().unwrap() as usize))
                    .collect();
                let mut ol: Vec<(usize, usize)> = bp.link_of_port.iter().map(|(a, b)| (*a, *b)).collect();
                kl.sort();
                ol.sort();
                same("link of port", kl, ol)
            })
            .or_else(|| {
                let mut kl: Vec<(usize, Vec<usize>)> =
                    map_pairs(&kb["linksOfPort"]).iter().map(|(a, b)| (a.as_u64().unwrap() as usize, usizes(b))).collect();
                let mut ol: Vec<(usize, Vec<usize>)> = bp.links_of_port.iter().map(|(a, b)| (*a, b.clone())).collect();
                kl.sort();
                ol.sort();
                same("links of port", kl, ol)
            });
        if let Some(d) = d {
            return Some(format!("block plan {}: {d}", b + 1));
        }
    }
    None
}

fn floorplan_input_diff(k: &Value, blocks: &[fo_core::blocks::FpBlock], nets: &[fo_core::blocks::FpNet]) -> Option<String> {
    let kb = k["blocks"].as_array().unwrap();
    if kb.len() != blocks.len() {
        return Some(format!("floorplan blocks: Kotlin {}, ours {}", kb.len(), blocks.len()));
    }
    for (i, (kb, b)) in kb.iter().zip(blocks).enumerate() {
        let ks = kb["shapes"].as_array().unwrap();
        let d = same("shapes", ks.len(), b.shapes.len())
            .or_else(|| {
                ks.iter().zip(&b.shapes).enumerate().find_map(|(j, (kshape, s))| {
                    let pins: HashMap<i32, Tile> = map_pairs(&kshape["pins"]).iter().map(|(a, t)| (int(a), tile(t))).collect();
                    same(&format!("shape {j}"), (int(&kshape["w"]), int(&kshape["h"]), int(&kshape["rot"]), pins), (s.w, s.h, s.rot, s.pins.clone()))
                })
            })
            .or_else(|| same("pad", i32s(&kb["pad"]), b.pad.to_vec()))
            .or_else(|| same("touch", dir_set(&kb["touch"]), b.touch));
        if let Some(d) = d {
            return Some(format!("floorplan block {i}: {d}"));
        }
    }
    let kn = k["nets"].as_array().unwrap();
    if kn.len() != nets.len() {
        return Some(format!("floorplan nets: Kotlin {}, ours {}", kn.len(), nets.len()));
    }
    kn.iter().zip(nets).enumerate().find_map(|(i, (kn, n))| {
        let pins: Vec<(usize, i32)> =
            kn["pins"].as_array().unwrap().iter().map(|p| (int(&p["first"]) as usize, int(&p["second"]))).collect();
        same(&format!("net {i}"), (pins, dir_set(&kn["edges"]), num(&kn["weight"])), (n.pins.clone(), n.edges, n.weight))
    })
}

fn run_case(c: &Value, blessed: &mut common::Blessed) -> Vec<String> {
    let name = c["name"].as_str().unwrap();
    let mut diffs: Vec<String> = vec![];
    let mut dg = common::Digest::default();
    let base = load_root_data(c["data"].as_str().unwrap()).expect("game data");
    let config0 = RunConfiguration::parse(c["job"].as_str().unwrap()).expect("job");
    let (data, config) = prepare(&base, &config0);
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    let cfg = config.blocks.clone().expect("a factory of blocks");

    // The split as the Kotlin run saved it, with local sinks and robot links as runFactory adds them.
    let split0 = split_from_json(c["split"].as_str().unwrap()).expect("split.json");
    let valves = has_overflow_valve(&data);
    let targets: HashSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let split = with_local_sinks(&split0, cfg.local_sinks, &targets, &|f: &str| valves && fluid_void(f).is_some());
    let split = with_bot_links(&split, cfg.bot_links);
    let plan = split.plan.clone();
    let bps: Vec<BlockPlan> =
        (0..split.blocks.len()).map(|b| block_plan_of(&plan, &split, b, &tuning, cfg.shared_outputs)).collect();
    if let Some(d) = bps_diff(&c["bps"], &bps) {
        return vec![d];
    }
    let variants: Vec<Vec<Arc<TrialResult>>> = c["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| block_from_json(t.as_str().unwrap()).expect("block layouts").into_iter().map(Arc::new).collect())
        .collect();
    let input = floorplan_input(&plan, &split, &variants, &cfg, &config, false, Some(&bps));
    if let Some(d) = floorplan_input_diff(&c["floorplanInput"], &input.blocks, &input.nets) {
        return vec![d];
    }

    let events: Mutex<Vec<Event>> = Mutex::new(vec![]);
    let say = |line: &str| events.lock().unwrap().push(Event::Say(line.to_string()));
    let trace = |a: &Arrangement, r: &StitchAttempt| {
        events.lock().unwrap().push(Event::Attempt(Box::new(a.clone()), Box::new(r.clone())))
    };
    let ctx = AssembleContext {
        data: &data,
        config: &config,
        tuning: &tuning,
        plan: &plan,
        split: &split,
        bps: &bps,
        say: &say,
        debug: None,
        stop: None,
        untimed_endgame: true,
        trace: Some(&trace),
    };
    let take = || std::mem::take(&mut *events.lock().unwrap());
    let far = Instant::now() + Duration::from_secs(10 * 365 * 86400);
    let tries = cfg.floorplan_tries.max(1) as usize;
    let mut stitched_all: Vec<Stitched> = vec![];
    for (t, kt) in c["tries"].as_array().unwrap().iter().enumerate() {
        let params = FpParams {
            aspect: config.box_.aspect,
            aspect_weight: cfg.aspect_weight,
            wire_weight: cfg.wire_weight,
            seed: config.search.seed + 1009 * t as i64,
            restarts: 4,
            moves_per_block: 3000,
        };
        let k = input.blocks.len();
        let from = (t == 0)
            .then(|| split.geometry.state.as_ref().filter(|g| g.plus.len() == k))
            .flatten()
            .map(|g| FpState { plus: g.plus.clone(), minus: g.minus.clone(), shape: vec![0; k] });
        let label = if tries > 1 { format!("factory (floorplan {}/{tries})", t + 1) } else { "factory".to_string() };
        let mut s = Stitching::new(&ctx, &input, params, label, 1);
        for step in kt["steps"].as_array().unwrap() {
            let kind = step["step"].as_str().unwrap();
            take();
            let d = match kind {
                "start" => {
                    s.start(from.as_ref());
                    None
                }
                "squeeze" => {
                    let n = s.squeeze(far, &mut |_: &Stitching| {});
                    dg.add_debug(&n);
                    same("lines squeezed", int(&step["result"]), n)
                }
                "reshuffle" => {
                    let kept = s.reshuffle(step["seed"].as_i64().unwrap(), num(&step["wire"]));
                    dg.add_debug(&kept);
                    same("reshuffle kept", step["result"].as_bool().unwrap(), kept)
                }
                other => panic!("step {other}"),
            };
            let ours = take();
            dg.add(kind);
            add_events(&mut dg, &ours);
            dg.add_debug(&(&s.fp.state, s.fp.w, s.fp.h, &s.fp.boxes, s.fp.violations, &s.pads, s.ok.len()));
            if let Some(d) = d.or_else(|| events_diff(&step["events"], &ours)).or_else(|| standing_diff(&step["after"], &s)) {
                diffs.push(format!("{name} try {} {kind}: {d}", t + 1));
                // Kotlin's later steps followed its own stitching, not this one.
                break;
            }
        }
        stitched_all.extend(s.ok.iter().map(|(st, _)| st.clone()));
    }

    let quiet = |_: &str| {};
    for kf in c["finished"].as_array().unwrap() {
        let i = kf["stitched"].as_u64().unwrap() as usize;
        let Some(st) = stitched_all.get(i) else {
            diffs.push(format!("{name} finished stitch {i}: ours routed only {} stitches", stitched_all.len()));
            continue;
        };
        let f = fo_core::blocks::finish_factory(&data, &config, &plan, st, &quiet);
        add_factory(&mut dg, &f);
        if let Some(d) = factory_diff(&kf["factory"], &f) {
            diffs.push(format!("{name} finished stitch {i}: {d}"));
        }
    }

    if !c["assembled"].is_null() {
        let ka = &c["assembled"];
        take();
        let r = assemble_factory(&ctx, &variants, split.geometry.state.as_ref(), "factory", far, &|_, _| {}, None);
        let ours = take();
        add_events(&mut dg, &ours);
        match &r {
            Some((f, st)) => {
                add_factory(&mut dg, f);
                dg.add_debug(st);
            }
            None => dg.add("nothing assembled"),
        }
        let d = events_diff(&ka["events"], &ours).or_else(|| match (ka["factory"].is_null(), &r) {
            (true, None) => None,
            (true, Some(_)) => Some("Kotlin assembled nothing, ours did".into()),
            (false, None) => Some("Kotlin assembled a factory, ours did not".into()),
            (false, Some((f, st))) => factory_diff(&ka["factory"], f).or_else(|| {
                same("assembled state", state(&ka["state"]).map(|s| (s.plus, s.minus, s.shape)), Some((st.plus.clone(), st.minus.clone(), st.shape.clone())))
            }),
        });
        if let Some(d) = d {
            diffs.push(format!("{name} assembled: {d}"));
        }
    }
    match blessed.check(name, diffs.first().cloned(), dg.hex()) {
        None => vec![],
        Some(d) => {
            diffs[0] = d;
            diffs
        }
    }
}

#[test]
fn stitching_matches_kotlin() {
    // (STITCH_GOLDEN=<file.json.gz>: another dump, e.g. while one is being made.)
    let golden = match std::env::var("STITCH_GOLDEN") {
        Ok(p) => {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(std::fs::File::open(p).unwrap()), &mut s).unwrap();
            serde_json::from_str(&s).unwrap()
        }
        Err(_) => common::golden("stitch.json.gz"),
    };
    let mut bad = vec![];
    let mut blessed = common::Blessed::load("stitch_parity");
    for c in golden.as_array().unwrap() {
        let t0 = Instant::now();
        let diffs = run_case(c, &mut blessed);
        eprintln!(
            "  {}: {} ({:.1}s, Kotlin {:.1}s)",
            c["name"].as_str().unwrap(),
            if diffs.is_empty() { "ok".to_string() } else { format!("{} difference(s)", diffs.len()) },
            t0.elapsed().as_secs_f64(),
            num(&c["seconds"])
        );
        for d in &diffs {
            eprintln!("    {d}");
        }
        bad.extend(diffs);
    }
    blessed.save();
    assert!(bad.is_empty(), "{} difference(s)", bad.len());
}
