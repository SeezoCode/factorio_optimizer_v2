//! Kotlin values as the golden dumps write them (tests/golden/src/TrialDump.java: objects as their fields, maps as
//! {"$map": [[key, value], ...]}, tiles as [x, y]) read back into the Rust types, and the first difference of two
//! results.

use fo_core::geom::{CircuitCondition, Dir, Kind, PlacedEntity, Tile};
use fo_core::place::{PlacedMachine, Placement};
use fo_core::route::RouteResult;
use fo_core::validate::{OutputSpec, SourceSpec};
use serde_json::Value;

pub const KINDS: [Kind; 19] = [
    Kind::Machine,
    Kind::Belt,
    Kind::UgIn,
    Kind::UgOut,
    Kind::Splitter,
    Kind::Inserter,
    Kind::Chest,
    Kind::Pole,
    Kind::InfinityPipe,
    Kind::InfinityChest,
    Kind::Pipe,
    Kind::PipeUg,
    Kind::Tank,
    Kind::Beacon,
    Kind::LoaderIn,
    Kind::LoaderOut,
    Kind::HeatPipe,
    Kind::Valve,
    Kind::Roboport,
];

pub fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or_else(|| panic!("int: {}", v)) as i32
}
pub fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("number: {}", v))
}
pub fn tile(v: &Value) -> Tile {
    Tile::new(int(&v[0]), int(&v[1]))
}
pub fn tiles(v: &Value) -> Vec<Tile> {
    v.as_array().unwrap().iter().map(tile).collect()
}
pub fn ints(v: &Value) -> Vec<i32> {
    v.as_array().unwrap().iter().map(int).collect()
}
pub fn string(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string())
}
pub fn strs(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
}
pub fn get<'v>(v: &'v Value, k: &str) -> &'v Value {
    v.get(k).unwrap_or(&Value::Null)
}
pub fn flag(v: &Value, k: &str) -> bool {
    get(v, k).as_bool().unwrap_or(false)
}
pub fn cond(v: &Value) -> Option<CircuitCondition> {
    if v.is_null() {
        return None;
    }
    Some(CircuitCondition::new(
        v["signal"].as_str().unwrap(),
        v["comparator"].as_str().unwrap(),
        int(&v["constant"]),
        v["fluid"].as_bool().unwrap(),
    ))
}

pub fn placement(v: &Value) -> Placement {
    Placement {
        w: int(&v["w"]),
        h: int(&v["h"]),
        machines: v["machines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| PlacedMachine {
                id: int(&m["id"]),
                x: int(&m["x"]),
                y: int(&m["y"]),
                rot: Dir::from_name(m["rot"].as_str().unwrap()),
                mirror: m["mirror"].as_bool().unwrap(),
            })
            .collect(),
    }
}

pub fn entity(v: &Value) -> PlacedEntity {
    let k = v["kind"].as_str().unwrap();
    let kind = *KINDS.iter().find(|x| x.name() == k).unwrap_or_else(|| panic!("kind {}", k));
    PlacedEntity {
        w: int(&v["w"]),
        h: int(&v["h"]),
        recipe: string(get(v, "recipe")),
        item: string(get(v, "item")),
        fluid: string(get(v, "fluid")),
        net: get(v, "net").as_i64().map(|x| x as i32),
        mirror: flag(v, "mirror"),
        drain: flag(v, "drain"),
        circuit: cond(get(v, "circuit")),
        modules: strs(get(v, "modules")),
        blacklist: strs(get(v, "blacklist")),
        whitelist: strs(get(v, "whitelist")),
        seeds: get(v, "seeds").as_array().map(|a| {
            a.iter().map(|t| (t["first"].as_str().unwrap().to_string(), int(&t["second"]), int(&t["third"]))).collect()
        }),
        keep_at_most: get(v, "keepAtMost").as_f64(),
        read_belt: flag(v, "readBelt"),
        read_contents: flag(v, "readContents"),
        request: get(v, "request").as_i64().map(|x| x as i32),
        bar: get(v, "bar").as_i64().map(|x| x as i32),
        logistic: cond(get(v, "logistic")),
        ..PlacedEntity::new(
            v["name"].as_str().unwrap(),
            kind,
            int(&v["x"]),
            int(&v["y"]),
            Dir::from_name(v["dir"].as_str().unwrap()),
        )
    }
}

pub fn source(v: &Value) -> SourceSpec {
    SourceSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        lane: int(&v["lane"]),
        port: int(&v["port"]),
        requester: v["requester"].as_bool().unwrap(),
        ..SourceSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}

pub fn output(v: &Value) -> OutputSpec {
    OutputSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        port: int(&v["port"]),
        local: v["local"].as_bool().unwrap(),
        sink: if v["sink"].is_null() { None } else { Some(tile(&v["sink"])) },
        bot: v["bot"].as_bool().unwrap(),
        ..OutputSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}

/// The first difference of two lists, by index (or their lengths).
pub fn list_diff<T: PartialEq + std::fmt::Debug>(what: &str, kotlin: &[T], rust: &[T]) -> Option<String> {
    for (i, (k, r)) in kotlin.iter().zip(rust).enumerate() {
        if k != r {
            return Some(format!("{}[{}]: {:?} vs Kotlin's {:?}", what, i, r, k));
        }
    }
    if kotlin.len() != rust.len() {
        let extra = if rust.len() > kotlin.len() {
            format!("extra {:?}", &rust[kotlin.len()])
        } else {
            format!("missing {:?}", &kotlin[rust.len()])
        };
        return Some(format!("{}: {} vs Kotlin's {} ({})", what, rust.len(), kotlin.len(), extra));
    }
    None
}

