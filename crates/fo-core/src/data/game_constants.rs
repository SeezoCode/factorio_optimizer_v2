//! Port of src/main/kotlin/data/GameConstants.kt: Factorio 2.0 (Space Age data set) facts the generator relies on,
//! keyed by entity name so tiers can be swapped by config.
//!
//! Every value tagged VERIFY has not been confirmed in game yet; see the verify list in the plan. Sources:
//!  - \[W1\] <https://lua-api.factorio.com/latest/defines.html> (16-way defines.direction)
//!  - \[W2\] <https://wiki.factorio.com/Talk:Blueprint_string_format> (wires tuple, wire_connector_id, version example)
//!  - \[W3\] <https://lua-api.factorio.com/latest/concepts/BlueprintEntity.html> (entity fields)
//!  - \[W4\] <https://lua-api.factorio.com/latest/concepts/InfinityPipeFilter.html>
//!  - \[W5\] <https://lua-api.factorio.com/latest/concepts/BlueprintInfinityInventorySettings.html>
//!  - \[W6\] <https://wiki.factorio.com/Inserter_capacity_bonus_(research)> (hand sizes per research level)
//!  - \[P\] base-game prototype data (data.raw) as remembered; VERIFY.
//!
//! The Kotlin object kept the tables that loaded game data changes as global `@Volatile` fields, set by
//! `register(data)` (one game's data in use at a time, the one loaded last). Here they are one [GameTables] value
//! behind a process-wide lock: [game] hands out the current one, [register] replaces it. Fixed facts are constants
//! and free functions of this module.

use crate::data::data_model::{Entity, FluidBoxData, RootData};
use crate::data::temperatures::game_name;
use crate::geom::geom::{Dir, Rect, Tile};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

/// Floor tiles usable as markers (block borders, reserved areas).
pub const MARKER_TILES: [&str; 7] = [
    "stone-path",
    "concrete",
    "hazard-concrete-left",
    "hazard-concrete-right",
    "refined-concrete",
    "refined-hazard-concrete-left",
    "refined-hazard-concrete-right",
];

/// major << 48 | minor << 32 | patch << 16 | build. 2.0.10.1 is the example in \[W2\]; newer games migrate it.
pub const BLUEPRINT_VERSION: i64 = (2i64 << 48) | (0i64 << 32) | (10i64 << 16) | 1i64;

/// Copper wire connector id for poles in the 2.0 "wires" tuple [a, 5, b, 5]. \[W2\]
pub const WIRE_POLE_COPPER: i32 = 5;
/// Circuit connector ids of an entity with one connection point: red 1, green 2. \[W2\] VERIFY (v19)
pub const WIRE_RED: i32 = 1;
pub const WIRE_GREEN: i32 = 2;
/// Longest red or green wire between a storage tank, a chemical plant or a pole (tile centres). \[P\] VERIFY (v19)
pub const CIRCUIT_WIRE_REACH: f64 = 9.0;

#[derive(Clone, Debug, PartialEq)]
pub struct BeltTier {
    pub key: String,
    pub belt: String,
    pub underground: String,
    pub splitter: String,
    /// Tiles allowed between an underground entrance and its exit (prototype max_distance - 1). \[P\]
    pub max_underground_gap: i32,
    /// Items per second for the whole belt; each lane carries half. \[P\]
    pub throughput: f64,
}

fn tier(key: &str, belt: &str, ug: &str, sp: &str, gap: i32, tp: f64) -> BeltTier {
    BeltTier {
        key: key.into(),
        belt: belt.into(),
        underground: ug.into(),
        splitter: sp.into(),
        max_underground_gap: gap,
        throughput: tp,
    }
}

