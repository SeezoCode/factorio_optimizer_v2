//! The Kotlin version's tests of power/ (src/test/kotlin): TestCopyTest, PowerLargeTest, BeaconTest's placement,
//! FloorplanTest's roboports and ExportedDataTest's local fluid sinks. tests/power_parity.rs compares the same functions
//! with the Kotlin results on these cases and many more; these check what each case is for.

mod common;
use common::root;
use fo_core::config::RunConfiguration;
use fo_core::data::game_constants::{self as gc, game};
use fo_core::data::load_root_data;
use fo_core::geom::{Dir, Kind, Layout, PlacedEntity, Tile};
use fo_core::plan::{beacon_spec, in_beacon_range};
use fo_core::power::*;
use fo_core::util::jmath::hypot;
use fo_core::validate::{OutputSpec, SourceSpec};
use indexmap::{IndexMap, IndexSet};
use std::sync::Mutex;

/// The tests share the game tables of the data loaded last: one at a time.
static DATA: Mutex<()> = Mutex::new(());

/// recipes.json loaded and the job src/test/resources/jobs/[name].json (TestData.job), under the data lock.
fn setup(name: &str) -> (std::sync::MutexGuard<'static, ()>, RunConfiguration) {
    let guard = DATA.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_current_dir(root()).expect("cd to the repository");
    load_root_data("recipes.json").expect("recipes.json");
    let config = RunConfiguration::load(&format!("src/test/resources/jobs/{}.json", name)).expect("job");
    (guard, config)
}

fn fluid_entity(name: &str, kind: Kind, x: i32, y: i32, dir: Dir, fluid: &str) -> PlacedEntity {
    PlacedEntity { fluid: Some(fluid.to_string()), ..PlacedEntity::new(name, kind, x, y, dir) }
}

fn fluid_source(t: Tile, item: &str, rate: f64) -> SourceSpec {
    SourceSpec { fluid: true, ..SourceSpec::new(t, item, rate) }
}

fn of_kind(l: &Layout, k: Kind) -> Vec<&PlacedEntity> {
    l.entities.iter().filter(|e| e.kind == k).collect()
}

// ---- TestCopyTest: the test copy's feeds sit where the port's entity connects, also on the box corners ----

#[test]
fn a_corner_pipe_to_ground_port_is_fed_on_its_open_side() {
    let (_g, config) = setup("t1");
    // As in acid_east: water arrives at the top-right corner through a pipe-to-ground open to the north. East of it
    // the infinity pipe would touch the closed side and the plant would get no water.
    let water = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 8, 0, Dir::N, "water");
    let acid = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 0, 8, Dir::S, "sulfuric-acid");
    let layout = Layout::new(9, 9, vec![water.clone(), acid.clone()]);
    let out = OutputSpec { fluid: true, ..OutputSpec::new(acid.tile(), "sulfuric-acid", 50.0) };
    let tc = test_copy(&layout, &[fluid_source(water.tile(), "water", 100.0)], &[out], &config);
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    let pipes = of_kind(&tc.layout, Kind::InfinityPipe);
    let w: Vec<_> = pipes.iter().filter(|p| p.fluid.as_deref() == Some("water")).collect();
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].tile(), Tile::new(8, -1));
    let a: Vec<_> = pipes.iter().filter(|p| p.fluid.as_deref() == Some("sulfuric-acid") && p.drain).collect();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].tile(), Tile::new(0, 9));
}

#[test]
fn a_pipe_to_ground_whose_open_side_faces_the_box_gets_no_feed() {
    let (_g, config) = setup("t1");
    let water = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 8, 0, Dir::W, "water");
    let tc =
        test_copy(&Layout::new(9, 9, vec![water.clone()]), &[fluid_source(water.tile(), "water", 100.0)], &[], &config);
    assert!(of_kind(&tc.layout, Kind::InfinityPipe).is_empty());
    assert_eq!(tc.warnings.len(), 1);
}

#[test]
fn feeds_of_two_fluids_never_touch() {
    let (_g, config) = setup("t1");
    // Oil leaves east at (8,1); water's corner pipe at (8,0) would take east too, next to the oil feed, so it goes north.
    let oil = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 8, 1, Dir::E, "crude-oil");
    let water = fluid_entity(gc::PIPE, Kind::Pipe, 8, 0, Dir::N, "water");
    let sources = [fluid_source(oil.tile(), "crude-oil", 100.0), fluid_source(water.tile(), "water", 100.0)];
    let tc = test_copy(&Layout::new(9, 9, vec![oil, water]), &sources, &[], &config);
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    let pipes = of_kind(&tc.layout, Kind::InfinityPipe);
    let at =
        |f: &str| -> Vec<Tile> { pipes.iter().filter(|p| p.fluid.as_deref() == Some(f)).map(|p| p.tile()).collect() };
    assert_eq!(at("crude-oil"), vec![Tile::new(9, 1)]);
    assert_eq!(at("water"), vec![Tile::new(8, -1)]);
}

