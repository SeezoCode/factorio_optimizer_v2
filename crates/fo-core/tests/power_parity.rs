//! Parity with the Kotlin version's power stages (src/main/kotlin/power). The golden files come from
//! tests/golden/src/TrialDump.java: every stage of the Kotlin trials (search/Trial.kt runTrial) of jobs at a few sizes
//! and seeds, in the order they ran. For each trial and each attempt of its stage 4 this test rebuilds the inputs the
//! Kotlin trial gave the power functions from the stages before (port ends, controls, the placement, and the Kotlin
//! outputs of the earlier power stages, so a difference does not carry on), calls the Rust port and compares:
//!
//! - harness: buildHarness(ringed sources, controlled entities, w, h, config, ringed outputs) in test mode: entities
//!   field by field in order, the tiles as a set, the warnings word for word;
//! - beacons: placeBeacons(controlled entities + harness, beacon, beaconNeeds(plan, placement), the lattice spots
//!   pickBeaconSpots keeps, w, h, reserved tiles): beacons and short machines;
//! - beacon lattice: beaconLattice(w, h, beacon, plan, per machine, pitch, static obstacles) as the model event has it;
//! - heat0 / heat1: placeHeatPipes before or after the poles: entities, pipes, ports, cold entities, ok;
//! - poles: placePoles over the box, ring and outside tiles (or the pole lattice): poles, wires, ok, uncovered tiles.
//!
//! The trials leave much of power/ uncalled (other poles, heat ports and seeds, test copies, valves, roboports, the
//! large pole search), so tests/golden/power.json.gz (tests/golden/src/PowerDump.java) has more calls of each public
//! function, with their arguments: variations of every attempt's stage inputs, every finished trial layout's test copy,
//! valves, seed requests and farm modules, and the Kotlin unit tests' cases (TestCopyTest, PowerLargeTest,
//! FloorplanTest, ExportedDataTest). The second test calls the Rust port on each and compares the whole result.
//!
//! Heat pipe calls that differ on purpose (equally cheap tiles leave the search in the order they were pushed, not
//! in Java's heap order) pass while they lay what was blessed (common::Blessed, tests/golden/blessed/power_parity_*).
//!
//! FO_POWER_FILTER=<text> runs only the golden files (trial files, groups of power.json.gz) whose name contains it.

mod common;
use common::root;
use fo_core::config::RunConfiguration;
use fo_core::data::load_root_data;
use fo_core::geom::{CircuitCondition, Dir, GroundTile, Kind, Layout, PlacedEntity, Rect, Tile};
use fo_core::plan::{beacon_spec, prepare, BeaconSpec, ProductionPlan};
use fo_core::power::*;
use fo_core::validate::{OutputSpec, SourceSpec};
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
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
fn string(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string())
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
fn cond(v: &Value) -> Option<CircuitCondition> {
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

/// A PlacedEntity as TrialDump wrote it (the Kotlin field names).
fn entity(v: &Value) -> PlacedEntity {
    let mut e = PlacedEntity::new(
        v["name"].as_str().unwrap(),
        kind(v["kind"].as_str().unwrap()),
        int(&v["x"]),
        int(&v["y"]),
        Dir::from_name(v["dir"].as_str().unwrap()),
    );
    e.w = int(&v["w"]);
    e.h = int(&v["h"]);
    e.recipe = string(&v["recipe"]);
    e.item = string(&v["item"]);
    e.fluid = string(&v["fluid"]);
    e.net = v["net"].as_i64().map(|x| x as i32);
    e.mirror = v["mirror"].as_bool().unwrap();
    e.drain = v["drain"].as_bool().unwrap();
    e.circuit = cond(&v["circuit"]);
    e.modules = strs(&v["modules"]);
    e.blacklist = strs(&v["blacklist"]);
    e.whitelist = strs(&v["whitelist"]);
    e.seeds = v["seeds"].as_array().map(|a| {
        a.iter().map(|s| (s["first"].as_str().unwrap().to_string(), int(&s["second"]), int(&s["third"]))).collect()
    });
    e.keep_at_most = v["keepAtMost"].as_f64();
    e.read_belt = v["readBelt"].as_bool().unwrap();
    e.read_contents = v["readContents"].as_bool().unwrap();
    e.request = v["request"].as_i64().map(|x| x as i32);
    e.bar = v["bar"].as_i64().map(|x| x as i32);
    e.logistic = cond(&v["logistic"]);
    e
}
fn entities(v: &Value) -> Vec<PlacedEntity> {
    v.as_array().unwrap_or_else(|| panic!("entities: {}", v)).iter().map(entity).collect()
}
fn source(v: &Value) -> SourceSpec {
    SourceSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        lane: int(&v["lane"]),
        port: int(&v["port"]),
        requester: v["requester"].as_bool().unwrap(),
        ..SourceSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}
fn output(v: &Value) -> OutputSpec {
    OutputSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        port: int(&v["port"]),
        local: v["local"].as_bool().unwrap(),
        sink: if v["sink"].is_null() { None } else { Some(tile(&v["sink"])) },
        bot: v["bot"].as_bool().unwrap(),
        ..OutputSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}
fn pairs(v: &Value) -> Vec<(usize, usize)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| (p["first"].as_u64().unwrap() as usize, p["second"].as_u64().unwrap() as usize))
        .collect()
}