/// The base game's values (hand-checked); loaded exporter data may change them ([register]).
pub fn base_belt_tiers() -> IndexMap<String, BeltTier> {
    [
        tier(
            "basic",
            "transport-belt",
            "underground-belt",
            "splitter",
            4,
            15.0,
        ),
        tier(
            "fast",
            "fast-transport-belt",
            "fast-underground-belt",
            "fast-splitter",
            6,
            30.0,
        ),
        tier(
            "express",
            "express-transport-belt",
            "express-underground-belt",
            "express-splitter",
            8,
            45.0,
        ),
        tier(
            "turbo",
            "turbo-transport-belt",
            "turbo-underground-belt",
            "turbo-splitter",
            10,
            60.0,
        ),
    ]
    .into_iter()
    .map(|t| (t.key.clone(), t))
    .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct InserterSpec {
    pub name: String,
    /// Tiles from the inserter's own tile to its pickup and drop tiles. In a blueprint the inserter's direction points
    /// at the pickup side (prototype pickup_position {0,-d}, insert_position {0,d+0.2}). \[P\] VERIFY
    pub reach: i32,
    pub filterable: bool,
    /// Items/s chest to chest at hand size 1, no research. \[P\] VERIFY
    pub base_rate: f64,
    pub bulk: bool,
    /// Relative cost used when picking the cheapest type that meets a rate.
    pub tier_cost: i32,
    /// Filter slots: the game drops an inserter given more filters than this (Py: 2 for the inserter, 3 long-handed).
    pub filter_slots: i32,
}

fn ins(name: &str, reach: i32, filterable: bool, rate: f64, bulk: bool, cost: i32) -> InserterSpec {
    InserterSpec {
        name: name.into(),
        reach,
        filterable,
        base_rate: rate,
        bulk,
        tier_cost: cost,
        filter_slots: if filterable { 5 } else { 0 },
    }
}

/// The base game's values (hand-checked); loaded exporter data may change them ([register]).
pub fn base_inserters() -> IndexMap<String, InserterSpec> {
    [
        ins("inserter", 1, false, 0.83, false, 1),
        ins("long-handed-inserter", 2, false, 1.2, false, 2),
        ins("fast-inserter", 1, true, 2.31, false, 3),
        // Same swing speed as the fast inserter; its larger hand comes from [HAND_SIZES].
        ins("bulk-inserter", 1, true, 2.31, true, 4),
        // Space Age: the bulk inserter's swing and hand, and it stacks what it drops on a belt. [W] VERIFY (v25)
        ins("stack-inserter", 1, true, 2.31, true, 5),
    ]
    .into_iter()
    .map(|i| (i.name.clone(), i))
    .collect()
}

/// Hand sizes (non-bulk, bulk) per inserter capacity research level 0..7. \[W6\]
pub const HAND_SIZES: [(i32, i32); 8] = [
    (1, 2),
    (1, 3),
    (2, 4),
    (2, 5),
    (2, 6),
    (2, 8),
    (2, 10),
    (3, 12),
];

/// Space Age: the stack inserter drops items on belts in stacks of up to this many (with research). \[W\] VERIFY (v25)
pub const MAX_BELT_STACK: i32 = 4;
pub const STACK_INSERTER: &str = "stack-inserter";

pub fn hand_sizes(level: i32) -> (i32, i32) {
    HAND_SIZES[level.clamp(0, HAND_SIZES.len() as i32 - 1) as usize]
}

#[derive(Clone, Debug, PartialEq)]
pub struct PoleSpec {
    pub name: String,
    pub size: i32,
    /// Half-width of the square supply area, measured from the pole centre. \[P\] VERIFY
    pub supply_half: f64,
    pub wire_reach: f64,
}

/// The base game's values (hand-checked); loaded exporter data may change them ([register]).
pub fn base_poles() -> IndexMap<String, PoleSpec> {
    [
        ("small-electric-pole", 1, 2.5, 7.5),
        ("medium-electric-pole", 1, 3.5, 9.0),
        ("big-electric-pole", 2, 2.0, 32.0), // 30 before Factorio 2.1
        ("substation", 2, 9.0, 18.0),
    ]
    .into_iter()
    .map(|(n, s, h, w)| {
        (
            n.to_string(),
            PoleSpec {
                name: n.into(),
                size: s,
                supply_half: h,
                wire_reach: w,
            },
        )
    })
    .collect()
}

/// 1x1 chests usable as sinks or harness sources (2.0 names). \[W3\]
pub const CHESTS: [&str; 9] = [
    "wooden-chest",
    "iron-chest",
    "steel-chest",
    "passive-provider-chest",
    "active-provider-chest",
    "storage-chest",
    "requester-chest",
    "buffer-chest",
    "infinity-chest",
];

pub fn is_chest(name: &str) -> bool {
    CHESTS.contains(&name)
}

/// Space Age: items that spoil, with what they spoil into (none: it hatches into an enemy, nothing to remove) and in
/// how many seconds. Not in recipes.json. \[W\] VERIFY (v26)
pub const SPOILS: [(&str, Option<&str>, i32); 12] = [
    ("yumako", Some("spoilage"), 3600),
    ("jellynut", Some("spoilage"), 3600),
    ("yumako-mash", Some("spoilage"), 180),
    ("jelly", Some("spoilage"), 240),
    ("bioflux", Some("spoilage"), 7200),
    ("nutrients", Some("spoilage"), 300),
    ("agricultural-science-pack", Some("spoilage"), 3600),
    ("raw-fish", Some("spoilage"), 7200),
    ("iron-bacteria", Some("iron-ore"), 60),
    ("copper-bacteria", Some("copper-ore"), 60),
    ("pentapod-egg", None, 900),
    ("biter-egg", None, 1800),
];

/// Quality tiers, lowest first.
pub const QUALITIES: [&str; 5] = ["normal", "uncommon", "rare", "epic", "legendary"];

/// A module's bonuses (not its penalties) times this at a quality [level] (legendary is level 5: x2.5). Not in
/// recipes.json. \[W\] VERIFY (v27)
pub fn module_bonus_multiplier(level: i32) -> f64 {
    1.0 + 0.3 * level as f64
}

/// Whether [item] spoils.
pub fn spoils(item: &str) -> bool {
    SPOILS.iter().any(|s| s.0 == item)
}

/// What [item] spoils into, or none (it does not spoil, or it hatches).
pub fn spoil_result(item: &str) -> Option<&'static str> {
    SPOILS.iter().find(|s| s.0 == item).and_then(|s| s.1)
}

/// Seconds until [item] spoils, if it does.
pub fn spoil_seconds(item: &str) -> Option<i32> {
    SPOILS.iter().find(|s| s.0 == item).map(|s| s.2)
}

pub const INFINITY_CHEST: &str = "infinity-chest";
/// Aquilo: heat pipes warm whatever shares an edge with them (see power/heat.rs).
pub const HEAT_PIPE: &str = "heat-pipe";
pub const INFINITY_PIPE: &str = "infinity-pipe";
/// Pyanodon's overflow valve: passes fluid on only while its input side is over 80% full (overflow outputs).
pub const OVERFLOW_VALVE: &str = "py-overflow-valve";

/// A roboport: its footprint (square) and how far its logistic area reaches from its centre.
#[derive(Clone, Debug, PartialEq)]
pub struct RoboportSpec {
    pub name: &'static str,
    pub size: i32,
    pub logistic_radius: i32,
}

/// Roboports known by name: the base game's, and Pyanodon's, which hides the base one (no recipe).
pub const ROBOPORTS: [RoboportSpec; 4] = [
    RoboportSpec {
        name: "roboport",
        size: 4,
        logistic_radius: 25,
    },
    RoboportSpec {
        name: "py-roboport-mk01",
        size: 3,
        logistic_radius: 30,
    },
    RoboportSpec {
        name: "py-roboport-mk02",
        size: 5,
        logistic_radius: 50,
    },
    RoboportSpec {
        name: "py-roboport-mk03",
        size: 7,
        logistic_radius: 70,
    },
];

pub fn is_roboport(name: &str) -> bool {
    ROBOPORTS.iter().any(|r| r.name == name)
}

/// 1x2 loaders by belt tier (editor-only in 2.0; the test copy uses them to feed and empty ports at full belt
/// speed). Blueprint `type` is "output" (container to belt) or "input" (belt to container); the direction is the
/// way items travel, as for undergrounds. \[P\] VERIFY (v21)
pub const LOADERS: [(&str, &str); 4] = [
    ("basic", "loader"),
    ("fast", "fast-loader"),
    ("express", "express-loader"),
    ("turbo", "turbo-loader"),
];

