//! Parity with the Kotlin version's route helpers: src/main/kotlin/route RingPorts.kt (ringPorts), PortEnds.kt
//! (withPortEnds, exitRoom, walledPort, outwardOf, fluidVoidAt), SurplusControl.kt (addSurplusControl), LoopGates.kt
//! (addLoopGates), OverflowLast.kt (addOverflowLast, addProviderLevel, withProviderBars, addOverflowAfterUser) and
//! Spoilage.kt's placeDrains. Two sources of truth:
//!
//! - The trial goldens (tests/golden/trials, TrialDump.java): every attempt of every trial's stage 4 (search/Trial.kt
//!   runTrial), each function fed what the Kotlin trial gave it, the Kotlin outputs of the stages before standing in
//!   for ours (so a difference does not carry on): ringPorts on the last successful routing, withPortEnds on what it
//!   ringed, addSurplusControl on the ends, addLoopGates on the Kotlin trial's moduled entities (its ctl1), and
//!   placeDrains (Gleba) on the controlled entities, harness and beacons, with the trial's blocked tiles and its
//!   validation spec (search::trial::validation_spec).
//! - tests/golden/route_helpers.json.gz (RouteHelpersDump.java): more calls of every function than the trials make,
//!   each with its arguments: the trials' stage inputs with other belts, boxes, port ends, chest names, inserters,
//!   cracking controls, net items, blocked tiles and spoilage settings; finished trial layouts; Pyanodon blocks that
//!   factory runs saved (with their block plans); and the Kotlin unit tests' cases (PortEndsTest, OverflowLastTest,
//!   ValidatorTest's loop gates).
//!
//! Everything is compared exactly: entities field by field and in order, sources and outputs, circuit wires, notes
//! and missing ends word for word; the tiles a set holds, the exit room and the circuit wires add_loop_gates adds as
//! sets.
//!
//! FO_ROUTE_HELPERS_FILTER=<text> runs only the trial files / golden groups whose name contains it.

mod common;
use common::root;
use fo_core::config::RunConfiguration;
use fo_core::data::data_model::RootData;
use fo_core::data::game_constants as gc;
use fo_core::data::load_root_data;
use fo_core::geom::{CircuitCondition, Dir, Kind, PlacedEntity, Rect, Tile};
use fo_core::plan::model::inserter_rate;
use fo_core::plan::{beacon_spec, prepare, BeaconSpec, ProductionPlan};
use fo_core::power::{beacon_needs, pick_beacon_spots};
use fo_core::route::*;
use fo_core::search::trial::validation_spec;
use fo_core::validate::{recipe_info_from, MachineSpec, OutputSpec, SourceSpec, ValidationSpec};
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::sync::Mutex;

/// The two tests load other game data in turn (the game tables are those of the data loaded last): one at a time.
static DATA: Mutex<()> = Mutex::new(());

fn read_gz(path: &std::path::Path) -> Value {
    let f = std::fs::File::open(path).expect("golden file");
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

const KINDS: [Kind; 19] = [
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

fn kind(s: &str) -> Kind {
    *KINDS.iter().find(|k| k.name() == s).unwrap_or_else(|| panic!("kind {}", s))
}
fn int(v: &Value) -> i32 {
    v.as_i64().unwrap_or_else(|| panic!("int: {}", v)) as i32
}
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("number: {}", v))
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("boolean: {}", v))
}
fn string(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string())
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("string: {}", v))
}
fn tile(v: &Value) -> Tile {
    Tile::new(int(&v[0]), int(&v[1]))
}
fn tiles(v: &Value) -> Vec<Tile> {
    v.as_array().unwrap_or_else(|| panic!("tiles: {}", v)).iter().map(tile).collect()
}
fn strs(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
}
fn names(v: &Value) -> Vec<String> {
    strs(v).unwrap_or_else(|| panic!("strings: {}", v))
}
fn get<'v>(v: &'v Value, k: &str) -> &'v Value {
    v.get(k).unwrap_or(&Value::Null)
}
fn cond(v: &Value) -> Option<CircuitCondition> {
    if v.is_null() {
        return None;
    }
    Some(CircuitCondition::new(text(&v["signal"]), text(&v["comparator"]), int(&v["constant"]), flag(&v["fluid"])))
}

/// A PlacedEntity as TrialDump writes it (the Kotlin field names).
fn trial_entity(v: &Value) -> PlacedEntity {
    let mut e = PlacedEntity::new(
        text(&v["name"]),
        kind(text(&v["kind"])),
        int(&v["x"]),
        int(&v["y"]),
        Dir::from_name(text(&v["dir"])),
    );
    e.w = int(&v["w"]);
    e.h = int(&v["h"]);
    e.recipe = string(&v["recipe"]);
    e.item = string(&v["item"]);
    e.fluid = string(&v["fluid"]);
    e.net = v["net"].as_i64().map(|x| x as i32);
    e.mirror = flag(&v["mirror"]);
    e.drain = flag(&v["drain"]);
    e.circuit = cond(&v["circuit"]);
    e.modules = strs(&v["modules"]);
    e.blacklist = strs(&v["blacklist"]);
    e.whitelist = strs(&v["whitelist"]);
    e.seeds = v["seeds"]
        .as_array()
        .map(|a| a.iter().map(|s| (text(&s["first"]).to_string(), int(&s["second"]), int(&s["third"]))).collect());
    e.keep_at_most = v["keepAtMost"].as_f64();
    e.read_belt = flag(&v["readBelt"]);
    e.read_contents = flag(&v["readContents"]);
    e.request = v["request"].as_i64().map(|x| x as i32);
    e.bar = v["bar"].as_i64().map(|x| x as i32);
    e.logistic = cond(&v["logistic"]);
    e
}
fn trial_entities(v: &Value) -> Vec<PlacedEntity> {
    v.as_array().unwrap_or_else(|| panic!("entities: {}", v)).iter().map(trial_entity).collect()
}