/// search/Trial.kt heatPortTiles (search is not ported yet): the ring tiles of [edge], or of every side.
fn heat_port_tiles(edge: &str, w: i32, h: i32) -> Vec<Tile> {
    let sides: Vec<&str> = if edge == "any" { vec!["north", "east", "south", "west"] } else { vec![edge] };
    sides
        .into_iter()
        .flat_map(|side| -> Vec<Tile> {
            match side {
                "north" => (0..w).map(|x| Tile::new(x, -1)).collect(),
                "south" => (0..w).map(|x| Tile::new(x, h)).collect(),
                "west" => (0..h).map(|y| Tile::new(-1, y)).collect(),
                _ => (0..h).map(|y| Tile::new(w, y)).collect(),
            }
        })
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

/// [diff] of two tile sets, whose order is not part of the result: both sorted row by row first.
fn diff_tile_sets<'a>(what: &str, ours: impl Iterator<Item = &'a Tile>, theirs: &[Tile]) -> Option<String> {
    let sorted = |ts: Vec<Tile>| {
        let mut ts = ts;
        ts.sort_by_key(|t| (t.y, t.x));
        ts
    };
    diff(what, &sorted(ours.copied().collect()), &sorted(theirs.to_vec()))
}

/// Stage calls that agree (or are blessed) and are compared, per stage, and what differed.
#[derive(Default)]
struct Tally {
    stages: IndexMap<&'static str, (usize, usize)>,
    failures: Vec<String>,
    /// The large pole searches' results (tests/golden/power_large.json.gz).
    large: Vec<Value>,
    /// Calls that differ from Kotlin's on purpose ([Tally::record_ours]).
    blessed: Option<common::Blessed>,
}

impl Tally {
    fn record(&mut self, stage: &'static str, at: &str, problems: Vec<Option<String>>) {
        self.record_ours(stage, at, problems, None);
    }

    /// [Tally::record], where a call that differs from Kotlin's passes while [ours] is its blessed output.
    fn record_ours(
        &mut self,
        stage: &'static str,
        at: &str,
        problems: Vec<Option<String>>,
        ours: Option<&dyn std::fmt::Debug>,
    ) {
        let problems: Vec<String> = problems.into_iter().flatten().collect();
        let mut d = (!problems.is_empty()).then(|| problems.join("\n  "));
        if let (Some(b), Some(ours)) = (self.blessed.as_mut(), ours) {
            d = b.check(&format!("{} {}", at, stage), d, common::digest_of(ours));
        }
        let e = self.stages.entry(stage).or_insert((0, 0));
        e.1 += 1;
        match d {
            None => e.0 += 1,
            Some(d) => self.failures.push(format!("{} {}:\n  {}", at, stage, d)),
        }
    }
}

/// What the model event says about the trial (search/Trial.kt: w, h, seed, static obstacles, beacon spots, pole
/// lattice, beacon lattice).
struct Model {
    w: i32,
    h: i32,
    statics: IndexSet<Tile>,
    beacon_spots: Vec<Tile>,
    lattice: bool,
    beacon_lattice_on: bool,
}

/// One attempt's stage 4 so far, as the Kotlin trial had it.
#[derive(Default)]
struct Attempt {
    ends: Option<Value>,
    ctl: Vec<PlacedEntity>,
    harness: Option<Value>,
    beacons: Vec<PlacedEntity>,
    drains: Vec<PlacedEntity>,
    heat0: Option<Value>,
    poles: Vec<PlacedEntity>,
}