pub fn loader_for(tier_key: &str) -> Option<&'static str> {
    LOADERS.iter().find(|l| l.0 == tier_key).map(|l| l.1)
}

pub fn is_loader(name: &str) -> bool {
    LOADERS.iter().any(|l| l.1 == name)
}

/// Assembling machines 2 and 3 have their fluid input in the middle of the side they face and the fluid output in
/// the middle of the opposite side. With direction north the input pipe goes on the tile above the top-middle tile.
/// \[P\] VERIFY (v9, v14)
pub const FLUID_INPUT_ON_FACING_SIDE: bool = true;

/// A belt heading [feed] that runs into the side of an underground end facing [ug] passes only one of its lanes
/// (0 left, 1 right of [feed]): the one on the end's open half, away from the hood. An entrance's hood covers its
/// front half (towards the tunnel), so the lane on its back half passes: a belt heading north into the side of an
/// east-facing entrance passes its left (west) lane, seen in game. An exit's hood covers its back half, so the lane
/// on its front half passes. \[G\] entrance; \[P\] exit VERIFY (v4)
pub fn ug_side_feed_passes(feed: Dir, ug: Dir, exit: bool) -> i32 {
    let open = if exit { ug } else { ug.opposite() };
    if feed.ccw() == open {
        0
    } else {
        1
    }
}

/// Lane an inserter drops onto when it stands in line with the belt (0 left, 1 right). \[P\] VERIFY (v2)
pub const PARALLEL_DROP_LANE: i32 = 1;

/// Lane (0 left, 1 right of [out]) an inserter swinging [swing] drops onto a belt that items enter heading [into]
/// and leave heading [out] (the same for a straight belt). Straight: the far lane, or [PARALLEL_DROP_LANE] for an
/// inserter in line with the belt. Curve: always the far side, so the inside lane from outside the bend (the side
/// straight ahead of [into], or behind [out]) and the outside lane from inside it (long-handed, across the belt
/// before or after the curve).
pub fn drop_lane(swing: Dir, into: Dir, out: Dir) -> i32 {
    if into == out || into == out.opposite() {
        return if swing == out.cw() {
            1 // coming from the belt's left, lands on the right lane
        } else if swing == out.ccw() {
            0
        } else {
            PARALLEL_DROP_LANE
        };
    }
    let inside = if out == into.ccw() { 0 } else { 1 };
    if swing == into.opposite() || swing == out {
        inside
    } else {
        1 - inside
    }
}

// ---------------- pipes ----------------
pub const PIPE: &str = "pipe";
pub const PIPE_TO_GROUND: &str = "pipe-to-ground";
/// Other pipes a blueprint may build for [PIPE] and [PIPE_TO_GROUND] (config fluids.pipe; read back as those).
pub const PIPE_ALIASES: [&str; 2] = ["ht-pipes", "niobium-pipe"];
pub const PIPE_TO_GROUND_ALIASES: [&str; 2] = ["ht-pipes-to-ground", "niobium-pipe-to-ground"];
/// Tiles allowed between two pipe-to-ground ends (max distance 10). \[P\] VERIFY (v12)
pub const PIPE_TO_GROUND_GAP: i32 = 9;

// ---------------- storage tank ----------------
/// The beacon entity name (its size, supply area and effectivity come from recipes.json).
pub const BEACON: &str = "beacon";
/// Tiles a beacon's supply area reaches beyond its edge (for renders; planning reads recipes.json).
pub const BEACON_SUPPLY: i32 = 3;
/// 2.0 inventory index of module slots in blueprint item requests: beacon 1, assembling machine and furnace 4
/// (defines.inventory.beacon_modules, assembling_machine_modules, furnace_modules). \[P\] VERIFY (v20)
pub const BEACON_MODULE_INVENTORY: i32 = 1;
pub const MACHINE_MODULE_INVENTORY: i32 = 4;
/// A crafting machine's input slots (defines.inventory.crafter_input), one per item ingredient in recipe order.
pub const MACHINE_INPUT_INVENTORY: i32 = 2;
pub const STORAGE_TANK: &str = "storage-tank";
/// Fluid a storage tank holds; it reads out its contents on a circuit wire. \[P\] VERIFY (v19)
pub const STORAGE_TANK_CAPACITY: f64 = 25000.0;
/// Fluid one pipe (or pipe-to-ground) holds; wired, it reads its own share of its network's fluid.
pub const PIPE_CAPACITY: f64 = 100.0;

/// A storage tank's (3 x 3) fluid connections: tile inside it (from its top-left) and the side it opens to. Facing
/// north the top-left corner opens north and west and the bottom-right corner south and east; facing east the other
/// two corners do. It has only those two orientations. \[P\] VERIFY (v19)
pub fn storage_tank_connections(dir: Dir) -> Vec<(Tile, Dir)> {
    if dir.axis() == 1 {
        vec![
            (Tile::new(0, 0), Dir::N),
            (Tile::new(0, 0), Dir::W),
            (Tile::new(2, 2), Dir::S),
            (Tile::new(2, 2), Dir::E),
        ]
    } else {
        vec![
            (Tile::new(2, 0), Dir::N),
            (Tile::new(2, 0), Dir::E),
            (Tile::new(0, 2), Dir::S),
            (Tile::new(0, 2), Dir::W),
        ]
    }
}

// ---------------- machines ----------------
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Flow {
    Input,
    Output,
}

/// A fluid connection of a machine facing north: the pipe tile just outside the machine, relative to the machine's
/// top-left tile, and the side of the machine it sits on. [index] is 1-based among connections of the same flow,
/// which is how recipes map fluids to connections (their fluidbox_index, else order).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FluidConnection {
    pub flow: Flow,
    pub index: i32,
    pub dx: i32,
    pub dy: i32,
    pub side: Dir,
}