/// A PlacedEntity as ValidateDump and RouteHelpersDump write it (name, kind, place, direction, size; the rest if set).
fn entity(v: &Value) -> PlacedEntity {
    let mut e = PlacedEntity::new(
        text(&v["n"]),
        kind(text(&v["k"])),
        int(&v["x"]),
        int(&v["y"]),
        Dir::from_name(text(&v["d"])),
    );
    e.w = int(&v["w"]);
    e.h = int(&v["h"]);
    e.recipe = string(get(v, "recipe"));
    e.item = string(get(v, "item"));
    e.fluid = string(get(v, "fluid"));
    e.net = get(v, "net").as_i64().map(|x| x as i32);
    e.mirror = get(v, "mirror").as_bool().unwrap_or(false);
    e.drain = get(v, "drain").as_bool().unwrap_or(false);
    e.circuit = cond(get(v, "circuit"));
    e.modules = strs(get(v, "modules"));
    e.blacklist = strs(get(v, "blacklist"));
    e.whitelist = strs(get(v, "whitelist"));
    e.seeds = get(v, "seeds")
        .as_array()
        .map(|a| a.iter().map(|s| (text(&s[0]).to_string(), int(&s[1]), int(&s[2]))).collect());
    e.keep_at_most = get(v, "keep_at_most").as_f64();
    e.read_belt = get(v, "read_belt").as_bool().unwrap_or(false);
    e.read_contents = get(v, "read_contents").as_bool().unwrap_or(false);
    e.request = get(v, "request").as_i64().map(|x| x as i32);
    e.bar = get(v, "bar").as_i64().map(|x| x as i32);
    e.logistic = cond(get(v, "logistic"));
    e
}
fn entities(v: &Value) -> Vec<PlacedEntity> {
    v.as_array().unwrap_or_else(|| panic!("entities: {}", v)).iter().map(entity).collect()
}

fn source(v: &Value) -> SourceSpec {
    SourceSpec {
        fluid: flag(&v["fluid"]),
        lane: int(&v["lane"]),
        port: int(&v["port"]),
        requester: flag(&v["requester"]),
        ..SourceSpec::new(tile(&v["tile"]), text(&v["item"]), num(&v["rate"]))
    }
}
fn output(v: &Value) -> OutputSpec {
    OutputSpec {
        fluid: flag(&v["fluid"]),
        port: int(&v["port"]),
        local: flag(&v["local"]),
        sink: if v["sink"].is_null() { None } else { Some(tile(&v["sink"])) },
        bot: flag(&v["bot"]),
        ..OutputSpec::new(tile(&v["tile"]), text(&v["item"]), num(&v["rate"]))
    }
}
fn sources(v: &Value) -> Vec<SourceSpec> {
    v.as_array().unwrap_or_else(|| panic!("sources: {}", v)).iter().map(source).collect()
}
fn outputs(v: &Value) -> Vec<OutputSpec> {
    v.as_array().unwrap_or_else(|| panic!("outputs: {}", v)).iter().map(output).collect()
}
/// Circuit wires as TrialDump writes them (Kotlin Triples).
fn trial_wires(v: &Value) -> Vec<(usize, usize, i32)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| (t["first"].as_u64().unwrap() as usize, t["second"].as_u64().unwrap() as usize, int(&t["third"])))
        .collect()
}
/// Circuit wires as RouteHelpersDump writes them ([a, b, colour]).
fn wires(v: &Value) -> Vec<(usize, usize, i32)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| (t[0].as_u64().unwrap() as usize, t[1].as_u64().unwrap() as usize, int(&t[2])))
        .collect()
}

/// The first difference between two entity lists, if any.
fn diff_entities(ours: &[PlacedEntity], theirs: &[PlacedEntity]) -> Option<String> {
    for (i, (a, b)) in ours.iter().zip(theirs).enumerate() {
        if a != b {
            return Some(format!("entity {}: ours {:?}\n    theirs {:?}", i, a, b));
        }
    }
    if ours.len() != theirs.len() {
        let extra = if ours.len() > theirs.len() { &ours[theirs.len()] } else { &theirs[ours.len()] };
        return Some(format!("{} entities vs Kotlin's {} (first extra {:?})", ours.len(), theirs.len(), extra));
    }
    None
}

fn diff<T: PartialEq + std::fmt::Debug>(what: &str, ours: &T, theirs: &T) -> Option<String> {
    if ours == theirs {
        None
    } else {
        Some(format!("{}: ours {:?}\n    theirs {:?}", what, ours, theirs))
    }
}