fn run_file(path: &std::path::Path, tally: &mut Tally) {
    let g = read_gz(path);
    let name = g["name"].as_str().unwrap().to_string();
    let base_data = load_root_data(g["data"].as_str().unwrap()).expect("game data");
    let text = std::fs::read_to_string(common::job_file(g["file"].as_str().unwrap())).expect("job file");
    let config0 = RunConfiguration::parse(&text).expect("job");
    let (data, config) = prepare(&base_data, &config0);
    let plan = ProductionPlan::parse(&g["plan"].to_string()).expect("plan");
    let bspec = beacon_spec(&data, &config).expect("beacon").filter(|_| plan.machines.iter().any(|m| m.beacons > 0));
    let heat_first = config.heat.mode != "off" && !config.heat.poles;
    for t in g["trials"].as_array().unwrap() {
        let mut model: Option<Model> = None;
        let mut placement: Option<Value> = None;
        let mut attempt = Attempt::default();
        let mut k = 0;
        let trial = format!("{} {} seed {}", name, t["size"], t["seed"]);
        for ev in t["events"].as_array().unwrap() {
            let stage = ev[0].as_str().unwrap();
            let v = &ev[1];
            let at = format!("{} attempt {}", trial, k);
            match stage {
                "model" => {
                    let m = Model {
                        w: int(&v[0]),
                        h: int(&v[1]),
                        statics: tiles(&v[3]).into_iter().collect(),
                        beacon_spots: tiles(&v[4]),
                        lattice: v[5].as_bool().unwrap(),
                        beacon_lattice_on: v[6].as_bool().unwrap(),
                    };
                    if let (Some(b), true) = (&bspec, m.beacon_lattice_on) {
                        let bc = config.beacons.as_ref().unwrap();
                        let ours = beacon_lattice(m.w, m.h, b, &plan, bc.per_machine, bc.pitch, &m.statics);
                        tally.record("beacon lattice", &trial, vec![diff("spots", &ours, &m.beacon_spots)]);
                    }
                    // The heat lattice's rows are static obstacles.
                    let rows = heat_lattice_tiles(&config, m.w, m.h);
                    let missing = rows.iter().filter(|r| !m.statics.contains(*r)).count();
                    let stage = if rows.is_empty() { "heat lattice (none)" } else { "heat lattice" };
                    tally.record(stage, &trial, vec![diff("rows not in the obstacles", &missing, &0)]);
                    model = Some(m);
                }
                "start" | "anneal" | "spread" | "nudge" => {
                    if !v[1].is_null() {
                        placement = Some(v[1].clone());
                    }
                }
                "ringed" => {
                    k = int(&v[0]);
                    attempt = Attempt::default();
                }
                "ends" => attempt.ends = Some(v.clone()),
                "control" => attempt.ctl = entities(&v[2]["entities"]),
                "harness" => {
                    let m = model.as_ref().unwrap();
                    let ends = attempt.ends.as_ref().unwrap();
                    if !config.test_mode {
                        tally.record(
                            "harness (none: not test mode)",
                            &at,
                            vec![diff("no harness", &v.is_null(), &true)],
                        );
                        continue;
                    }
                    let sources: Vec<SourceSpec> = ends["sources"].as_array().unwrap().iter().map(source).collect();
                    let outputs: Vec<OutputSpec> = ends["outputs"].as_array().unwrap().iter().map(output).collect();
                    let ours = build_harness(&sources, &attempt.ctl, m.w, m.h, &config, &outputs);
                    tally.record(
                        "harness",
                        &at,
                        vec![
                            diff_entities(&ours.entities, &entities(&v["entities"])),
                            diff_tile_sets("tiles", ours.tiles.iter(), &tiles(&v["tiles"])),
                            diff("warnings", &ours.warnings, &strs(&v["warnings"]).unwrap()),
                        ],
                    );
                    attempt.harness = Some(v.clone());
                }
                "beacons" => {
                    let m = model.as_ref().unwrap();
                    let Some(b) = &bspec else {
                        tally.record("beacons (none: no beacon)", &at, vec![diff("no beacons", &v.is_null(), &true)]);
                        continue;
                    };
                    let p = placement.as_ref().unwrap();
                    let placed: IndexMap<usize, Tile> = p["machines"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|pm| (pm["id"].as_u64().unwrap() as usize, Tile::new(int(&pm["x"]), int(&pm["y"]))))
                        .collect();
                    let needs = beacon_needs(&plan, &placed);
                    let spots = if m.beacon_spots.is_empty() {
                        Vec::new()
                    } else {
                        let rects: Vec<Rect> = p["machines"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|pm| {
                                let mi = &plan.machines[pm["id"].as_u64().unwrap() as usize];
                                let r = Dir::from_name(pm["rot"].as_str().unwrap()).ordinal() % 2 == 1;
                                Rect::new(
                                    int(&pm["x"]),
                                    int(&pm["y"]),
                                    if r { mi.h } else { mi.w },
                                    if r { mi.w } else { mi.h },
                                )
                            })
                            .collect();
                        pick_beacon_spots(b, &needs, &rects, &m.beacon_spots)
                    };
                    let reserved: IndexSet<Tile> =
                        config.reserved_rects(m.w, m.h).iter().flat_map(|r| r.tiles()).collect();
                    let mut es = attempt.ctl.clone();
                    if let Some(hz) = &attempt.harness {
                        es.extend(entities(&hz["entities"]));
                    }
                    let ours = place_beacons(&es, b, &needs, &spots, m.w, m.h, &reserved);
                    tally.record(
                        "beacons",
                        &at,
                        vec![
                            diff_entities(&ours.beacons, &entities(&v["beacons"])),
                            diff("short", &ours.short, &tiles(&v["short"])),
                        ],
                    );
                    attempt.beacons = entities(&v["beacons"]);
                }
                "drains" => {
                    // (route.placeDrains: not part of power; its drains go on as the Kotlin trial had them.)
                    attempt.drains = if v.is_null() { Vec::new() } else { entities(&v["drains"]) };
                }
                "heat0" | "heat1" => {
                    let m = model.as_ref().unwrap();
                    // heat0: what is built before the poles; heat1: that (as heat0 left it) and the poles.
                    let built: Vec<PlacedEntity> = if stage == "heat0" {
                        built_of(&attempt)
                    } else {
                        let mut b = match &attempt.heat0 {
                            Some(h0) => entities(&h0["entities"]),
                            None => built_of(&attempt),
                        };
                        b.extend(attempt.poles.iter().cloned());
                        b
                    };
                    let runs = config.heat.mode != "off" && (heat_first == (stage == "heat0"));
                    let stage_name: &'static str = if stage == "heat0" { "heat0" } else { "heat1" };
                    if !runs {
                        let none = if stage == "heat0" { "heat0 (none)" } else { "heat1 (none)" };
                        tally.record(none, &at, vec![diff("no heat", &v.is_null(), &true)]);
                        continue;
                    }
                    let rows = heat_lattice_tiles(&config, m.w, m.h);
                    let ours = place_heat_pipes(
                        &built,
                        m.w,
                        m.h,
                        &heat_port_tiles(&config.heat.edge, m.w, m.h),
                        config.heat.poles,
                        true,
                        config.heat.ports,
                        &rows,
                    );
                    tally.record_ours(
                        stage_name,
                        &at,
                        vec![
                            diff("ok", &ours.ok, &v["ok"].as_bool().unwrap()),
                            diff_entities(&ours.entities, &entities(&v["entities"])),
                            diff_entities(&ours.pipes, &entities(&v["pipes"])),
                            diff("ports", &ours.ports, &tiles(&v["ports"])),
                            diff_entities(&ours.cold, &entities(&v["cold"])),
                        ],
                        Some(&ours),
                    );
                    if stage == "heat0" {
                        attempt.heat0 = Some(v.clone());
                    }
                }
                "poles" => {
                    let m = model.as_ref().unwrap();
                    let (theirs_poles, theirs_wires, theirs_ok, theirs_unc) =
                        (entities(&v[0]), pairs(&v[1]), v[2].as_bool().unwrap(), tiles(&v[3]));
                    attempt.poles = theirs_poles.clone();
                    if config.power.mode == "none" {
                        continue;
                    }
                    let mut es = match &attempt.heat0 {
                        Some(h0) => entities(&h0["entities"]),
                        None => built_of(&attempt),
                    };
                    if let Some(h0) = &attempt.heat0 {
                        es.extend(entities(&h0["pipes"]));
                    }
                    let reserved: IndexSet<Tile> =
                        config.reserved_rects(m.w, m.h).iter().flat_map(|r| r.tiles()).collect();
                    let ours = if m.lattice {
                        place_poles(&es, &[], &config.power.pole, &pole_lattice(m.w, m.h, &config.power.pole))
                    } else {
                        // Outside the box: the harness's tiles and the port ends', once each, in the golden's order.
                        let mut outside: IndexSet<Tile> = IndexSet::new();
                        if let Some(hz) = &attempt.harness {
                            outside.extend(tiles(&hz["tiles"]));
                        }
                        outside.extend(tiles(&attempt.ends.as_ref().unwrap()["outside"]));
                        let extra: Vec<Tile> = outside
                            .iter()
                            .flat_map(|t| {
                                (-2..=2).flat_map(move |dy| (-2..=2).map(move |dx| Tile::new(t.x + dx, t.y + dy)))
                            })
                            .collect();
                        let cands: Vec<Tile> = pole_candidates(m.w, m.h, config.power.allow_outside_ring, &extra)
                            .into_iter()
                            .filter(|t| !reserved.contains(t))
                            .collect();
                        place_poles(&es, &cands, &config.power.pole, &[])
                    };
                    let our_unc: Vec<Tile> = ours.uncovered.iter().map(|e| e.tile()).collect();
                    tally.record(
                        "poles",
                        &at,
                        vec![
                            diff_entities(&ours.poles, &theirs_poles),
                            diff("wires", &ours.wires, &theirs_wires),
                            diff("ok", &ours.ok, &theirs_ok),
                            diff("uncovered", &our_unc, &theirs_unc),
                        ],
                    );
                }
                _ => {}
            }
        }
    }
}

