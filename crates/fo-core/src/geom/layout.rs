//! Port of src/main/kotlin/geom/Layout.kt: placed entities and layouts, the format validate, emit and the UI read.

use crate::data::game_constants::{self as gc, GameTables};
use crate::geom::geom::{Dir, Rect, Tile};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Machine,
    Belt,
    UgIn,
    UgOut,
    Splitter,
    Inserter,
    Chest,
    Pole,
    InfinityPipe,
    InfinityChest,
    Pipe,
    PipeUg,
    Tank,
    Beacon,
    LoaderIn,
    LoaderOut,
    HeatPipe,
    /// An overflow valve (dir: the side it takes from; it lets out on the other).
    Valve,
    /// A roboport (blocks.bot_links).
    Roboport,
}

impl Kind {
    pub const ALL: [Kind; 19] = [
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

    /// The kind of a Kotlin enum name ("UG_IN"), or none.
    pub fn try_from_name(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }

    pub fn belt_family(self) -> bool {
        matches!(self, Kind::Belt | Kind::UgIn | Kind::UgOut | Kind::Splitter)
    }

    /// Kotlin's enum name ("MACHINE", "UG_IN", ...), as reports print it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Machine => "MACHINE",
            Kind::Belt => "BELT",
            Kind::UgIn => "UG_IN",
            Kind::UgOut => "UG_OUT",
            Kind::Splitter => "SPLITTER",
            Kind::Inserter => "INSERTER",
            Kind::Chest => "CHEST",
            Kind::Pole => "POLE",
            Kind::InfinityPipe => "INFINITY_PIPE",
            Kind::InfinityChest => "INFINITY_CHEST",
            Kind::Pipe => "PIPE",
            Kind::PipeUg => "PIPE_UG",
            Kind::Tank => "TANK",
            Kind::Beacon => "BEACON",
            Kind::LoaderIn => "LOADER_IN",
            Kind::LoaderOut => "LOADER_OUT",
            Kind::HeatPipe => "HEAT_PIPE",
            Kind::Valve => "VALVE",
            Kind::Roboport => "ROBOPORT",
        }
    }
}

/// "Work while [signal] [comparator] [constant]" ([signal] a fluid when [fluid], else an item).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CircuitCondition {
    pub signal: String,
    pub comparator: String,
    pub constant: i32,
    pub fluid: bool,
}

impl CircuitCondition {
    pub fn new(signal: impl Into<String>, comparator: impl Into<String>, constant: i32, fluid: bool) -> Self {
        CircuitCondition { signal: signal.into(), comparator: comparator.into(), constant, fluid }
    }
}

/// One entity of a layout, in tile coordinates with top-left (x, y).
/// [dir] means: travel direction for belts, undergrounds and splitters; pickup side for inserters (as in the
/// blueprint); fluid input side for machines.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedEntity {
    pub name: String,
    pub kind: Kind,
    pub x: i32,
    pub y: i32,
    pub dir: Dir,
    pub recipe: Option<String>,
    /// Item for infinity chests (what they supply), filtered sink chests and filtered inserters.
    pub item: Option<String>,
    /// Fluid for infinity pipes.
    pub fluid: Option<String>,
    /// Net id, for renders and validator messages only; not written to blueprints.
    pub net: Option<i32>,
    /// Machines: mirrored (2.0 blueprint "mirror"); applied before the rotation in [dir].
    pub mirror: bool,
    /// Infinity pipes: keep the pipe empty (a sink for [fluid]) instead of full.
    pub drain: bool,
    pub w: i32,
    pub h: i32,
    /// Machines and inserters: works only while this condition holds on its circuit network (none: always).
    pub circuit: Option<CircuitCondition>,
    /// Machines and beacons: modules in their slots, in slot order (blueprint item requests).
    pub modules: Option<Vec<String>>,
    /// Inserters: a blacklist filter, takes everything but these (none: none; [item] is a whitelist of one).
    pub blacklist: Option<Vec<String>>,
    /// Inserters: a whitelist of several items (none: none; one item is [item]). Out of a machine whose products
    /// going elsewhere outnumber the inserter's filter slots, the few that go onto a mixed belt (Py's
    /// slaughterhouses: eight products, a long-handed inserter with three slots).
    pub whitelist: Option<Vec<String>>,
    /// Crafting machines: items for construction bots to bring into input slots once (production loop seeds): item,
    /// slot, count.
    pub seeds: Option<Vec<(String, i32, i32)>>,
    /// Infinity pipes (test copies): hold the pipe at most this full (0..1), [drain] or not.
    pub keep_at_most: Option<f64>,
    /// Belts: put what the whole belt holds on its circuit network (a catalyst's return loop, see route loop gates).
    pub read_belt: bool,
    /// Machines: put what they hold (not the craft in hand) on their circuit network (route overflow after user).
    pub read_contents: bool,
    /// Requester chests: how many of [item] they ask the logistic network for (blocks.bot_links).
    pub request: Option<i32>,
    /// Chests: how many of their slots can be used (the inventory bar; none: all).
    pub bar: Option<i32>,
    /// Inserters: works only while this holds for what the logistic network it stands in holds (route overflow last).
    pub logistic: Option<CircuitCondition>,
}