/// [diff] of add_loop_gates' circuit wires: the [given] ones first, as they were, then the ones it added, as a set
/// (they go in the order of the loops gated, by machine and net, where Kotlin's went in Java's hash order).
fn diff_gate_wires<W: Ord + Clone + std::fmt::Debug>(ours: &[W], theirs: &[W], given: usize) -> Option<String> {
    let split = |ws: &[W]| {
        let n = given.min(ws.len());
        let mut added = ws[n..].to_vec();
        added.sort();
        (ws[..n].to_vec(), added)
    };
    diff("circuit wires", &split(ours), &split(theirs))
}

/// [diff] of two tile sets, whose order is not part of the result: both sorted row by row first.
fn diff_tile_sets<'a>(what: &str, ours: impl Iterator<Item = &'a Tile>, theirs: &[Tile]) -> Option<String> {
    let sorted = |ts: Vec<Tile>| {
        let mut ts = ts;
        ts.sort_by_key(|t| (t.y, t.x));
        ts
    };
    diff(what, &sorted(ours.copied().collect()), &sorted(theirs.to_vec()))
}

/// Calls that agree and are compared, per function, and what differed.
#[derive(Default)]
struct Tally {
    calls: IndexMap<String, (usize, usize)>,
    failures: Vec<String>,
}

impl Tally {
    fn record(&mut self, what: &str, at: &str, problems: Vec<Option<String>>) {
        let problems: Vec<String> = problems.into_iter().flatten().collect();
        let e = self.calls.entry(what.to_string()).or_insert((0, 0));
        e.1 += 1;
        if problems.is_empty() {
            e.0 += 1;
        } else {
            self.failures.push(format!("{} {}:\n  {}", at, what, problems.join("\n  ")));
        }
    }

    fn report(&self, title: &str) {
        eprintln!("{}:", title);
        for (what, (ok, n)) in &self.calls {
            eprintln!("{:>32}: {}/{} agree", what, ok, n);
        }
        let shown: Vec<&String> = self.failures.iter().take(20).collect();
        assert!(
            self.failures.is_empty(),
            "{} failures (first {}):\n{}",
            self.failures.len(),
            shown.len(),
            shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
        );
    }
}

/// A net's item as the trials and the factory give addLoopGates one: from the plan, mixed belts' names left out
/// (unless [all]).
fn item_of_net(plan: &ProductionPlan, n: i32, all: bool) -> Option<String> {
    let net = usize::try_from(n).ok().and_then(|i| plan.nets.get(i))?;
    if !all && plan.mixed.values().any(|m| *m == net.item) {
        return None;
    }
    Some(net.item.clone())
}

// ---- the trial goldens ----

/// What the model event says (search/Trial.kt: w, h, seed, static obstacles, beacon spots, pole lattice, beacon lattice).
struct Model {
    w: i32,
    h: i32,
    statics: Vec<Tile>,
    beacon_spots: Vec<Tile>,
}