/// The entities built before heat and poles: controlled entities, harness, beacons, drains.
fn built_of(a: &Attempt) -> Vec<PlacedEntity> {
    let mut b = a.ctl.clone();
    if let Some(hz) = &a.harness {
        b.extend(entities(&hz["entities"]));
    }
    b.extend(a.beacons.iter().cloned());
    b.extend(a.drains.iter().cloned());
    b
}

#[test]
fn power_stages_match_kotlin() {
    let _data = DATA.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_POWER_FILTER").unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir("tests/golden/trials")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| {
        let s = p.file_name().unwrap().to_string_lossy().to_string();
        s.ends_with(".json.gz") && s.contains(&filter)
    });
    files.sort();
    assert!(files.len() >= 20 || !filter.is_empty(), "golden trials missing from tests/golden/trials");
    let mut tally = Tally { blessed: Some(common::Blessed::load("power_parity_stages")), ..Tally::default() };
    for f in &files {
        let before: Vec<(usize, usize)> = tally.stages.values().copied().collect();
        run_file(f, &mut tally);
        let calls: usize =
            tally.stages.values().map(|v| v.1).sum::<usize>() - before.iter().map(|v| v.1).sum::<usize>();
        eprintln!("{}: {} stage calls", f.file_name().unwrap().to_string_lossy(), calls);
    }
    tally.blessed.as_ref().unwrap().save();
    for (stage, (ok, n)) in &tally.stages {
        eprintln!("{:>15}: {}/{} agree or blessed", stage, ok, n);
    }
    let shown: Vec<&String> = tally.failures.iter().take(20).collect();
    assert!(
        tally.failures.is_empty(),
        "{} failures (first {}):\n{}",
        tally.failures.len(),
        shown.len(),
        shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
    );
}