#[test]
fn a_local_sinks_chest_becomes_an_infinity_chest_and_gets_no_loader() {
    let (_g, config) = setup("t1");
    let belt = PlacedEntity::new("fast-transport-belt", Kind::Belt, 3, 1, Dir::E);
    let ins = PlacedEntity::new("fast-inserter", Kind::Inserter, 3, 2, Dir::N);
    let chest = PlacedEntity::new("steel-chest", Kind::Chest, 3, 3, Dir::N);
    let out = OutputSpec { local: true, ..OutputSpec::new(belt.tile(), "iron-plate", 0.05) };
    let tc = test_copy(&Layout::new(9, 9, vec![belt, ins, chest]), &[], &[out], &config);
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    assert!(tc.layout.entities.iter().all(|e| e.kind != Kind::LoaderIn && e.kind != Kind::LoaderOut));
    let chests = of_kind(&tc.layout, Kind::InfinityChest);
    assert_eq!(chests.len(), 1);
    assert_eq!(chests[0].tile(), Tile::new(3, 3));
    assert!(of_kind(&tc.layout, Kind::Chest).is_empty());
}

#[test]
fn a_corner_input_belt_is_loaded_from_behind_not_from_its_side() {
    let (_g, config) = setup("t1");
    // Bottom-right corner, heading north: both east and south are outward; east would side-load one lane only.
    let belt = PlacedEntity::new("fast-transport-belt", Kind::Belt, 8, 8, Dir::N);
    let tc = test_copy(
        &Layout::new(9, 9, vec![belt.clone()]),
        &[SourceSpec::new(belt.tile(), "iron-plate", 10.0)],
        &[],
        &config,
    );
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    let loaders = of_kind(&tc.layout, Kind::LoaderOut);
    assert_eq!(loaders.len(), 1);
    assert_eq!(loaders[0].dir, Dir::N);
    assert!(loaders[0].rect().tiles().iter().any(|&t| t + Dir::N == belt.tile()), "{:?}", loaders[0].rect().tiles());
    let chests = of_kind(&tc.layout, Kind::InfinityChest);
    assert_eq!(chests.len(), 1);
    assert_eq!(chests[0].tile(), Tile::new(8, 11));
}

#[test]
fn a_one_lane_inputs_feeder_inserters_have_power() {
    let (_g, config) = setup("t1");
    // Plastic on the left lane only (the right lane takes cable from inside): fed by inserters, not a loader. They
    // stand outside the box, beyond the factory's pole, so they get a pole of their own wired to it.
    let belt = PlacedEntity::new("fast-transport-belt", Kind::Belt, 0, 4, Dir::E);
    let pole = PlacedEntity::new("medium-electric-pole", Kind::Pole, 6, 6, Dir::N);
    let src = SourceSpec { lane: 0, ..SourceSpec::new(belt.tile(), "plastic-bar", 1.5) };
    let tc = test_copy(&Layout::new(9, 9, vec![belt, pole.clone()]), &[src], &[], &config);
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    let es = &tc.layout.entities;
    let inserters = of_kind(&tc.layout, Kind::Inserter);
    assert!(!inserters.is_empty() && es.iter().all(|e| e.kind != Kind::LoaderOut));
    let poles: Vec<(usize, &PlacedEntity)> = es.iter().enumerate().filter(|(_, e)| e.kind == Kind::Pole).collect();
    let g = game();
    for ins in &inserters {
        let reached = poles.iter().any(|(_, p)| {
            let half = g.pole(&p.name).supply_half;
            (ins.x as f64 + 0.5 - (p.x as f64 + p.w as f64 / 2.0)).abs() <= half
                && (ins.y as f64 + 0.5 - (p.y as f64 + p.h as f64 / 2.0)).abs() <= half
        });
        assert!(reached, "no pole reaches the feeder inserter at {:?}", ins.tile());
    }
    // The new pole is wired to the factory's.
    let added: Vec<usize> = poles.iter().filter(|(_, p)| **p != pole).map(|(i, _)| *i).collect();
    assert_eq!(added.len(), 1);
    assert!(
        tc.layout.wires.iter().any(|&(a, b)| (a, b) == (1, added[0]) || (b, a) == (1, added[0])),
        "{:?}",
        tc.layout.wires
    );
}