fn run_trial_file(path: &std::path::Path, tally: &mut Tally) {
    let g = read_gz(path);
    let name = text(&g["name"]).to_string();
    let base_data = load_root_data(text(&g["data"])).expect("game data");
    let job = std::fs::read_to_string(common::job_file(text(&g["file"]))).expect("job file");
    let config0 = RunConfiguration::parse(&job).expect("job");
    let (data, config) = prepare(&base_data, &config0);
    let plan = ProductionPlan::parse(&g["plan"].to_string()).expect("plan");
    let belt = gc::game().belt_tier(&config.belt_tier).belt.clone();
    let bspec = beacon_spec(&data, &config).expect("beacon").filter(|_| plan.machines.iter().any(|m| m.beacons > 0));
    for t in g["trials"].as_array().unwrap() {
        let trial = format!("{} {} seed {}", name, t["size"], t["seed"]);
        let mut model: Option<Model> = None;
        let mut placement: Option<Value> = None;
        let mut routed: Option<Value> = None;
        let mut ringed: Option<Value> = None;
        let mut ends: Option<Value> = None;
        let mut ctl: Option<Value> = None;
        let mut harness: Option<Value> = None;
        let mut beacons: Option<Value> = None;
        let mut k = 0;
        for ev in t["events"].as_array().unwrap() {
            let stage = text(&ev[0]);
            let v = &ev[1];
            let at = format!("{} attempt {}", trial, k);
            match stage {
                "model" => {
                    model =
                        Some(Model { w: int(&v[0]), h: int(&v[1]), statics: tiles(&v[3]), beacon_spots: tiles(&v[4]) });
                }
                "start" | "anneal" | "spread" | "nudge" => {
                    if !v[1].is_null() {
                        placement = Some(v[1].clone());
                    }
                }
                // The routing the trial goes on with: the last that succeeded (a reroute that fails is dropped).
                "route" => {
                    if flag(&v[1]["success"]) {
                        routed = Some(v[1].clone());
                    }
                }
                "ringed" => {
                    let m = model.as_ref().unwrap();
                    k = int(&v[0]);
                    let at = format!("{} attempt {}", trial, k);
                    let r = routed.as_ref().expect("a routing before the ports are ringed");
                    let (re, rs, ro) = (trial_entities(&r["entities"]), sources(&r["sources"]), outputs(&r["outputs"]));
                    let ours = if config.ports_on_ring {
                        ring_ports(&re, &rs, &ro, m.w, m.h, &belt)
                    } else {
                        RingedPorts { entities: re, sources: rs, outputs: ro }
                    };
                    let theirs = &v[1];
                    tally.record(
                        "ringPorts",
                        &at,
                        vec![
                            diff_entities(&ours.entities, &trial_entities(&theirs["entities"])),
                            diff("sources", &ours.sources, &sources(&theirs["sources"])),
                            diff("outputs", &ours.outputs, &outputs(&theirs["outputs"])),
                        ],
                    );
                    ringed = Some(theirs.clone());
                    harness = None;
                    beacons = None;
                }
                "ends" => {
                    let m = model.as_ref().unwrap();
                    let r = ringed.as_ref().unwrap();
                    let ours = with_port_ends(
                        &trial_entities(&r["entities"]),
                        &sources(&r["sources"]),
                        &outputs(&r["outputs"]),
                        &plan,
                        &config,
                        m.w,
                        m.h,
                    );
                    tally.record(
                        "withPortEnds",
                        &at,
                        vec![
                            diff_entities(&ours.entities, &trial_entities(&v["entities"])),
                            diff("sources", &ours.sources, &sources(&v["sources"])),
                            diff("outputs", &ours.outputs, &outputs(&v["outputs"])),
                            diff_tile_sets("outside", ours.outside.iter(), &tiles(&v["outside"])),
                            diff("missing", &ours.missing, &names(&v["missing"])),
                        ],
                    );
                    ends = Some(v.clone());
                }
                "control" => {
                    let m = model.as_ref().unwrap();
                    let e = ends.as_ref().unwrap();
                    let ctl0 = add_surplus_control(
                        &trial_entities(&e["entities"]),
                        &plan,
                        &config,
                        m.w,
                        m.h,
                        &[Rect::new(0, 0, m.w, m.h)],
                    );
                    let theirs0 = &v[0];
                    tally.record(
                        "addSurplusControl",
                        &at,
                        vec![
                            diff_entities(&ctl0.entities, &trial_entities(&theirs0["entities"])),
                            diff("circuit wires", &ctl0.circuit_wires, &trial_wires(&theirs0["circuitWires"])),
                            diff("notes", &ctl0.notes, &names(&theirs0["notes"])),
                        ],
                    );
                    // Gates on the Kotlin trial's ctl1 (ctl0 with modules), its notes ahead of the gates' own.
                    let ctl1 = &v[1];
                    let g =
                        add_loop_gates(&trial_entities(&ctl1["entities"]), &trial_wires(&ctl1["circuitWires"]), |n| {
                            item_of_net(&plan, n, false)
                        });
                    let mut notes = names(&ctl1["notes"]);
                    notes.extend(g.notes.iter().cloned());
                    let theirs = &v[2];
                    tally.record(
                        "addLoopGates",
                        &at,
                        vec![
                            diff_entities(&g.entities, &trial_entities(&theirs["entities"])),
                            diff_gate_wires(
                                &g.circuit_wires,
                                &trial_wires(&theirs["circuitWires"]),
                                trial_wires(&ctl1["circuitWires"]).len(),
                            ),
                            diff("notes", &notes, &names(&theirs["notes"])),
                        ],
                    );
                    ctl = Some(theirs.clone());
                }
                "harness" => harness = if v.is_null() { None } else { Some(v.clone()) },
                "beacons" => beacons = if v.is_null() { None } else { Some(v.clone()) },
                "drains" => {
                    if config.spoilage.mode != "drain" {
                        tally.record(
                            "placeDrains (none: no drains)",
                            &at,
                            vec![diff("no drains", &v.is_null(), &true)],
                        );
                        continue;
                    }
                    let m = model.as_ref().unwrap();
                    let p = placement.as_ref().expect("a placement");
                    let e = ends.as_ref().unwrap();
                    let mut es = trial_entities(&ctl.as_ref().unwrap()["entities"]);
                    if let Some(hz) = &harness {
                        es.extend(trial_entities(&hz["entities"]));
                    }
                    if let Some(b) = &beacons {
                        es.extend(trial_entities(&b["beacons"]));
                    }
                    let placed: Vec<(usize, Tile)> = p["machines"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|pm| (pm["id"].as_u64().unwrap() as usize, Tile::new(int(&pm["x"]), int(&pm["y"]))))
                        .collect();
                    // Obstacles: the static ones and the beacon spots the placement keeps; reserved tiles; outside the
                    // box, the harness's and the ends' tiles.
                    let mut blocked: IndexSet<Tile> = m.statics.iter().copied().collect();
                    if let (Some(b), false) = (&bspec, m.beacon_spots.is_empty()) {
                        let needs = beacon_needs(&plan, &placed.iter().copied().collect::<IndexMap<usize, Tile>>());
                        let rects: Vec<Rect> = p["machines"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|pm| {
                                let mi = &plan.machines[pm["id"].as_u64().unwrap() as usize];
                                let r = Dir::from_name(text(&pm["rot"])).ordinal() % 2 == 1;
                                Rect::new(
                                    int(&pm["x"]),
                                    int(&pm["y"]),
                                    if r { mi.h } else { mi.w },
                                    if r { mi.w } else { mi.h },
                                )
                            })
                            .collect();
                        for s in pick_beacon_spots(b, &needs, &rects, &m.beacon_spots) {
                            blocked.extend(Rect::new(s.x, s.y, b.size, b.size).tiles());
                        }
                    }
                    blocked.extend(config.reserved_rects(m.w, m.h).iter().flat_map(|r| r.tiles()));
                    if let Some(hz) = &harness {
                        blocked.extend(tiles(&hz["tiles"]));
                    }
                    blocked.extend(tiles(&e["outside"]));
                    let srcs = if config.test_mode { Vec::new() } else { sources(&e["sources"]) };
                    let mut placement = common::kotlin::placement(p);
                    (placement.w, placement.h) = (m.w, m.h);
                    let spec = validation_spec(
                        &data,
                        &plan,
                        &config,
                        &placement,
                        &srcs,
                        false,
                        &HashSet::new(),
                        &outputs(&e["outputs"]),
                    );
                    let ours = place_drains(&es, &config, m.w, m.h, &blocked, &spec);
                    tally.record(
                        "placeDrains",
                        &at,
                        vec![
                            diff("ok", &ours.ok, &flag(&v["ok"])),
                            diff_entities(&ours.drains, &trial_entities(&v["drains"])),
                            diff("stuck", &ours.stuck, &tiles(&v["stuck"])),
                        ],
                    );
                }
                _ => {}
            }
        }
    }
}