impl Eq for PlacedEntity {}

impl Hash for PlacedEntity {
    fn hash<H: Hasher>(&self, s: &mut H) {
        self.name.hash(s);
        self.kind.hash(s);
        self.x.hash(s);
        self.y.hash(s);
        self.dir.hash(s);
        self.recipe.hash(s);
        self.item.hash(s);
        self.fluid.hash(s);
        self.net.hash(s);
        self.mirror.hash(s);
        self.drain.hash(s);
        self.w.hash(s);
        self.h.hash(s);
        self.circuit.hash(s);
        self.modules.hash(s);
        self.blacklist.hash(s);
        self.whitelist.hash(s);
        self.seeds.hash(s);
        self.keep_at_most.map(f64::to_bits).hash(s);
        self.read_belt.hash(s);
        self.read_contents.hash(s);
        self.request.hash(s);
        self.bar.hash(s);
        self.logistic.hash(s);
    }
}

impl PlacedEntity {
    /// An entity with its default size (see [PlacedEntity::default_size]) and nothing else set; other fields by
    /// struct update: `PlacedEntity { recipe: Some(r), ..PlacedEntity::new(name, Kind::Machine, x, y, Dir::N) }`.
    pub fn new(name: impl Into<String>, kind: Kind, x: i32, y: i32, dir: Dir) -> Self {
        let name = name.into();
        let (w, h) = Self::default_size(&name, kind, dir);
        PlacedEntity {
            name,
            kind,
            x,
            y,
            dir,
            recipe: None,
            item: None,
            fluid: None,
            net: None,
            mirror: false,
            drain: false,
            w,
            h,
            circuit: None,
            modules: None,
            blacklist: None,
            whitelist: None,
            seeds: None,
            keep_at_most: None,
            read_belt: false,
            read_contents: false,
            request: None,
            bar: None,
            logistic: None,
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }
    pub fn tile(&self) -> Tile {
        Tile::new(self.x, self.y)
    }

    /// Comparable identity without debug-only fields.
    pub fn stripped(&self) -> PlacedEntity {
        PlacedEntity { net: None, ..self.clone() }
    }

    pub fn default_size(name: &str, kind: Kind, dir: Dir) -> (i32, i32) {
        let g = gc::game();
        Self::default_size_in(&g, name, kind, dir)
    }

    pub fn default_size_in(g: &GameTables, name: &str, kind: Kind, dir: Dir) -> (i32, i32) {
        match kind {
            Kind::Machine => g.machine_sizes.get(name).copied().unwrap_or((3, 3)),
            Kind::Splitter => {
                if dir.axis() == 1 {
                    (2, 1)
                } else {
                    (1, 2)
                }
            }
            Kind::Pole => g.footprint(name),
            Kind::Tank => (3, 3),
            Kind::Beacon => (3, 3),
            Kind::Roboport => {
                let s = g.roboport_size(name);
                (s, s)
            }
            Kind::LoaderIn | Kind::LoaderOut => {
                if dir.axis() == 1 {
                    (1, 2)
                } else {
                    (2, 1)
                }
            }
            _ => (1, 1),
        }
    }

    pub fn kind_of(name: &str, ug_type: Option<&str>) -> Kind {
        Self::try_kind_of(name, ug_type).unwrap_or_else(|| panic!("Unknown entity '{}'", name))
    }

    pub fn try_kind_of(name: &str, ug_type: Option<&str>) -> Option<Kind> {
        let g = gc::game();
        let tier = g.tier_of_entity(name);
        Some(match tier {
            Some(t) if name == t.belt => Kind::Belt,
            Some(t) if name == t.underground => {
                if ug_type == Some("output") {
                    Kind::UgOut
                } else {
                    Kind::UgIn
                }
            }
            Some(t) if name == t.splitter => Kind::Splitter,
            _ if g.is_inserter(name) => Kind::Inserter,
            _ if name == gc::INFINITY_CHEST => Kind::InfinityChest,
            _ if gc::is_chest(name) => Kind::Chest,
            _ if g.is_pole(name) => Kind::Pole,
            _ if name == gc::INFINITY_PIPE => Kind::InfinityPipe,
            _ if g.machine_sizes.contains_key(name) => Kind::Machine,
            _ if name == gc::PIPE || gc::PIPE_ALIASES.contains(&name) => Kind::Pipe,
            _ if name == gc::PIPE_TO_GROUND || gc::PIPE_TO_GROUND_ALIASES.contains(&name) => Kind::PipeUg,
            _ if name == gc::STORAGE_TANK => Kind::Tank,
            _ if name == gc::BEACON => Kind::Beacon,
            _ if gc::is_loader(name) => {
                if ug_type == Some("input") {
                    Kind::LoaderIn
                } else {
                    Kind::LoaderOut
                }
            }
            _ if name == gc::HEAT_PIPE => Kind::HeatPipe,
            _ if name == gc::OVERFLOW_VALVE => Kind::Valve,
            _ if gc::is_roboport(name) => Kind::Roboport,
            _ => return None,
        })
    }

    /// Inserter reach from its name (1, or 2 for long-handed).
    pub fn reach(&self) -> i32 {
        gc::game().inserter(&self.name).reach
    }
    pub fn reach_in(&self, g: &GameTables) -> i32 {
        g.inserter(&self.name).reach
    }
    /// Tile an inserter picks from.
    pub fn pickup_tile(&self) -> Tile {
        self.tile().step(self.dir, self.reach())
    }
    pub fn pickup_tile_in(&self, g: &GameTables) -> Tile {
        self.tile().step(self.dir, self.reach_in(g))
    }
    /// Tile an inserter drops into.
    pub fn drop_tile(&self) -> Tile {
        self.tile().step(self.dir.opposite(), self.reach())
    }
    pub fn drop_tile_in(&self, g: &GameTables) -> Tile {
        self.tile().step(self.dir.opposite(), self.reach_in(g))
    }
    /// Tile a belt-family entity pushes items into (none for underground entrances, which go below ground).
    pub fn output_tile(&self) -> Option<Tile> {
        match self.kind {
            Kind::Belt | Kind::UgOut => Some(self.tile() + self.dir),
            _ => None,
        }
    }
}

/// A floor tile of the blueprint ([name] is a tile prototype, e.g. hazard-concrete-left).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct GroundTile {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// The ring of tiles just inside [r], as floor tiles named [name].
pub fn border_tiles(r: &Rect, name: &str) -> Vec<GroundTile> {
    r.iter_tiles()
        .filter(|t| t.x == r.x || t.y == r.y || t.x == r.x2() || t.y == r.y2())
        .map(|t| GroundTile { name: name.to_string(), x: t.x, y: t.y })
        .collect()
}

/// The final format consumed by validate, emit and the UI.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Box size; entities may also lie in the ring around it (ports, harness, outside poles).
    pub w: i32,
    pub h: i32,
    pub entities: Vec<PlacedEntity>,
    /// Copper wires between poles, as entity indices.
    pub wires: Vec<(usize, usize)>,
    pub label: String,
    /// Floor tiles (markers: block borders, reserved areas); entities stand on top of them.
    pub tiles: Vec<GroundTile>,
    /// Red or green circuit wires: entity indices and the colour ([gc::WIRE_RED] or GREEN).
    pub circuit_wires: Vec<(usize, usize, i32)>,
}