#[test]
fn two_fluid_ports_side_by_side_are_both_fed_one_through_a_pipe_to_ground_pair() {
    let (_g, config) = setup("t1");
    // As in the 2/s six-science factory: crude oil and water enter on neighbouring tiles of the west edge. Two
    // infinity pipes beside each other would join; the second feed runs underground first.
    let oil = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 0, 4, Dir::W, "crude-oil");
    let water = fluid_entity(gc::PIPE_TO_GROUND, Kind::PipeUg, 0, 5, Dir::W, "water");
    let sources = [fluid_source(oil.tile(), "crude-oil", 100.0), fluid_source(water.tile(), "water", 100.0)];
    let tc = test_copy(&Layout::new(9, 9, vec![oil, water]), &sources, &[], &config);
    assert!(tc.warnings.is_empty(), "{:?}", tc.warnings);
    let feeds = of_kind(&tc.layout, Kind::InfinityPipe);
    assert_eq!(feeds.len(), 2);
    // No two pipes of different fluids touch where they connect: infinity pipes never side by side.
    assert!(feeds[0].tile().manhattan(feeds[1].tile()) > 1, "{:?}", feeds.iter().map(|f| f.tile()).collect::<Vec<_>>());
    let pair: Vec<&PlacedEntity> = tc.layout.entities.iter().filter(|e| e.kind == Kind::PipeUg && e.x < 0).collect();
    assert_eq!(pair.len(), 2);
    let dirs: IndexSet<Dir> = pair.iter().map(|e| e.dir).collect();
    assert_eq!(dirs, [Dir::E, Dir::W].into_iter().collect::<IndexSet<Dir>>());
}

// ---- PowerLargeTest: the pole greedy on a whole factory's worth of candidate tiles (placePolesLarge) ----

#[test]
fn a_large_factory_gets_every_machine_covered_and_one_connected_network_quickly() {
    let (_g, _) = setup("t1");
    let mut ms = Vec::new();
    for y in 0..50 {
        for x in 0..50 {
            ms.push(PlacedEntity::new("assembling-machine-2", Kind::Machine, 4 + x * 11, 4 + y * 11, Dir::N));
            ms.push(PlacedEntity::new("inserter", Kind::Inserter, 7 + x * 11, 4 + y * 11, Dir::N));
        }
    }
    let (w, h) = (560, 560);
    let cands: Vec<Tile> = (0..h).flat_map(|y| (0..w).map(move |x| Tile::new(x, y))).collect();
    let t0 = std::time::Instant::now();
    let r = place_poles(&ms, &cands, "medium-electric-pole", &[]);
    let took = t0.elapsed();
    // Components under wire reach (9 for a medium pole), for the message.
    let ps: Vec<(f64, f64)> = r.poles.iter().map(|p| (p.x as f64 + 0.5, p.y as f64 + 0.5)).collect();
    let mut comp = vec![-1i32; ps.len()];
    let mut c = 0;
    for s0 in 0..ps.len() {
        if comp[s0] >= 0 {
            continue;
        }
        let mut st = vec![s0];
        comp[s0] = c;
        while let Some(i) = st.pop() {
            for j in 0..ps.len() {
                if comp[j] < 0 && hypot(ps[i].0 - ps[j].0, ps[i].1 - ps[j].1) <= 9.0 {
                    comp[j] = c;
                    st.push(j);
                }
            }
        }
        c += 1;
    }
    eprintln!("PowerLargeTest: {} poles, {} wires, {} components in {:?}", r.poles.len(), r.wires.len(), c, took);
    assert!(r.uncovered.is_empty(), "uncovered {}", r.uncovered.len());
    assert!(!r.disconnected, "disconnected");
    assert!(took.as_secs() < 60, "took {:?}", took);
}

// ---- BeaconTest: placing beacons covers what each machine needs and drops the rest ----