#[test]
fn route_helpers_match_kotlin_trials() {
    let _data = DATA.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_ROUTE_HELPERS_FILTER").unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir("tests/golden/trials")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| {
        let s = p.file_name().unwrap().to_string_lossy().to_string();
        s.ends_with(".json.gz") && s.contains(&filter)
    });
    files.sort();
    assert!(files.len() >= 20 || !filter.is_empty(), "golden trials missing from tests/golden/trials");
    let mut tally = Tally::default();
    for f in &files {
        run_trial_file(f, &mut tally);
    }
    tally.report("route helpers in the trials");
}

// ---- tests/golden/route_helpers.json.gz: more calls of each function (RouteHelpersDump.java) ----

/// An entity list of a case: a list of the group, or one with some entities replaced and some added.
fn list_of(v: &Value, lists: &[Vec<PlacedEntity>]) -> Vec<PlacedEntity> {
    if let Some(i) = v.as_u64() {
        return lists[i as usize].clone();
    }
    let mut es = lists[v["base"].as_u64().unwrap_or_else(|| panic!("list: {}", v)) as usize].clone();
    for s in v["set"].as_array().unwrap() {
        es[s[0].as_u64().unwrap() as usize] = entity(&s[1]);
    }
    es.extend(entities(&v["add"]));
    es
}

/// A case's plan: the group's, the group's with other port ends, or its own.
fn plan_of<'p>(v: &Value, group: Option<&'p ProductionPlan>) -> Option<Cow<'p, ProductionPlan>> {
    if v.is_null() {
        return group.map(Cow::Borrowed);
    }
    if !v["full"].is_null() {
        return Some(Cow::Owned(ProductionPlan::parse(&v["full"].to_string()).expect("plan")));
    }
    let mut p = group.expect("the group's plan").clone();
    for e in v["ends"].as_array().unwrap() {
        p.ports[e[0].as_u64().unwrap() as usize].end = text(&e[1]).to_string();
    }
    Some(Cow::Owned(p))
}