// ---- tests/golden/power.json.gz: more calls of each function (PowerDump.java) ----

fn names(v: &Value) -> IndexSet<String> {
    v.as_array().unwrap_or_else(|| panic!("names: {}", v)).iter().map(|s| s.as_str().unwrap().to_string()).collect()
}
fn tile_set(v: &Value) -> IndexSet<Tile> {
    tiles(v).into_iter().collect()
}
/// A Map<Tile, Int> as PowerDump writes it ({"$map": [[tile, n], ...]}).
fn tile_counts(v: &Value) -> IndexMap<Tile, i32> {
    v["$map"].as_array().unwrap().iter().map(|p| (tile(&p[0]), int(&p[1]))).collect()
}
fn beacon_of(v: &Value) -> BeaconSpec {
    BeaconSpec {
        name: v["name"].as_str().unwrap().to_string(),
        size: int(&v["size"]),
        supply: int(&v["supply"]),
        effectivity: num(&v["effectivity"]),
        slots: int(&v["slots"]),
        modules: strs(&v["modules"]).unwrap(),
    }
}
fn rect_of(v: &Value) -> Rect {
    Rect::new(int(&v["x"]), int(&v["y"]), int(&v["w"]), int(&v["h"]))
}
fn sources_of(v: &Value) -> Vec<SourceSpec> {
    v.as_array().unwrap().iter().map(source).collect()
}
fn outputs_of(v: &Value) -> Vec<OutputSpec> {
    v.as_array().unwrap().iter().map(output).collect()
}
fn flag(v: &Value) -> bool {
    v.as_bool().unwrap_or_else(|| panic!("boolean: {}", v))
}