#[test]
fn placing_beacons_covers_what_each_machine_needs_and_drops_the_rest() {
    let (_g, _) = setup("t1");
    let data = load_root_data("recipes.json").unwrap();
    // BeaconTest's job: two beacons a machine, four productivity modules, speed modules where those do not fit.
    let job = RunConfiguration::load("tests/golden/jobs_plan/beacons.json").expect("job");
    let spec = beacon_spec(&data, &job).expect("beacon").expect("a beacon");
    let gear = |x: i32| PlacedEntity {
        recipe: Some("iron-gear-wheel".to_string()),
        ..PlacedEntity::new("assembling-machine-3", Kind::Machine, x, 2, Dir::N)
    };
    let (m1, m2) = (gear(2), gear(12));
    let needs: IndexMap<Tile, i32> = [(m1.tile(), 2), (m2.tile(), 1)].into_iter().collect();
    // A lattice spot far from both is dropped; the shortfall is covered on free tiles.
    let r = place_beacons(&[m1.clone(), m2.clone()], &spec, &needs, &[Tile::new(2, 14)], 20, 20, &IndexSet::new());
    assert!(r.ok(), "short: {:?}", r.short);
    assert!(r.beacons.iter().all(|b| !(b.x == 2 && b.y == 14)));
    for (m, n) in [(&m1, 2), (&m2, 1)] {
        let count = r.beacons.iter().filter(|b| in_beacon_range(&spec, b.x, b.y, m.x, m.y, m.w, m.h)).count();
        assert!(count >= n, "{:?}: {} beacons in range", m.tile(), count);
    }
    assert!(r.beacons.len() <= 3, "{:?}", r.beacons);
    assert!(r.beacons.iter().all(|b| b.modules.as_ref() == Some(&spec.modules)));
}

// ---- FloorplanTest: roboports cover the robot chests as one network ----

#[test]
fn roboports_cover_the_robot_chests_as_one_network() {
    let (_g, _) = setup("t1");
    // Two chests 300 tiles apart in an empty 400 x 60 box: each covered, and roboports in between join them.
    let chests = [Tile::new(10, 30), Tile::new(310, 30)];
    let r = place_roboports(&[], &chests, 400, 60, &IndexSet::new());
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    let radius = game().roboport.logistic_radius as f64;
    let covers = |p: &PlacedEntity, t: Tile| {
        (t.x as f64 + 0.5 - (p.x as f64 + 2.0)).abs() <= radius
            && (t.y as f64 + 0.5 - (p.y as f64 + 2.0)).abs() <= radius
    };
    assert!(chests.iter().all(|&c| r.roboports.iter().any(|p| covers(p, c))));
    // Sorted along x, each within reach of the next.
    let mut xs = r.roboports.clone();
    xs.sort_by_key(|p| p.x);
    let r2 = 2 * game().roboport.logistic_radius;
    assert!(xs.windows(2).all(|p| (p[0].x - p[1].x).abs() <= r2 && (p[0].y - p[1].y).abs() <= r2), "{:?}", xs);
}

// ---- ExportedDataTest: a local fluid sink's pipe becomes an overflow valve; the test copy holds the port half full ----

#[test]
fn a_local_fluid_sinks_pipe_becomes_a_valve_and_the_test_copy_holds_the_port_half_full() {
    let (_g, config) = setup("t1");
    // (The Kotlin test also has the modded data's sinkhole beyond the pipe: route is not ported; without it the
    // valve and the test copy come out the same.)
    for d in Dir::ALL {
        let t = Tile::new(10, 10);
        let a = t + d;
        let port = fluid_entity("pipe", Kind::Pipe, t.x, t.y, Dir::N, "petroleum-gas");
        let pipe = fluid_entity("pipe", Kind::Pipe, a.x, a.y, Dir::N, "petroleum-gas");
        let out = OutputSpec { fluid: true, local: true, sink: Some(a), ..OutputSpec::new(t, "petroleum-gas", 0.0) };
        let bp = with_overflow_valves(
            &Layout::new(30, 30, vec![port, pipe]),
            std::slice::from_ref(&out),
            false,
            &IndexSet::new(),
        );
        let valves: Vec<&PlacedEntity> = bp.entities.iter().filter(|e| e.tile() == a).collect();
        assert_eq!(valves.len(), 1);
        assert_eq!(valves[0].kind, Kind::Valve, "{:?}", d);
        assert_eq!(valves[0].dir, d.opposite(), "{:?}", d);
        let tc = test_copy(&bp, &[], &[out], &config).layout;
        assert!(
            tc.entities.iter().all(|e| e.kind != Kind::Machine && e.kind != Kind::Valve),
            "{:?}: {:?}",
            d,
            tc.entities
        );
        let at: Vec<&PlacedEntity> = tc.entities.iter().filter(|e| e.tile() == a).collect();
        assert_eq!(at.len(), 1);
        assert_eq!(at[0].keep_at_most, Some(0.5));
    }
}