pub const DEFAULT_LABEL: &str = "factorio-optimizer layout";

impl Layout {
    pub fn new(w: i32, h: i32, entities: Vec<PlacedEntity>) -> Layout {
        Layout { w, h, entities, wires: vec![], label: DEFAULT_LABEL.to_string(), tiles: vec![], circuit_wires: vec![] }
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.entities.iter().filter(|e| e.kind == kind).count()
    }

    /// Map tile -> entity index; later entities overwrite earlier ones (the validator reports overlaps separately).
    pub fn tile_index(&self) -> HashMap<Tile, usize> {
        let mut m = HashMap::new();
        for (i, e) in self.entities.iter().enumerate() {
            for t in e.rect().iter_tiles() {
                m.insert(t, i);
            }
        }
        m
    }

    pub fn bounds(&self) -> Rect {
        if self.entities.is_empty() {
            return Rect::new(0, 0, self.w, self.h);
        }
        let x0 = 0.min(self.entities.iter().map(|e| e.x).min().unwrap());
        let y0 = 0.min(self.entities.iter().map(|e| e.y).min().unwrap());
        let x1 = (self.w - 1).max(self.entities.iter().map(|e| e.rect().x2()).max().unwrap());
        let y1 = (self.h - 1).max(self.entities.iter().map(|e| e.rect().y2()).max().unwrap());
        Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    }
}