/// [list_diff] of a set or map, whose order is not part of the result: both sides sorted by [key] first.
pub fn unordered_diff<T: PartialEq + std::fmt::Debug + Clone, K: Ord>(
    what: &str,
    kotlin: &[T],
    rust: &[T],
    key: impl Fn(&T) -> K,
) -> Option<String> {
    let (mut k, mut r) = (kotlin.to_vec(), rust.to_vec());
    k.sort_by_key(&key);
    r.sort_by_key(&key);
    list_diff(what, &k, &r)
}

/// [unordered_diff] of tiles.
pub fn tile_set_diff(what: &str, kotlin: &[Tile], rust: &[Tile]) -> Option<String> {
    unordered_diff(what, kotlin, rust, |t| (t.y, t.x))
}

/// [ours] without its timing, for a [crate::common::Digest].
pub fn untimed_route(ours: &RouteResult) -> RouteResult {
    RouteResult { millis: 0, ..ours.clone() }
}

/// Where [ours] differs from the Kotlin result [k], or none. The congestion history, the conflict tiles and the
/// unreached tiles are compared as sets (their order is not part of the result).
pub fn result_diff(k: &Value, ours: &RouteResult) -> Option<String> {
    let scalars = [
        ("success", k["success"].as_bool().unwrap().to_string(), ours.success.to_string()),
        ("iterations", int(&k["iterations"]).to_string(), ours.iterations.to_string()),
        ("overuse", int(&k["overuse"]).to_string(), ours.overuse.to_string()),
        ("chains", int(&k["chains"]).to_string(), ours.chains.to_string()),
    ];
    let log: Vec<String> = k["log"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect();
    // The log first: it says the most about where the runs parted.
    if let Some(d) = list_diff("log", &log, &ours.log) {
        return Some(d);
    }
    for (what, theirs, mine) in scalars {
        if theirs != mine {
            return Some(format!("{}: {} vs Kotlin's {}", what, mine, theirs));
        }
    }
    let ents: Vec<PlacedEntity> = k["entities"].as_array().unwrap().iter().map(entity).collect();
    if let Some(d) = list_diff("entities", &ents, &ours.entities) {
        return Some(d);
    }
    if let Some(d) = list_diff("failedNets", &ints(&k["failedNets"]), &ours.failed_nets) {
        return Some(d);
    }
    let hist: Vec<(Tile, f64)> =
        k["history"]["$map"].as_array().unwrap().iter().map(|e| (tile(&e[0]), num(&e[1]))).collect();
    let ours_hist: Vec<(Tile, f64)> = ours.history.iter().map(|(t, v)| (*t, *v)).collect();
    if let Some(d) = unordered_diff("history", &hist, &ours_hist, |e| (e.0.y, e.0.x)) {
        return Some(d);
    }
    let raw: Vec<f32> = k["rawHistory"].as_array().unwrap().iter().map(|v| num(v) as f32).collect();
    if let Some(d) = list_diff("rawHistory", &raw, &ours.raw_history) {
        return Some(d);
    }
    let srcs: Vec<SourceSpec> = k["sources"].as_array().unwrap().iter().map(source).collect();
    if let Some(d) = list_diff("sources", &srcs, &ours.sources) {
        return Some(d);
    }
    let outs: Vec<OutputSpec> = k["outputs"].as_array().unwrap().iter().map(output).collect();
    if let Some(d) = list_diff("outputs", &outs, &ours.outputs) {
        return Some(d);
    }
    if let Some(d) = tile_set_diff("conflicts", &tiles(&k["conflicts"]), &ours.conflicts) {
        return Some(d);
    }
    if let Some(d) = tile_set_diff("unreached", &tiles(&k["unreached"]), &ours.unreached) {
        return Some(d);
    }
    let cn: Vec<(Tile, Vec<i32>)> =
        k["conflictNets"]["$map"].as_array().unwrap().iter().map(|e| (tile(&e[0]), ints(&e[1]))).collect();
    let ours_cn: Vec<(Tile, Vec<i32>)> = ours.conflict_nets.iter().map(|(t, v)| (*t, v.clone())).collect();
    if let Some(d) = list_diff("conflictNets", &cn, &ours_cn) {
        return Some(d);
    }
    let di: Vec<String> = k["di"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| {
            format!(
                "{} {} {} {} {:?} {} {}",
                int(&d["producer"]),
                int(&d["consumer"]),
                d["item"].as_str().unwrap(),
                num(&d["flow"]),
                tiles(&d["tiles"]),
                d["long"].as_bool().unwrap(),
                d["insDir"].as_str().unwrap()
            )
        })
        .collect();
    let ours_di: Vec<String> = ours
        .di
        .iter()
        .map(|d| {
            format!("{} {} {} {} {:?} {} {}", d.producer, d.consumer, d.item, d.flow, d.tiles, d.long, d.ins_dir.name())
        })
        .collect();
    if let Some(d) = list_diff("di", &di, &ours_di) {
        return Some(d);
    }
    let st = &k["stats"];
    let stats = (int(&st["belts"]), int(&st["undergrounds"]), int(&st["inserters"]));
    if stats != (ours.stats.belts, ours.stats.undergrounds, ours.stats.inserters) {
        return Some(format!("stats {:?} vs Kotlin's {:?}", ours.stats, stats));
    }
    let cs: Vec<(String, i32, i32, i32)> = k["chainStats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["item"].as_str().unwrap().to_string(), int(&c["terminals"]), int(&c["hpwl"]), int(&c["tiles"])))
        .collect();
    let ours_cs: Vec<(String, i32, i32, i32)> =
        ours.chain_stats.iter().map(|c| (c.item.clone(), c.terminals, c.hpwl, c.tiles)).collect();
    list_diff("chainStats", &cs, &ours_cs)
}