const fn fc(flow: Flow, index: i32, dx: i32, dy: i32, side: Dir) -> FluidConnection {
    FluidConnection {
        flow,
        index,
        dx,
        dy,
        side,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MachineGeom {
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub connections: Vec<FluidConnection>,
    /// Assembling machines expose their connections only while set to a recipe with fluids.
    pub connections_only_with_fluid_recipe: bool,
    pub burner: bool,
}

fn assembler_fluids() -> Vec<FluidConnection> {
    vec![
        fc(Flow::Input, 1, 1, -1, Dir::N),
        fc(Flow::Output, 1, 1, 3, Dir::S),
    ]
}

/// Fluid connections of base-game machines facing north (prototype fluid_boxes as remembered). \[P\] VERIFY (v9-v11,
/// v14)
fn fluid_table() -> &'static HashMap<&'static str, (Vec<FluidConnection>, bool)> {
    static T: OnceLock<HashMap<&'static str, (Vec<FluidConnection>, bool)>> = OnceLock::new();
    T.get_or_init(|| {
        use Dir::*;
        use Flow::*;
        let mut m = HashMap::new();
        m.insert("assembling-machine-2", (assembler_fluids(), true));
        m.insert("assembling-machine-3", (assembler_fluids(), true));
        m.insert(
            "chemical-plant",
            (
                vec![
                    fc(Input, 1, 0, -1, N),
                    fc(Input, 2, 2, -1, N),
                    fc(Output, 1, 0, 3, S),
                    fc(Output, 2, 2, 3, S),
                ],
                false,
            ),
        );
        m.insert(
            "oil-refinery",
            (
                vec![
                    fc(Input, 1, 1, 5, S),
                    fc(Input, 2, 3, 5, S),
                    fc(Output, 1, 0, -1, N),
                    fc(Output, 2, 2, -1, N),
                    fc(Output, 3, 4, -1, N),
                ],
                false,
            ),
        );
        // Space Age, from the 2.0 prototypes (space-age/prototypes/entity/entities.lua), converted to north-facing
        // top-left-relative pipe tiles. All four expose them only while set to a recipe with fluids. VERIFY (v17)
        m.insert(
            "foundry",
            (
                vec![
                    fc(Input, 1, 1, 5, S),
                    fc(Input, 2, 3, 5, S),
                    fc(Output, 1, 1, -1, N),
                    fc(Output, 2, 3, -1, N),
                ],
                true,
            ),
        );
        m.insert(
            "electromagnetic-plant",
            (
                vec![
                    fc(Input, 1, -1, 2, W),
                    fc(Input, 2, 4, 1, E),
                    fc(Output, 1, 2, 4, S),
                    fc(Output, 2, 1, -1, N),
                ],
                true,
            ),
        );
        m.insert(
            "cryogenic-plant",
            (
                vec![
                    fc(Input, 1, 0, 5, S),
                    fc(Input, 2, 2, 5, S),
                    fc(Input, 3, 4, 5, S),
                    fc(Output, 1, 0, -1, N),
                    fc(Output, 2, 2, -1, N),
                    fc(Output, 3, 4, -1, N),
                ],
                true,
            ),
        );
        m.insert(
            "biochamber",
            (
                vec![
                    fc(Input, 1, 0, -1, N),
                    fc(Input, 2, 2, -1, N),
                    fc(Output, 1, 2, 3, S),
                    fc(Output, 2, 0, 3, S),
                ],
                true,
            ),
        );
        m
    })
}

/// The built-in (hand-checked) fluid connections of a base machine, whatever data is loaded.
pub fn table_fluid_connections(machine: &str) -> Vec<FluidConnection> {
    fluid_table()
        .get(machine)
        .map(|t| t.0.clone())
        .unwrap_or_default()
}
pub fn table_only_with_fluid_recipe(machine: &str) -> bool {
    fluid_table().get(machine).map(|t| t.1).unwrap_or(false)
}

/// A machine's fluid connections from its exported fluid boxes ([w] x [h], facing north): every plain connection of
/// each box, numbered by box among boxes of the same flow in box order (a box with two, Py's soil extractor passing
/// water through east to west, has both under one number: before, only the first was known, and a pipe of another
/// fluid on the second tile joined the box in game). A box both ways counts as an input.
pub fn fluid_connections_of(w: i32, h: i32, boxes: &[FluidBoxData]) -> Vec<FluidConnection> {
    let mut out = Vec::new();
    let (mut inputs, mut outputs) = (0, 0);
    let mut sorted: Vec<&FluidBoxData> = boxes.iter().collect();
    sorted.sort_by_key(|b| b.index); // stable, as Kotlin's sortedBy
    for fb in sorted {
        if fb.production_type == "none" {
            continue;
        }
        let cs: Vec<_> = fb
            .connections
            .iter()
            .flatten()
            .filter(|c| {
                c.connection_type == "normal" && c.direction.is_some() && !c.positions.is_empty()
            })
            .collect();
        if cs.is_empty() {
            continue;
        }
        let flow = if fb.production_type == "output" {
            Flow::Output
        } else {
            Flow::Input
        };
        let no = if flow == Flow::Input {
            inputs += 1;
            inputs
        } else {
            outputs += 1;
            outputs
        };
        for c in cs {
            let d = Dir::from_name(c.direction.as_deref().expect("direction"));
            let p = c.positions[0];
            let tx = (p.x + w as f64 / 2.0 + 1e-6).floor() as i32;
            let ty = (p.y + h as f64 / 2.0 + 1e-6).floor() as i32;
            out.push(fc(flow, no, tx + d.dx(), ty + d.dy(), d));
        }
    }
    out
}

/// Footprints of crafting machines, for layouts read without recipes.json (decoded blueprints).
/// The base game's values (hand-checked); loaded exporter data may change them ([register]).
pub fn base_machine_sizes() -> IndexMap<String, (i32, i32)> {
    [
        ("assembling-machine-1", (3, 3)),
        ("assembling-machine-2", (3, 3)),
        ("assembling-machine-3", (3, 3)),
        ("stone-furnace", (2, 2)),
        ("steel-furnace", (2, 2)),
        ("electric-furnace", (3, 3)),
        ("chemical-plant", (3, 3)),
        ("oil-refinery", (5, 5)),
        ("centrifuge", (3, 3)),
        ("foundry", (5, 5)),
        ("electromagnetic-plant", (4, 4)),
        ("cryogenic-plant", (5, 5)),
        ("biochamber", (3, 3)),
        ("crusher", (2, 3)),
        ("recycler", (2, 4)),
        ("rocket-silo", (9, 9)),
    ]
    .into_iter()
    .map(|(n, s)| (n.to_string(), s))
    .collect()
}

/// Tiles just beyond the end a recycler faces ([dir], its blueprint direction): it puts its results straight onto a
/// belt or into a container there (seen in game), so nothing of that kind may stand there unless meant to take
/// them. Both tiles of that end, to be safe about which one it drops on. \[G\]; exact tile and lane \[P\] VERIFY (v22)
pub fn recycler_output_tiles(r: &Rect, dir: Dir) -> Vec<Tile> {
    r.side_tiles(dir, 1)
}

/// Base-game crafting machines.
pub const BASE_MACHINES: [&str; 10] = [
    "assembling-machine-1",
    "assembling-machine-2",
    "assembling-machine-3",
    "stone-furnace",
    "steel-furnace",
    "electric-furnace",
    "chemical-plant",
    "oil-refinery",
    "centrifuge",
    "rocket-silo",
];

/// Space Age crafting machines (the crusher and recycler have no fluid connections).
pub const SPACE_AGE_MACHINES: [&str; 6] = [
    "foundry",
    "electromagnetic-plant",
    "cryogenic-plant",
    "biochamber",
    "crusher",
    "recycler",
];

/// Where a connection ends up for a machine of size [w] x [h] at rotation [rot] (clockwise quarter turns from north)
/// and optional horizontal mirroring (applied first, in the machine's own frame). \[P\] VERIFY
pub fn place_connection(c: &FluidConnection, w: i32, h: i32, rot: i32, mirror: bool) -> (i32, i32) {
    // Work in doubled coordinates around the machine centre so odd and even sizes stay exact.
    let mut x = 2 * c.dx + 1 - w;
    let mut y = 2 * c.dy + 1 - h;
    if mirror {
        x = -x;
    }
    for _ in 0..((rot % 4) + 4) % 4 {
        let nx = -y;
        y = x;
        x = nx;
    }
    let (rw, rh) = if rot % 2 == 0 { (w, h) } else { (h, w) };
    ((x + rw - 1) / 2, (y + rh - 1) / 2)
}

pub fn place_side(c: &FluidConnection, rot: i32, mirror: bool) -> Dir {
    let mut d = c.side;
    if mirror && d.axis() == 0 {
        d = d.opposite();
    }
    for _ in 0..((rot % 4) + 4) % 4 {
        d = d.cw();
    }
    d
}

/// The tables loaded game data sets (see [register]): belt tiers, inserters, poles, machines and what their fluid
/// boxes, products and fuel boxes look like.
#[derive(Clone, Debug)]
pub struct GameTables {
    /// Belt tiers by key: the base game's, then those of loaded exporter data (keyed by their belt's name).
    pub belt_tiers: IndexMap<String, BeltTier>,
    /// Inserters by name: the base game's (measured), then those of loaded exporter data.
    pub inserters: IndexMap<String, InserterSpec>,
    /// Electric poles by name: the base game's, then those of loaded exporter data.
    pub poles: IndexMap<String, PoleSpec>,
    /// The roboport robot links get: the base game's, or Pyanodon's first (set from the data's items).
    pub roboport: RoboportSpec,
    /// Crafting machine footprints: the base game's, then those of loaded exporter data.
    pub machine_sizes: IndexMap<String, (i32, i32)>,
    /// Machines a job may use: the base game's and Space Age's, then the crafting machines of loaded exporter data.
    pub supported_machines: Vec<String>,
    /// Fluids every recipe makes at one temperature that is not the fluid's default (Py's boric acid: default 0, made
    /// at 10), with that temperature. A test copy's infinity pipe must name it: one that keeps its pipe "at most" so
    /// full deletes whatever is in the pipe at another temperature than its own, and written without one it stands at
    /// the default (half of all boric acid made was deleted in every in-game check of Py logistic science, and the
    /// science packs behind it never passed 57% of their plan).
    pub made_temperatures: HashMap<String, f64>,
    /// Fluid connections of machines the built-in table lacks, from loaded exporter data.
    exported_fluids: HashMap<String, (Vec<FluidConnection>, bool)>,
    /// Machines that put what they make straight onto the tile in front of them (vector_to_place_result: Py's wood
    /// processing units, classifiers, casting units, sand, soil and sap extractors): that tile, machine facing north,
    /// relative to its top-left tile. Whatever stands there gets the products (a belt there carries them away, wanted
    /// or not: Py science 3's yotoi leaves rode a wood-seed belt to its end and stopped the seeds); with nothing
    /// there, they stay in the machine for its inserters.
    result_tiles: HashMap<String, (i32, i32)>,
    fuel_boxes: HashMap<String, i32>,
    /// Prototype type of each crafting machine of the loaded data: a "furnace" picks its recipe from its input,
    /// anything else needs one set (Krastorio makes the base furnaces assembling machines).
    machine_types: HashMap<String, String>,
    /// Fluid -> (building, recipe) destroying it, from the data.
    fluid_voids: IndexMap<String, (String, String)>,
}

impl Default for GameTables {
    fn default() -> Self {
        GameTables {
            belt_tiers: base_belt_tiers(),
            inserters: base_inserters(),
            poles: base_poles(),
            roboport: ROBOPORTS[0].clone(),
            machine_sizes: base_machine_sizes(),
            supported_machines: BASE_MACHINES
                .iter()
                .chain(SPACE_AGE_MACHINES.iter())
                .map(|s| s.to_string())
                .collect(),
            made_temperatures: HashMap::new(),
            exported_fluids: HashMap::new(),
            result_tiles: HashMap::new(),
            fuel_boxes: HashMap::new(),
            machine_types: HashMap::new(),
            fluid_voids: IndexMap::new(),
        }
    }
}

fn keys_list<V>(m: &IndexMap<String, V>) -> String {
    format!("[{}]", m.keys().cloned().collect::<Vec<_>>().join(", "))
}

impl GameTables {
    pub fn belt_tier(&self, key: &str) -> &BeltTier {
        self.try_belt_tier(key).unwrap_or_else(|| {
            panic!(
                "Unknown belt tier '{}' (known: {})",
                key,
                keys_list(&self.belt_tiers)
            )
        })
    }
    pub fn try_belt_tier(&self, key: &str) -> Option<&BeltTier> {
        self.belt_tiers.get(key)
    }
    /// [key]'s tier carrying items stacked [stack] high (Space Age belt stacking): throughput times [stack].
    pub fn belt_tier_stacked(&self, key: &str, stack: i32) -> BeltTier {
        let t = self.belt_tier(key).clone();
        if stack > 1 {
            BeltTier {
                throughput: t.throughput * stack as f64,
                ..t
            }
        } else {
            t
        }
    }
    /// Which tier a belt-family entity name belongs to, or none.
    pub fn tier_of_entity(&self, name: &str) -> Option<&BeltTier> {
        self.belt_tiers
            .values()
            .find(|t| name == t.belt || name == t.underground || name == t.splitter)
    }

    pub fn inserter(&self, name: &str) -> &InserterSpec {
        self.inserters.get(name).unwrap_or_else(|| {
            panic!(
                "Unknown inserter '{}' (known: {})",
                name,
                keys_list(&self.inserters)
            )
        })
    }
    pub fn is_inserter(&self, name: &str) -> bool {
        self.inserters.contains_key(name)
    }

    pub fn pole(&self, name: &str) -> &PoleSpec {
        self.poles.get(name).unwrap_or_else(|| {
            panic!(
                "Unknown pole '{}' (known: {})",
                name,
                keys_list(&self.poles)
            )
        })
    }
    pub fn is_pole(&self, name: &str) -> bool {
        self.poles.contains_key(name)
    }

    pub fn roboport_size(&self, name: &str) -> i32 {
        ROBOPORTS
            .iter()
            .find(|r| r.name == name)
            .map(|r| r.size)
            .unwrap_or(self.roboport.size)
    }

    /// Default size of non-machine entities (recipes.json lists only machines).
    pub fn footprint(&self, name: &str) -> (i32, i32) {
        if let Some(p) = self.poles.get(name) {
            (p.size, p.size)
        } else if self
            .tier_of_entity(name)
            .map(|t| t.splitter == name)
            .unwrap_or(false)
        {
            (2, 1)
        } else {
            (1, 1)
        }
    }

    /// The tile [machine] (w x h at x, y, turned [rot] quarter turns, [mirror]ed) puts its products onto, if it has
    /// one.
    #[allow(clippy::too_many_arguments)]
    pub fn result_tile(
        &self,
        machine: &str,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        rot: i32,
        mirror: bool,
    ) -> Option<Tile> {
        let &(dx, dy) = self.result_tiles.get(machine)?;
        let (px, py) = place_connection(&fc(Flow::Output, 0, dx, dy, Dir::N), w, h, rot, mirror);
        Some(Tile::new(x + px, y + py))
    }

    /// The input number of the box a fluid-burning machine takes its fuel fluid through (none: it burns none).
    pub fn fuel_input_index(&self, machine: &str) -> Option<i32> {
        self.fuel_boxes.get(machine).copied()
    }

    /// Exported fluid boxes first (a mod may change a base machine's), else the built-in table.
    fn fluids_of(&self, machine: &str) -> Option<(Vec<FluidConnection>, bool)> {
        self.exported_fluids
            .get(machine)
            .cloned()
            .or_else(|| fluid_table().get(machine).cloned())
    }

    /// A building that destroys [fluid] and the recipe it does it with (Py's sinkhole for liquids, exhaust pipe for
    /// gases), or none. A fluid the program renamed (`#` variants: temperatures, by-products) goes by the game's name
    /// for it: the buildings take a fluid at any temperature (tried in the game 2026-11-17: steam at 250 and 500,
    /// outlet gas at 1000, water at 90).
    pub fn fluid_void(&self, fluid: &str) -> Option<(String, String)> {
        if fluid.contains('@') {
            None
        } else {
            self.fluid_voids.get(game_name(fluid)).cloned()
        }
    }

    /// Whether [recipe] is one of those buildings' recipes (it destroys a fluid).
    pub fn is_fluid_void_recipe(&self, recipe: Option<&str>) -> bool {
        match recipe {
            Some(r) => self.fluid_voids.values().any(|v| v.1 == r),
            None => false,
        }
    }

    pub fn connections_only_with_fluid_recipe(&self, machine: &str) -> bool {
        self.fluids_of(machine).map(|f| f.1).unwrap_or(false)
    }

    /// Fluid connections of a machine facing north (empty for machines without fluids).
    pub fn base_fluid_connections(&self, machine: &str) -> Vec<FluidConnection> {
        self.fluids_of(machine).map(|f| f.0).unwrap_or_default()
    }

    /// Machines whose blueprint entity carries a recipe (furnaces and the recycler pick theirs from their input).
    pub fn takes_recipe(&self, name: &str) -> bool {
        match self.machine_types.get(name) {
            Some(t) => t != "furnace" && t != "rocket-silo",
            None => !name.ends_with("furnace") && name != "recycler",
        }
    }

    /// A rocket silo: it builds rocket parts from its ingredients and launches them (one rocket per
    /// rocket_parts_required parts), so what it makes never leaves it.
    pub fn launches(&self, name: &str) -> bool {
        self.machine_types
            .get(name)
            .map(|t| t == "rocket-silo")
            .unwrap_or(false)
    }

    pub fn is_supported_machine(&self, name: &str) -> bool {
        self.supported_machines.iter().any(|m| m == name)
    }

    pub fn machine_geom(&self, data: &RootData, name: &str) -> MachineGeom {
        let e = data
            .entities
            .get(name)
            .unwrap_or_else(|| panic!("Unknown machine '{}'", name));
        let (conns, only_fluid) = self.fluids_of(name).unwrap_or((vec![], false));
        let burner = e
            .as_furnace()
            .map(|m| m.energy_source == "burner")
            .unwrap_or(false)
            || e.as_assembler()
                .map(|m| m.energy_source == "burner")
                .unwrap_or(false);
        MachineGeom {
            name: name.to_string(),
            w: e.width(),
            h: e.height(),
            connections: conns,
            connections_only_with_fluid_recipe: only_fluid,
            burner,
        }
    }

    /// The tables for [data] (each call starts again from the base game's): crafting machines (footprint, fluid
    /// connections from their fluid boxes, furnace or not), belt tiers (new ones keyed by their belt's name, with the
    /// underground it pairs with and a splitter of its speed), inserters and electric poles. What the data says of a
    /// base-game entity wins too (mods change them: Krastorio's undergrounds reach further), except the measured
    /// inserter rates, kept while the swing speed is the base game's. Data without exporter sections (an old
    /// recipes.json) leaves the base tables. Basic mod support: heat, odd fluid boxes and mod-specific rules are not
    /// covered.
    pub fn from_data(data: &RootData) -> GameTables {
        let mut t = GameTables::default();
        let mut made_at: IndexMap<String, Vec<f64>> = IndexMap::new();
        for r in data.recipes.values() {
            for p in r.products.iter().filter(|p| p.type_ == "fluid") {
                if let Some(default) = data.fluids.get(&p.name).and_then(|f| f.default_temperature)
                {
                    let set = made_at.entry(p.name.clone()).or_default();
                    let v = p.temperature.unwrap_or(default);
                    if !set.iter().any(|&x| x == v) {
                        set.push(v);
                    }
                }
            }
        }
        t.made_temperatures = made_at
            .into_iter()
            .filter(|(f, ts)| {
                ts.len() == 1
                    && Some(ts[0]) != data.fluids.get(f).and_then(|x| x.default_temperature)
            })
            .map(|(f, ts)| (f, ts[0]))
            .collect();
        // (Pyanodon hides the base roboport, so a player cannot build it: its own mk01, from green science.)
        t.roboport = if data.items.contains_key("py-roboport-mk01") {
            ROBOPORTS[1].clone()
        } else {
            ROBOPORTS[0].clone()
        };
        let machines: Vec<&Entity> = data
            .entities
            .values()
            .filter(|e| e.is_crafting() && e.hidden() != Some(true))
            .collect();
        let base_sizes = base_machine_sizes();
        let extra: Vec<&Entity> = machines
            .iter()
            .copied()
            .filter(|m| !base_sizes.contains_key(m.name()))
            .collect();
        let mut sizes = base_sizes;
        for m in &machines {
            sizes.insert(m.name().to_string(), (m.width(), m.height()));
        }
        t.machine_sizes = sizes;
        // A machine burning a fuel fluid takes it through a box of its own: one more input, after the recipe's.
        let energy_box = |e: &Entity| -> Option<FluidBoxData> {
            let fe = e.as_machine().and_then(|m| m.fluid_energy.as_ref())?;
            Some(FluidBoxData {
                index: 10_000,
                production_type: "input".into(),
                ..fe.fluid_box.clone()
            })
        };
        // The game lists the energy source's box among the machine's fluid boxes too (numbered 1 again): it is not a
        // recipe box, so it is left out there and comes last.
        let recipe_boxes = |e: &Entity| -> Vec<FluidBoxData> {
            let boxes = e.fluid_boxes().cloned().unwrap_or_default();
            match energy_box(e) {
                None => boxes,
                Some(eb) => boxes
                    .into_iter()
                    .filter(|fb| fb.connections != eb.connections)
                    .collect(),
            }
        };
        for m in &machines {
            let eb = energy_box(m);
            if m.fluid_boxes().is_some() || eb.is_some() {
                let mut boxes = recipe_boxes(m);
                boxes.extend(eb);
                let conns = fluid_connections_of(m.width(), m.height(), &boxes);
                t.exported_fluids.insert(
                    m.name().to_string(),
                    (
                        conns,
                        m.fluid_boxes_off_when_no_fluid_recipe() == Some(true),
                    ),
                );
            }
        }
        // The energy box's number: the last input box's (not the count of input connections, which a box with two,
        // Py's glassworks burning tar east to west, made one too many: the tar had no connection and no consumers).
        for m in &machines {
            if energy_box(m).is_some() {
                let max = t.exported_fluids[m.name()]
                    .0
                    .iter()
                    .filter(|c| c.flow == Flow::Input)
                    .map(|c| c.index)
                    .max()
                    .unwrap_or_else(|| {
                        panic!("{}: a fuel fluid box without a connection", m.name())
                    });
                t.fuel_boxes.insert(m.name().to_string(), max);
            }
        }
        t.machine_types = data
            .entities
            .values()
            .filter(|e| e.is_crafting())
            .map(|e| (e.name().to_string(), e.type_().to_string()))
            .collect();
        for m in &machines {
            if let Some(v) = m.as_machine().and_then(|x| x.vector_to_place_result) {
                let tx = (v.x + m.width() as f64 / 2.0 + 1e-6).floor() as i32;
                let ty = (v.y + m.height() as f64 / 2.0 + 1e-6).floor() as i32;
                t.result_tiles.insert(m.name().to_string(), (tx, ty));
            }
        }
        let mut supported: Vec<String> = Vec::new();
        for n in BASE_MACHINES
            .iter()
            .chain(SPACE_AGE_MACHINES.iter())
            .map(|s| s.to_string())
            .chain(extra.iter().map(|e| e.name().to_string()))
        {
            if !supported.contains(&n) {
                supported.push(n);
            }
        }
        t.supported_machines = supported;
        // Buildings destroying a fluid (Py's sinkhole and exhaust pipe): a furnace needing no power with one fluid
        // input, whose recipes take only that fluid and make nothing; per fluid the smallest.
        let void_recipes: Vec<_> = data
            .recipes
            .values()
            .filter(|r| {
                r.products.is_empty() && r.ingredients.len() == 1 && r.ingredients[0].is_fluid()
            })
            .collect();
        let mut voids: Vec<&Entity> = machines
            .iter()
            .copied()
            .filter(|e| {
                e.as_furnace()
                    .map(|f| f.energy_source == "void")
                    .unwrap_or(false)
                    && t.exported_fluids
                        .get(e.name())
                        .map(|f| f.0.iter().filter(|c| c.flow == Flow::Input).count() == 1)
                        .unwrap_or(false)
            })
            .collect();
        voids.sort_by_key(|e| e.width() * e.height()); // stable, as Kotlin's sortedBy
        for e in voids {
            let cats = e.crafting_categories().unwrap_or(&[]);
            for r in &void_recipes {
                if cats.iter().any(|c| *c == r.category) {
                    t.fluid_voids
                        .entry(r.ingredients[0].name.clone())
                        .or_insert((e.name().to_string(), r.name.clone()));
                }
            }
        }

        let Some(lg) = &data.logistics else {
            return t;
        };
        let belts: IndexMap<&str, _> = lg
            .belts
            .iter()
            .flatten()
            .filter(|b| b.hidden != Some(true))
            .map(|b| (b.name.as_str(), b))
            .collect();
        let undergrounds: IndexMap<&str, _> = lg
            .undergrounds
            .iter()
            .flatten()
            .filter(|b| b.hidden != Some(true))
            .map(|b| (b.name.as_str(), b))
            .collect();
        let splitters: Vec<_> = lg
            .splitters
            .iter()
            .flatten()
            .filter(|b| b.hidden != Some(true))
            .collect();
        let base_tiers = base_belt_tiers();
        let base: Vec<BeltTier> = base_tiers
            .values()
            .map(|bt| BeltTier {
                throughput: belts
                    .get(bt.belt.as_str())
                    .map(|b| b.items_per_second)
                    .unwrap_or(bt.throughput),
                max_underground_gap: undergrounds
                    .get(bt.underground.as_str())
                    .map(|u| u.max_distance - 1)
                    .unwrap_or(bt.max_underground_gap),
                ..bt.clone()
            })
            .collect();
        let base_names: Vec<&str> = base_tiers
            .values()
            .flat_map(|b| [b.belt.as_str(), b.underground.as_str(), b.splitter.as_str()])
            .collect();
        let added: Vec<BeltTier> = belts
            .values()
            .filter(|b| !base_names.contains(&b.name.as_str()))
            .filter_map(|b| {
                let ug =
                    b.underground
                        .as_deref()
                        .and_then(|u| undergrounds.get(u).copied())
                        .or_else(|| {
                            undergrounds.values().copied().find(|u| {
                                u.speed == b.speed && !base_names.contains(&u.name.as_str())
                            })
                        })?;
                let sp = splitters
                    .iter()
                    .find(|s| s.speed == b.speed && !base_names.contains(&s.name.as_str()))?;
                Some(BeltTier {
                    key: b.name.clone(),
                    belt: b.name.clone(),
                    underground: ug.name.clone(),
                    splitter: sp.name.clone(),
                    max_underground_gap: ug.max_distance - 1,
                    throughput: b.items_per_second,
                })
            })
            .collect();
        t.belt_tiers = base
            .into_iter()
            .chain(added)
            .map(|bt| (bt.key.clone(), bt))
            .collect();
        // An inserter's rate: a swing there and back at its rotation speed (turns per tick), one hand per swing.
        let mut inserters = base_inserters();
        let base_ins = base_inserters();
        for i in lg
            .inserters
            .iter()
            .flatten()
            .filter(|i| i.hidden != Some(true) && i.energy_source.as_deref() != Some("burner"))
        {
            let reach = (i.pickup.y.abs().round_ties_even() as i32).max(1);
            let swing = i.rotation_speed * 60.0;
            let known = base_ins.get(&i.name);
            let slots = i
                .filter_count
                .or(known.map(|k| k.filter_slots))
                .unwrap_or(0);
            let spec = match known {
                Some(k) => InserterSpec {
                    reach,
                    base_rate: if (swing - k.base_rate).abs() <= 0.15 {
                        k.base_rate
                    } else {
                        swing
                    },
                    filterable: slots > 0,
                    filter_slots: slots,
                    ..k.clone()
                },
                None => InserterSpec {
                    name: i.name.clone(),
                    reach,
                    filterable: slots > 0,
                    base_rate: swing,
                    bulk: i.bulk == Some(true),
                    tier_cost: 10 + (i.rotation_speed * 100.0) as i32,
                    filter_slots: slots,
                },
            };
            inserters.insert(i.name.clone(), spec);
        }
        t.inserters = inserters;
        let mut poles = base_poles();
        for p in lg.poles.iter().flatten().filter(|p| p.hidden != Some(true)) {
            poles.insert(
                p.name.clone(),
                PoleSpec {
                    name: p.name.clone(),
                    size: p.width,
                    supply_half: p.supply_area_distance,
                    wire_reach: p.max_wire_distance,
                },
            );
        }
        t.poles = poles;
        t
    }
}

fn cell() -> &'static RwLock<Arc<GameTables>> {
    static GAME: OnceLock<RwLock<Arc<GameTables>>> = OnceLock::new();
    GAME.get_or_init(|| RwLock::new(Arc::new(GameTables::default())))
}

/// The tables of the game data loaded last (the base game's before any is loaded). Take it once per piece of work:
/// it is one consistent set even if other data is loaded meanwhile.
pub fn game() -> Arc<GameTables> {
    cell().read().expect("game tables").clone()
}

/// Sets the tables from [data] (see [GameTables::from_data]).
pub fn register(data: &RootData) {
    let t = Arc::new(GameTables::from_data(data));
    *cell().write().expect("game tables") = t;
}

/// Puts the base game's tables back (tests).
pub fn reset() {
    *cell().write().expect("game tables") = Arc::new(GameTables::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_lanes_and_connections() {
        // A straight belt heading north: from the west (swing E... the inserter stands west and drops east).
        assert_eq!(drop_lane(Dir::E, Dir::N, Dir::N), 1);
        assert_eq!(drop_lane(Dir::W, Dir::N, Dir::N), 0);
        assert_eq!(drop_lane(Dir::N, Dir::N, Dir::N), PARALLEL_DROP_LANE);
        let c = fc(Flow::Input, 1, 1, -1, Dir::N);
        assert_eq!(place_connection(&c, 3, 3, 0, false), (1, -1));
        assert_eq!(place_connection(&c, 3, 3, 1, false), (3, 1));
        assert_eq!(place_side(&c, 1, false), Dir::E);
        assert_eq!(ug_side_feed_passes(Dir::N, Dir::E, false), 0);
    }
}
