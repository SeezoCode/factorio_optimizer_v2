//! Power, beacons, heat, roboports and test copies (port of src/main/kotlin/power): electric poles over a routed
//! layout, beacons where machines need them, Aquilo heat pipes, roboports for robot links, and the test feeds a block
//! or factory is tried with.

pub mod beacons;
pub mod harness;
pub mod heat;
#[allow(clippy::module_inception)]
pub mod power;
pub mod roboports;

pub use beacons::{beacon_lattice, beacon_needs, pick_beacon_spots, place_beacons, BeaconResult};
pub use harness::{
    belt_feed_sides, build_harness, fluid_sides, has_overflow_valve, overflow_valve, test_copy, with_farm_modules,
    with_overflow_valves, with_seed_requests, Harness, TestCopy, VALVE_RATE,
};
pub use heat::{edge_neighbours, heat_lattice_tiles, needs_heat, place_heat_pipes, HeatResult};
pub use power::{place_poles, pole_candidates, pole_lattice, supplies, PowerResult, LARGE_POLE_SEARCH};
pub use roboports::{place_roboports, Roboports};