/// A layout as PowerDump writes it: its entities by index into the group's entity lists.
fn layout_of(v: &Value, lists: &[Vec<PlacedEntity>]) -> Layout {
    Layout {
        w: int(&v["w"]),
        h: int(&v["h"]),
        entities: lists[v["entities"].as_u64().unwrap() as usize].clone(),
        wires: pairs(&v["wires"]),
        label: v["label"].as_str().unwrap().to_string(),
        tiles: v["tiles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| GroundTile { name: t["name"].as_str().unwrap().to_string(), x: int(&t["x"]), y: int(&t["y"]) })
            .collect(),
        circuit_wires: v["circuitWires"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| (t["first"].as_u64().unwrap() as usize, t["second"].as_u64().unwrap() as usize, int(&t["third"])))
            .collect(),
    }
}

fn diff_layouts(ours: &Layout, theirs: &Layout) -> Vec<Option<String>> {
    vec![
        diff("size", &(ours.w, ours.h), &(theirs.w, theirs.h)),
        diff_entities(&ours.entities, &theirs.entities),
        diff("wires", &ours.wires, &theirs.wires),
        diff("label", &ours.label, &theirs.label),
        diff("tiles", &ours.tiles, &theirs.tiles),
        diff("circuit wires", &ours.circuit_wires, &theirs.circuit_wires),
    ]
}

/// One group of power.json.gz: a trial file's job (prepared as search/Trial.kt prepares it) or the unit tests' job (as
/// it is, as the Kotlin tests parse it), and its cases.
fn run_group(g: &Value, tally: &mut Tally) {
    let name = g["name"].as_str().unwrap();
    let base_data = load_root_data(g["data"].as_str().unwrap()).expect("game data");
    let config0 = RunConfiguration::parse(g["job"].as_str().unwrap()).expect("job");
    let (data, config) =
        if g["plan"].is_null() { ((*base_data).clone(), config0) } else { prepare(&base_data, &config0) };
    let plan =
        if g["plan"].is_null() { None } else { Some(ProductionPlan::parse(&g["plan"].to_string()).expect("plan")) };
    let lists: Vec<Vec<PlacedEntity>> = g["lists"].as_array().unwrap().iter().map(entities).collect();
    let list = |v: &Value| -> &[PlacedEntity] { &lists[v.as_u64().unwrap_or_else(|| panic!("list: {}", v)) as usize] };
    for (i, c) in g["cases"].as_array().unwrap().iter().enumerate() {
        let a = &c["args"];
        let r = &c["result"];
        let at = format!("{} case {}", name, i);
        match c["fn"].as_str().unwrap() {
            "placePoles" => {
                let cands: Vec<Tile> = if a["cands"].is_null() {
                    Vec::new()
                } else {
                    let cs = &a["cands"];
                    let minus = tile_set(&cs["minus"]);
                    pole_candidates(int(&cs["w"]), int(&cs["h"]), flag(&cs["ring"]), &tiles(&cs["extra"]))
                        .into_iter()
                        .filter(|t| !minus.contains(t))
                        .collect()
                };
                let ours = place_poles(list(&a["entities"]), &cands, a["pole"].as_str().unwrap(), &tiles(&a["fixed"]));
                // (The large search runs past LARGE_POLE_SEARCH candidates that fit; these boxes are far past it.)
                if cands.len() > LARGE_POLE_SEARCH {
                    // The large search's bridging was fixed (docs/RUST_PORT.md, Kotlin bugs fixed): judged against
                    // Kotlin's result for what it reaches, and against tests/golden/power_large.json.gz (this
                    // version's own, FO_BLESS) for the rest.
                    let theirs_poles = entities(&r["poles"]).len();
                    let theirs_uncovered = entities(&r["uncovered"]).len();
                    let mut problems = vec![];
                    if flag(&r["ok"]) && !ours.ok {
                        problems.push("ok: Kotlin's was, ours is not".to_string());
                    }
                    if ours.disconnected && !flag(&r["disconnected"]) {
                        problems.push("disconnected: ours is, Kotlin's was not".to_string());
                    }
                    if ours.uncovered.len() > theirs_uncovered {
                        problems.push(format!("uncovered: {} against Kotlin's {}", ours.uncovered.len(), theirs_uncovered));
                    }
                    if flag(&r["ok"]) && ours.poles.len() as f64 > theirs_poles as f64 * 1.05 + 2.0 {
                        problems.push(format!("poles: {} against Kotlin's {}", ours.poles.len(), theirs_poles));
                    }
                    eprintln!(
                        "{at} placePoles (large): ok {} (Kotlin {}), {} poles (Kotlin {}), {} uncovered (Kotlin {})",
                        ours.ok,
                        flag(&r["ok"]),
                        ours.poles.len(),
                        theirs_poles,
                        ours.uncovered.len(),
                        theirs_uncovered
                    );
                    tally.record("placePoles (large)", &at, problems.into_iter().map(Some).collect());
                    let poles: Vec<Value> =
                        ours.poles.iter().map(|e| serde_json::json!([e.name, e.x, e.y])).collect();
                    let uncovered: Vec<Value> =
                        ours.uncovered.iter().map(|e| serde_json::json!([e.name, e.x, e.y])).collect();
                    tally.large.push(serde_json::json!({
                        "at": at,
                        "poles": poles,
                        "wires": ours.wires,
                        "ok": ours.ok,
                        "uncovered": uncovered,
                        "disconnected": ours.disconnected,
                    }));
                    continue;
                }
                tally.record(
                    "placePoles",
                    &at,
                    vec![
                        diff_entities(&ours.poles, &entities(&r["poles"])),
                        diff("wires", &ours.wires, &pairs(&r["wires"])),
                        diff("ok", &ours.ok, &flag(&r["ok"])),
                        diff_entities(&ours.uncovered, &entities(&r["uncovered"])),
                        diff("disconnected", &ours.disconnected, &flag(&r["disconnected"])),
                    ],
                );
            }
            "poleLattice" => {
                let ours = pole_lattice(int(&a["w"]), int(&a["h"]), a["pole"].as_str().unwrap());
                tally.record("poleLattice", &at, vec![diff("tiles", &ours, &tiles(r))]);
            }
            "placeHeatPipes" => {
                let ours = place_heat_pipes(
                    list(&a["entities"]),
                    int(&a["w"]),
                    int(&a["h"]),
                    &tiles(&a["ports"]),
                    flag(&a["poles"]),
                    flag(&a["ring"]),
                    int(&a["maxPorts"]),
                    &tile_set(&a["seeds"]),
                );
                tally.record_ours(
                    "placeHeatPipes",
                    &at,
                    vec![
                        diff("ok", &ours.ok, &flag(&r["ok"])),
                        diff_entities(&ours.entities, list(&r["entities"])),
                        diff_entities(&ours.pipes, &entities(&r["pipes"])),
                        diff("ports", &ours.ports, &tiles(&r["ports"])),
                        diff_entities(&ours.cold, &entities(&r["cold"])),
                    ],
                    Some(&ours),
                );
            }
            "heatLatticeTiles" => {
                let job = RunConfiguration::parse(a["job"].as_str().unwrap()).expect("job");
                let ours: Vec<Tile> = heat_lattice_tiles(&job, int(&a["w"]), int(&a["h"])).into_iter().collect();
                tally.record("heatLatticeTiles", &at, vec![diff("tiles", &ours, &tiles(r))]);
            }
            "buildHarness" => {
                let ours = build_harness(
                    &sources_of(&a["sources"]),
                    list(&a["entities"]),
                    int(&a["w"]),
                    int(&a["h"]),
                    &config,
                    &outputs_of(&a["outputs"]),
                );
                tally.record(
                    "buildHarness",
                    &at,
                    vec![
                        diff_entities(&ours.entities, &entities(&r["entities"])),
                        diff_tile_sets("tiles", ours.tiles.iter(), &tiles(&r["tiles"])),
                        diff("warnings", &ours.warnings, &strs(&r["warnings"]).unwrap()),
                    ],
                );
            }
            "testCopy" => {
                let ours = test_copy(
                    &layout_of(&a["layout"], &lists),
                    &sources_of(&a["sources"]),
                    &outputs_of(&a["outputs"]),
                    &config,
                );
                let mut problems = diff_layouts(&ours.layout, &layout_of(&r["layout"], &lists));
                problems.push(diff("warnings", &ours.warnings, &strs(&r["warnings"]).unwrap()));
                tally.record("testCopy", &at, problems);
            }
            "withOverflowValves" => {
                let ours = with_overflow_valves(
                    &layout_of(&a["layout"], &lists),
                    &outputs_of(&a["outputs"]),
                    flag(&a["byproducts"]),
                    &names(&a["targets"]),
                );
                tally.record("withOverflowValves", &at, diff_layouts(&ours, &layout_of(r, &lists)));
            }
            "withSeedRequests" => {
                let seeds: Vec<String> = names(&a["seeds"]).into_iter().collect();
                let ours = with_seed_requests(&layout_of(&a["layout"], &lists), &seeds, &data, &names(&a["carriers"]));
                tally.record("withSeedRequests", &at, diff_layouts(&ours, &layout_of(r, &lists)));
            }
            "withFarmModules" => {
                let ours = with_farm_modules(&layout_of(&a["layout"], &lists), &data, &config);
                tally.record("withFarmModules", &at, diff_layouts(&ours, &layout_of(r, &lists)));
            }
            "placeRoboports" => {
                let ours = place_roboports(
                    list(&a["entities"]),
                    &tiles(&a["chests"]),
                    int(&a["w"]),
                    int(&a["h"]),
                    &tile_set(&a["taken"]),
                );
                tally.record(
                    "placeRoboports",
                    &at,
                    vec![
                        diff_entities(&ours.roboports, &entities(&r["roboports"])),
                        diff("notes", &ours.notes, &strs(&r["notes"]).unwrap()),
                    ],
                );
            }
            "placeBeacons" => {
                let ours = place_beacons(
                    list(&a["entities"]),
                    &beacon_of(&a["spec"]),
                    &tile_counts(&a["needs"]),
                    &tiles(&a["lattice"]),
                    int(&a["w"]),
                    int(&a["h"]),
                    &tile_set(&a["keepFree"]),
                );
                tally.record(
                    "placeBeacons",
                    &at,
                    vec![
                        diff_entities(&ours.beacons, &entities(&r["beacons"])),
                        diff("short", &ours.short, &tiles(&r["short"])),
                    ],
                );
            }
            "pickBeaconSpots" => {
                let rects: Vec<Rect> = a["rects"].as_array().unwrap().iter().map(rect_of).collect();
                let ours =
                    pick_beacon_spots(&beacon_of(&a["spec"]), &tile_counts(&a["needs"]), &rects, &tiles(&a["spots"]));
                tally.record("pickBeaconSpots", &at, vec![diff("spots", &ours, &tiles(r))]);
            }
            "beaconLattice" => {
                let pitch = a["pitch"].as_i64().map(|p| p as i32);
                let ours = beacon_lattice(
                    int(&a["w"]),
                    int(&a["h"]),
                    &beacon_of(&a["spec"]),
                    plan.as_ref().expect("plan"),
                    int(&a["perMachine"]),
                    pitch,
                    &tile_set(&a["blocked"]),
                );
                tally.record("beaconLattice", &at, vec![diff("spots", &ours, &tiles(r))]);
            }
            "beaconNeeds" => {
                let placed: IndexMap<usize, Tile> = a["placed"]["$map"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (p[0].as_u64().unwrap() as usize, tile(&p[1])))
                    .collect();
                let ours = beacon_needs(plan.as_ref().expect("plan"), &placed);
                tally.record("beaconNeeds", &at, vec![diff("needs", &ours, &tile_counts(r))]);
            }
            other => panic!("{}: unknown function {}", at, other),
        }
    }
}

#[test]
fn power_cases_match_kotlin() {
    let _data = DATA.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_POWER_FILTER").unwrap_or_default();
    let path = std::path::Path::new("tests/golden/power.json.gz");
    assert!(path.exists(), "tests/golden/power.json.gz missing");
    let golden = read_gz(path);
    let mut tally = Tally { blessed: Some(common::Blessed::load("power_parity_cases")), ..Tally::default() };
    for g in golden["groups"].as_array().unwrap() {
        if g["name"].as_str().unwrap().contains(&filter) {
            run_group(g, &mut tally);
        }
    }
    if filter.is_empty() {
        let large = Value::Array(std::mem::take(&mut tally.large));
        if common::blessing() {
            common::bless("power_large.json.gz", &large);
        } else {
            let before = common::golden("power_large.json.gz");
            let (a, b) = (large.as_array().unwrap(), before.as_array().unwrap());
            if a.len() != b.len() {
                tally.failures.push(format!("large pole searches: {} against the golden's {}", a.len(), b.len()));
            }
            for (x, y) in a.iter().zip(b) {
                if x != y {
                    tally.failures.push(format!(
                        "{} placePoles (large): differs from tests/golden/power_large.json.gz (FO_BLESS=1 after review)",
                        x["at"].as_str().unwrap()
                    ));
                }
            }
        }
    }
    tally.blessed.as_ref().unwrap().save();
    for (f, (ok, n)) in &tally.stages {
        eprintln!("{:>20}: {}/{} agree or blessed", f, ok, n);
    }
    let shown: Vec<&String> = tally.failures.iter().take(20).collect();
    assert!(
        tally.failures.is_empty(),
        "{} failures (first {}):\n{}",
        tally.failures.len(),
        shown.len(),
        shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
    );
}