fn int_map(v: &Value) -> HashMap<String, i32> {
    v.as_array().unwrap().iter().map(|p| (text(&p[0]).to_string(), int(&p[1]))).collect()
}
fn string_set(v: &Value) -> IndexSet<String> {
    names(v).into_iter().collect()
}
fn dmap(v: &Value) -> IndexMap<String, f64> {
    v.as_array().map(|a| a.iter().map(|p| (text(&p[0]).to_string(), num(&p[1]))).collect()).unwrap_or_default()
}
fn imap(v: &Value) -> IndexMap<String, i32> {
    v.as_array().unwrap().iter().map(|p| (text(&p[0]).to_string(), int(&p[1]))).collect()
}
fn machine_spec(v: &Value) -> MachineSpec {
    MachineSpec {
        product: text(&v["product"]).to_string(),
        ingredients: names(&v["ingredients"]).into_iter().collect(),
        output_rate: num(&v["output_rate"]),
        sink_rate: num(&v["sink_rate"]),
        demand: dmap(&v["demand"]),
        needs_fluid: string(&v["needs_fluid"]),
        fluid_in: imap(&v["fluid_in"]),
        fluid_out: imap(&v["fluid_out"]),
        products: dmap(&v["products"]),
        sinks: dmap(&v["sinks"]),
        beacon_need: int(&v["beacon_need"]),
        full_rates: dmap(&v["full_rates"]),
        fluid_demand: if v["fluid_demand"].is_null() { None } else { Some(dmap(&v["fluid_demand"])) },
        filter_aliases: v["filter_aliases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (text(&p[0]).to_string(), text(&p[1]).to_string()))
            .collect(),
        ..Default::default()
    }
}
/// A validation spec as RouteHelpersDump writes it; its inserter rates from [config], recipes from [data].
fn spec_of<'a>(s: &Value, data: &'a RootData, config: &'a RunConfiguration) -> ValidationSpec<'a> {
    let g = gc::game();
    ValidationSpec {
        machines: s["machines"].as_array().unwrap().iter().map(|m| (tile(&m[0]), machine_spec(&m[1]))).collect(),
        sources: sources(&s["sources"]),
        outputs: outputs(&s["outputs"]),
        pole_ring: int(&s["pole_ring"]),
        outside_allowed: tiles(&s["outside_allowed"]).into_iter().collect(),
        require_power: flag(&s["require_power"]),
        fluid_mode: text(&s["fluid_mode"]).to_string(),
        check_rates: flag(&s["check_rates"]),
        split_tolerance: num(&s["split_tolerance"]),
        inserter_rate: Box::new(move |n: &str, fb: bool, tb: bool| inserter_rate(&g, n, config, fb, tb)),
        recipe_info: Box::new(recipe_info_from(data)),
        beacon: if s["beacon"].is_null() {
            None
        } else {
            let b = &s["beacon"];
            Some(BeaconSpec {
                name: text(&b["name"]).to_string(),
                size: int(&b["size"]),
                supply: int(&b["supply"]),
                effectivity: num(&b["effectivity"]),
                slots: int(&b["slots"]),
                modules: names(&b["modules"]),
            })
        },
        heat: None,
        belt_stack: int(&s["belt_stack"]),
        spoilage: flag(&s["spoilage"]),
    }
}

/// One group of route_helpers.json.gz: a trial file's job (prepared as search/Trial.kt prepares it), a Pyanodon
/// block's or the unit tests' (as it is), and its cases.
fn run_group(g: &Value, tally: &mut Tally) {
    let name = text(&g["name"]);
    let base_data = load_root_data(text(&g["data"])).expect("game data");
    let prepared = flag(&g["prepare"]);
    let jobs: Vec<RunConfiguration> = g["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| {
            let c = RunConfiguration::parse(text(j)).expect("job");
            if prepared {
                prepare(&base_data, &c).1
            } else {
                c
            }
        })
        .collect();
    let data: RootData = if prepared {
        prepare(&base_data, &RunConfiguration::parse(text(&g["job"])).expect("job")).0
    } else {
        (*base_data).clone()
    };
    let group_plan: Option<ProductionPlan> =
        if g["plan"].is_null() { None } else { Some(ProductionPlan::parse(&g["plan"].to_string()).expect("plan")) };
    let lists: Vec<Vec<PlacedEntity>> = g["lists"].as_array().unwrap().iter().map(entities).collect();
    for (i, c) in g["cases"].as_array().unwrap().iter().enumerate() {
        let a = &c["args"];
        let r = &c["result"];
        let at = format!("{} case {}", name, i);
        let job = |v: &Value| &jobs[v.as_u64().unwrap() as usize];
        let ents = |k: &str| list_of(&a[k], &lists);
        let plan = || plan_of(&a["plan"], group_plan.as_ref());
        let f = text(&c["fn"]);
        match f {
            "ringPorts" => {
                let ours = ring_ports(
                    &ents("entities"),
                    &sources(&a["sources"]),
                    &outputs(&a["outputs"]),
                    int(&a["w"]),
                    int(&a["h"]),
                    text(&a["belt"]),
                );
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff("sources", &ours.sources, &sources(&r["sources"])),
                        diff("outputs", &ours.outputs, &outputs(&r["outputs"])),
                    ],
                );
            }
            "withPortEnds" => {
                let p = plan().expect("a plan");
                let ours = with_port_ends(
                    &ents("entities"),
                    &sources(&a["sources"]),
                    &outputs(&a["outputs"]),
                    &p,
                    job(&a["job"]),
                    int(&a["w"]),
                    int(&a["h"]),
                );
                // A fluid with a `chest` or `provider` end (old splits): the Kotlin version gave it an inserter and
                // a chest; it gets a void, or a note, now (docs/RUST_PORT.md, Kotlin bugs fixed). Judged by
                // behaviour: those outputs ended so, everything else as Kotlin's.
                let args_out = outputs(&a["outputs"]);
                let end_of = |port: i32| usize::try_from(port).ok().and_then(|i| p.ports.get(i)).map(|q| q.end.as_str());
                let fluid_sunk: Vec<&OutputSpec> = args_out
                    .iter()
                    .filter(|o| o.fluid && matches!(end_of(o.port), Some("chest") | Some("provider")))
                    .collect();
                if !fluid_sunk.is_empty() {
                    tally.record(f, &at, port_ends_fixed(&ours, &fluid_sunk, &end_of, r, &lists));
                    continue;
                }
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff("sources", &ours.sources, &sources(&r["sources"])),
                        diff("outputs", &ours.outputs, &outputs(&r["outputs"])),
                        diff_tile_sets("outside", ours.outside.iter(), &tiles(&r["outside"])),
                        diff("missing", &ours.missing, &names(&r["missing"])),
                    ],
                );
            }
            "walledPort" => {
                let p = plan().expect("a plan");
                let ours = walled_port(
                    &ents("entities"),
                    &sources(&a["sources"]),
                    &outputs(&a["outputs"]),
                    &p,
                    int(&a["w"]),
                    int(&a["h"]),
                );
                tally.record(f, &at, vec![diff("result", &ours, &string(r))]);
            }
            "exitRoom" => {
                let p = plan().expect("a plan");
                let es = ents("entities");
                let mut occ: HashMap<Tile, &PlacedEntity> = HashMap::new();
                for e in &es {
                    for t in e.rect().iter_tiles() {
                        occ.insert(t, e);
                    }
                }
                let room =
                    exit_room(&sources(&a["sources"]), &outputs(&a["outputs"]), &p, int(&a["w"]), int(&a["h"]), |t| {
                        occ.get(&t).copied()
                    });
                // A map: compared row by row.
                let mut ours: Vec<(Tile, String, bool)> =
                    room.iter().map(|(t, x)| (*t, x.item.clone(), x.line)).collect();
                let mut theirs: Vec<(Tile, String, bool)> =
                    r.as_array().unwrap().iter().map(|x| (tile(&x[0]), text(&x[1]).to_string(), flag(&x[2]))).collect();
                ours.sort_by_key(|e| (e.0.y, e.0.x));
                theirs.sort_by_key(|e| (e.0.y, e.0.x));
                tally.record(f, &at, vec![diff("room", &ours, &theirs)]);
            }
            "outwardOf" => {
                let (w, h) = (int(&a["w"]), int(&a["h"]));
                let ours: Vec<Dir> = tiles(&a["tiles"]).into_iter().map(|t| outward_of(t, w, h)).collect();
                let theirs: Vec<Dir> = r.as_array().unwrap().iter().map(|d| Dir::from_name(text(d))).collect();
                tally.record(f, &at, vec![diff("dirs", &ours, &theirs)]);
            }
            "fluidVoidAt" => {
                let ours = fluid_void_at(
                    text(&a["name"]),
                    text(&a["recipe"]),
                    tile(&a["pipe"]),
                    Dir::from_name(text(&a["toward"])),
                );
                let theirs = if r.is_null() { None } else { Some(entity(r)) };
                tally.record(f, &at, vec![diff("void", &ours, &theirs)]);
            }
            "addSurplusControl" => {
                let p = plan().expect("a plan");
                let groups: Vec<Rect> = a["groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|q| Rect::new(int(&q[0]), int(&q[1]), int(&q[2]), int(&q[3])))
                    .collect();
                let ours =
                    add_surplus_control(&ents("entities"), &p, job(&a["job"]), int(&a["w"]), int(&a["h"]), &groups);
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff("circuit wires", &ours.circuit_wires, &wires(&r["circuitWires"])),
                        diff("notes", &ours.notes, &names(&r["notes"])),
                    ],
                );
            }
            "addLoopGates" => {
                let p = plan();
                let items = &a["items"];
                let ours = add_loop_gates(&ents("entities"), &wires(&a["wires"]), |n| match items.as_str() {
                    Some("plan") => item_of_net(p.as_ref().expect("a plan"), n, false),
                    Some("plan_all") => item_of_net(p.as_ref().expect("a plan"), n, true),
                    _ => Some(text(&items["const"]).to_string()),
                });
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff_gate_wires(&ours.circuit_wires, &wires(&r["circuitWires"]), wires(&a["wires"]).len()),
                        diff("notes", &ours.notes, &names(&r["notes"])),
                    ],
                );
            }
            "placeDrains" => {
                let config = job(&a["job"]);
                let spec = spec_of(&a["spec"], &data, config);
                let blocked: IndexSet<Tile> = tiles(&a["blocked"]).into_iter().collect();
                let ours = place_drains(&ents("entities"), config, int(&a["w"]), int(&a["h"]), &blocked, &spec);
                tally.record(
                    f,
                    &at,
                    vec![
                        diff("ok", &ours.ok, &flag(&r["ok"])),
                        diff_entities(&ours.drains, &entities(&r["drains"])),
                        diff("stuck", &ours.stuck, &tiles(&r["stuck"])),
                    ],
                );
            }
            "addOverflowLast" | "addProviderLevel" => {
                let level = int_map(&a["level"]);
                let level = |i: &str| level.get(i).copied().unwrap_or(100);
                let outs = outputs(&a["outputs"]);
                let ours = if f == "addOverflowLast" {
                    add_overflow_last(&ents("entities"), &outs, &string_set(&a["stocked"]), level)
                } else {
                    let products: HashMap<String, Vec<String>> = a["products"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|p| (text(&p[0]).to_string(), names(&p[1])))
                        .collect();
                    add_provider_level(&ents("entities"), &outs, level, |rc| {
                        products.get(rc).cloned().unwrap_or_default()
                    })
                };
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff("gated", &ours.gated, &int(&r["gated"])),
                        diff("notes", &ours.notes, &names(&r["notes"])),
                    ],
                );
            }
            "withProviderBars" => {
                let ours = with_provider_bars(&ents("entities"), &outputs(&a["outputs"]), int(&a["slots"]));
                tally.record(f, &at, vec![diff_entities(&ours, &list_of(r, &lists))]);
            }
            "addOverflowAfterUser" => {
                let amount: HashMap<(String, String), i32> = a["amount"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| ((text(&p[0]).to_string(), text(&p[1]).to_string()), int(&p[2])))
                    .collect();
                let ours = add_overflow_after_user(
                    &ents("entities"),
                    &wires(&a["wires"]),
                    &outputs(&a["outputs"]),
                    &string_set(&a["stocked"]),
                    |rc, it| amount.get(&(rc.to_string(), it.to_string())).copied(),
                );
                tally.record(
                    f,
                    &at,
                    vec![
                        diff_entities(&ours.entities, &list_of(&r["entities"], &lists)),
                        diff("circuit wires", &ours.circuit_wires, &wires(&r["circuitWires"])),
                        diff("gated", &ours.gated, &int(&r["gated"])),
                        diff("notes", &ours.notes, &names(&r["notes"])),
                    ],
                );
            }
            other => panic!("function {}", other),
        }
    }
}

#[test]
fn route_helpers_match_kotlin_calls() {
    let _data = DATA.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_ROUTE_HELPERS_FILTER").unwrap_or_default();
    let golden = read_gz(std::path::Path::new("tests/golden/route_helpers.json.gz"));
    let mut tally = Tally::default();
    let mut groups = 0;
    for g in golden["groups"].as_array().unwrap() {
        if !text(&g["name"]).contains(&filter) {
            continue;
        }
        run_group(g, &mut tally);
        groups += 1;
    }
    assert!(
        groups >= 40 || !filter.is_empty(),
        "route_helpers.json.gz has {} groups, fewer than the 40 it was written with",
        groups
    );
    tally.report("route helpers' calls");
}

/// [with_port_ends] where a fluid had a `chest` or `provider` end (see the call): each such output has a void (a
/// `chest`; local, its sink a fluid void building), or a note saying why not; Kotlin's inserter and chest for it are
/// gone and nothing else is; the other outputs, the sources and the rest of the notes are Kotlin's.
fn port_ends_fixed<'p>(
    ours: &PortEnds,
    sunk: &[&OutputSpec],
    end_of: &dyn Fn(i32) -> Option<&'p str>,
    r: &Value,
    lists: &[Vec<PlacedEntity>],
) -> Vec<Option<String>> {
    let mut problems: Vec<Option<String>> = vec![diff("sources", &ours.sources, &sources(&r["sources"]))];
    let theirs_out = outputs(&r["outputs"]);
    let is_sunk = |o: &OutputSpec| sunk.iter().any(|s| s.port == o.port && s.tile == o.tile && s.item == o.item);
    let others = |v: &[OutputSpec]| v.iter().filter(|o| !is_sunk(o)).cloned().collect::<Vec<_>>();
    problems.push(diff("other outputs", &others(&ours.outputs), &others(&theirs_out)));
    let mut notes: Vec<String> = names(&r["missing"]).into_iter().collect();
    for s in sunk {
        let o = ours.outputs.iter().find(|o| is_sunk(o) && o.port == s.port && o.tile == s.tile).expect("the output");
        let noted = ours
            .missing
            .iter()
            .find(|m| {
                **m == format!("nothing destroys {}", s.item)
                    || **m == format!("no room for a void for {} at {}", s.item, s.tile)
                    || **m == format!("{} is a fluid: no provider for it at {}", s.item, s.tile)
            })
            .cloned();
        let ok = match end_of(s.port) {
            // (The sink is the overflow valve's tile; the building that destroys the fluid is a few tiles on.)
            Some("chest") => match o.sink {
                Some(t) => {
                    let void = gc::game().fluid_void(&s.item).map(|(n, _)| n);
                    o.local
                        && ours.entities.iter().any(|e| {
                            Some(&e.name) == void.as_ref() && (e.x - t.x).abs() + (e.y - t.y).abs() <= 12
                        })
                }
                None => noted.is_some() && !o.local,
            },
            _ => noted.is_some() && !o.local,
        };
        if !ok {
            problems.push(Some(format!("{} at {}: neither a void nor a note ({:?})", s.item, s.tile, o)));
        }
        if let (Some(n), None) = (noted, o.sink) {
            notes.push(n);
        }
    }
    let mut ours_notes = ours.missing.clone();
    ours_notes.sort();
    notes.sort();
    problems.push(diff("notes", &ours_notes, &notes));
    // Kotlin's entities not in ours: only its inserter and chest beside each such output's tile.
    let key = |e: &PlacedEntity| (e.name.clone(), e.x, e.y, e.dir);
    let ours_keys: HashSet<_> = ours.entities.iter().map(key).collect();
    let theirs = list_of(&r["entities"], lists);
    for e in theirs.iter().filter(|e| !ours_keys.contains(&key(e))) {
        let beside = sunk.iter().any(|s| (e.x - s.tile.x).abs() + (e.y - s.tile.y).abs() <= 2);
        if !(beside && matches!(e.kind, Kind::Inserter | Kind::Chest)) {
            problems.push(Some(format!("Kotlin's {} at ({},{}) is gone", e.name, e.x, e.y)));
        }
    }
    problems
}
