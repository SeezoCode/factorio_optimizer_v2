//! Port of src/main/kotlin/route/PortEnds.kt: the ends of a block's ports built just outside the block (chests,
//! requesters, fluid voids), the way out each corridor port keeps, and the fluid void buildings turned to their pipe.

use crate::config::RunConfiguration;
use crate::data::game_constants::{self as gc, game, place_connection, place_side, Flow};
use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use crate::plan::{Port, ProductionPlan};
use crate::util::jhash::JMap;
use crate::util::jhash::JSet;
use crate::validate::{OutputSpec, SourceSpec};
use std::collections::{HashMap, HashSet};

/// A block's layout with its port ends built: entities added, ports marked, the tiles they took outside the box.
#[derive(Clone, Debug, PartialEq)]
pub struct PortEnds {
    pub entities: Vec<PlacedEntity>,
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
    /// (A `HashSet` in the Kotlin version: iterated in Java's order, which the trial's outside tiles keep.)
    pub outside: JSet<Tile>,
    /// Ports no end found room at (the layout is no good: its port would lead nowhere).
    pub missing: Vec<String>,
}

/// What a pipe joins when it stands beside it (an inserter or chest it does not).
pub const JOINS_PIPES: [Kind; 6] =
    [Kind::Pipe, Kind::PipeUg, Kind::Tank, Kind::InfinityPipe, Kind::Valve, Kind::Machine];

/// [JOINS_PIPES] without machines: what a void's pipe would join beside it.
const FLUID_KINDS: [Kind; 5] = [Kind::Pipe, Kind::PipeUg, Kind::Tank, Kind::InfinityPipe, Kind::Valve];

/// Plan port [port] (none for -1 or a port the plan does not have: Kotlin's `getOrNull`).
fn port_of(plan: &ProductionPlan, port: i32) -> Option<&Port> {
    usize::try_from(port).ok().and_then(|i| plan.ports.get(i))
}

fn in_box(t: Tile, w: i32, h: i32) -> bool {
    (0..w).contains(&t.x) && (0..h).contains(&t.y)
}

/// The layout as ends are added to it: entities, what stands on each tile (the last added there), the tiles taken
/// outside the box, and the ways out ([exit_room]) ends keep off.
struct Ends {
    ents: Vec<PlacedEntity>,
    occ: HashMap<Tile, usize>,
    outside: JSet<Tile>,
    room: JMap<Tile, ExitTile>,
    w: i32,
    h: i32,
}

impl Ends {
    fn at(&self, t: Tile) -> Option<&PlacedEntity> {
        self.occ.get(&t).map(|&i| &self.ents[i])
    }

    fn free(&self, t: Tile, kind: Kind) -> bool {
        !self.occ.contains_key(&t) && self.room.get(&t).map(|r| !r.line && !JOINS_PIPES.contains(&kind)).unwrap_or(true)
    }

    fn add(&mut self, e: PlacedEntity) {
        let i = self.ents.len();
        for t in e.rect().iter_tiles() {
            self.occ.insert(t, i);
            if !in_box(t, self.w, self.h) {
                self.outside.insert(t);
            }
        }
        self.ents.push(e);
    }

    /// [d], then whichever of its two sides leave the box from [t].
    fn sides(&self, t: Tile, d: Dir) -> Vec<Dir> {
        let mut out = vec![d];
        out.extend([d.cw(), d.ccw()].into_iter().filter(|&s| !in_box(t + s, self.w, self.h)));
        out
    }

    /// The void's valve, pipes and building straight out of [t] heading [dir], or none: see [with_port_ends].
    fn void_along(
        &self,
        t: Tile,
        dir: Dir,
        o: &OutputSpec,
        name: &str,
        recipe: &str,
        config: &RunConfiguration,
    ) -> Option<Vec<PlacedEntity>> {
        let v0 = t + dir;
        let net = self.at(t).and_then(|e| e.net);
        for k in 0..=8 {
            let chain: Vec<Tile> = (1..=k).map(|i| v0.step(dir, i)).collect();
            if !self.free(v0, Kind::Valve) || chain.iter().any(|&c| !self.free(c, Kind::Pipe)) {
                return None;
            }
            if chain.iter().any(|&p| {
                [dir.cw(), dir.ccw()].into_iter().any(|s| self.at(p + s).is_some_and(|e| FLUID_KINDS.contains(&e.kind)))
            }) {
                return None;
            }
            let v = fluid_void_at(name, recipe, chain.last().copied().unwrap_or(v0), dir.opposite())?;
            if v.rect().iter_tiles().any(|x| !self.free(x, Kind::Machine) || x == v0 || chain.contains(&x)) {
                continue;
            }
            let mut out = vec![PlacedEntity {
                fluid: Some(o.item.clone()),
                net,
                ..PlacedEntity::new(gc::OVERFLOW_VALVE, Kind::Valve, v0.x, v0.y, dir.opposite())
            }];
            out.extend(chain.iter().map(|c| PlacedEntity {
                fluid: Some(o.item.clone()),
                net,
                ..PlacedEntity::new(&config.fluids.pipe, Kind::Pipe, c.x, c.y, Dir::N)
            }));
            out.push(v);
            return Some(out);
        }
        None
    }
}

/// The ends of a block's ports that do not go on to the corridors or the factory's edge (plan.Port.end), built just
/// outside the block where its port belt or pipe ends, as part of the block (docs/STITCH_REWRITE.md): the floorplan
/// then keeps room for them and the stitch only copies them.
/// - `chest` (a local sink, blocks.local_sinks) and `provider` (a robot link's sending end, blocks.bot_links): an
///   inserter off the port's last belt into a chest beyond it. A fluid's `chest` is a `void`; a fluid's `provider`
///   is left out, with a note in [PortEnds::missing].
/// - `requester` (a robot link's receiving end): a requester chest asking for ten minutes' worth (at least 10) and an
///   inserter from it onto the port's first belt.
/// - `void` (a small fluid by-product): an overflow valve on the tile out of the port's pipe (the block's own users
///   keep what they need), then the building that destroys the fluid, turned to take from it, a few pipes further on
///   where that does not fit.
///
/// Each goes straight out from the port, else out of either side where that leaves the box.
pub fn with_port_ends(
    entities: &[PlacedEntity],
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
    plan: &ProductionPlan,
    config: &RunConfiguration,
    w: i32,
    h: i32,
) -> PortEnds {
    let end_of = |port: i32| port_of(plan, port).map(|p| p.end.as_str()).unwrap_or("edge");
    if sources.iter().all(|s| end_of(s.port) == "edge") && outputs.iter().all(|o| end_of(o.port) == "edge") {
        return PortEnds {
            entities: entities.to_vec(),
            sources: sources.to_vec(),
            outputs: outputs.to_vec(),
            outside: JSet::new(),
            missing: Vec::new(),
        };
    }
    let mut occ: HashMap<Tile, usize> = HashMap::new();
    for (i, e) in entities.iter().enumerate() {
        for t in e.rect().iter_tiles() {
            occ.insert(t, i);
        }
    }
    // The ports that go on to the corridors keep their way out: no end on it, nothing a pipe would join beside it.
    let room = exit_room(sources, outputs, plan, w, h, |t| occ.get(&t).map(|&i| &entities[i]));
    let mut ends = Ends { ents: entities.to_vec(), occ, outside: JSet::new(), room, w, h };
    let mut missing: Vec<String> = Vec::new();
    let inserter = ["fast-inserter", "inserter", "bulk-inserter"]
        .into_iter()
        .find(|n| config.inserters.allowed.iter().any(|a| a == n))
        .unwrap_or("inserter");
    let blocks = config.blocks.as_ref();
    // Out of the box from a tile: the way the box's edge faces where it lies.
    let outward = |t: Tile| outward_of(t, w, h);

    let mut outs: Vec<OutputSpec> = Vec::with_capacity(outputs.len());
    for o in outputs {
        // A fluid sunk locally is destroyed (old splits, the Kotlin version's among them, marked fluids `chest`).
        let end = match end_of(o.port) {
            "chest" if o.fluid => "void",
            e => e,
        };
        match end {
            // (Not a fluid: it cannot go into a chest. The Kotlin version gave one an inserter and a chest.)
            "chest" | "provider" if !o.fluid => {
                let e = ends.at(o.tile);
                let net = e.and_then(|e| e.net);
                let d = e.filter(|e| e.kind.belt_family()).map(|e| e.dir).unwrap_or_else(|| outward(o.tile));
                let s = ends
                    .sides(o.tile, d)
                    .into_iter()
                    .find(|&s| ends.free(o.tile + s, Kind::Inserter) && ends.free(o.tile.step(s, 2), Kind::Chest));
                let Some(s) = s else {
                    missing.push(format!("no room for the {} {} at {}", o.item, end, o.tile));
                    outs.push(o.clone());
                    continue;
                };
                let at = o.tile + s;
                ends.add(PlacedEntity { net, ..PlacedEntity::new(inserter, Kind::Inserter, at.x, at.y, s.opposite()) });
                let provider = end == "provider";
                let chest = if provider {
                    blocks.map(|b| b.bot_provider_chest.as_str()).unwrap_or("passive-provider-chest")
                } else {
                    blocks.map(|b| b.local_sink_chest.as_str()).unwrap_or("steel-chest")
                };
                let c = o.tile.step(s, 2);
                ends.add(PlacedEntity {
                    bar: if provider { blocks.and_then(|b| b.bot_provider_slots) } else { None },
                    ..PlacedEntity::new(chest, Kind::Chest, c.x, c.y, Dir::N)
                });
                outs.push(OutputSpec { local: true, bot: provider, ..o.clone() });
            }
            "void" => {
                let Some((name, recipe)) = game().fluid_void(&o.item) else {
                    missing.push(format!("nothing destroys {}", o.item));
                    outs.push(o.clone());
                    continue;
                };
                let t = o.tile;
                let d = port_of(plan, o.port)
                    .and_then(|p| p.specs.iter().find_map(|s| s.edge.as_deref().and_then(Dir::try_from_name)))
                    .unwrap_or_else(|| outward(t));
                let mut dirs = vec![d];
                if ends.at(t).map(|e| e.kind) == Some(Kind::Pipe) {
                    dirs.extend([d.cw(), d.ccw()].into_iter().filter(|&s| !in_box(t + s, w, h)));
                }
                let placed = dirs.into_iter().find_map(|dir| ends.void_along(t, dir, o, &name, &recipe, config));
                match placed {
                    None => {
                        missing.push(format!("no room for a void for {} at {}", o.item, t));
                        outs.push(o.clone());
                    }
                    Some(placed) => {
                        let sink = placed[0].tile();
                        for e in placed {
                            ends.add(e);
                        }
                        outs.push(OutputSpec { local: true, sink: Some(sink), ..o.clone() });
                    }
                }
            }
            "provider" => {
                // (A fluid cannot go into a robot's chest.)
                missing.push(format!("{} is a fluid: no {} for it at {}", o.item, end, o.tile));
                outs.push(o.clone());
            }
            _ => outs.push(o.clone()),
        }
    }
    let mut srcs: Vec<SourceSpec> = Vec::with_capacity(sources.len());
    for s in sources {
        if end_of(s.port) != "requester" || s.fluid {
            srcs.push(s.clone());
            continue;
        }
        let e = ends.at(s.tile);
        let net = e.and_then(|e| e.net);
        let d = e.filter(|e| e.kind.belt_family()).map(|e| e.dir.opposite()).unwrap_or_else(|| outward(s.tile));
        let side = ends
            .sides(s.tile, d)
            .into_iter()
            .find(|&x| ends.free(s.tile + x, Kind::Inserter) && ends.free(s.tile.step(x, 2), Kind::Chest));
        let Some(side) = side else {
            missing.push(format!("no room for the {} requester at {}", s.item, s.tile));
            srcs.push(s.clone());
            continue;
        };
        let at = s.tile + side;
        ends.add(PlacedEntity { net, ..PlacedEntity::new(inserter, Kind::Inserter, at.x, at.y, side) });
        let c = s.tile.step(side, 2);
        let chest = blocks.map(|b| b.bot_requester_chest.as_str()).unwrap_or("requester-chest");
        ends.add(PlacedEntity {
            item: Some(s.item.clone()),
            request: Some(10.max((s.rate * 600.0).ceil() as i32)),
            ..PlacedEntity::new(chest, Kind::Chest, c.x, c.y, Dir::N)
        });
        srcs.push(SourceSpec { requester: true, ..s.clone() });
    }
    PortEnds { entities: ends.ents, sources: srcs, outputs: outs, outside: ends.outside, missing }
}

/// Out of a [w] x [h] box from [t]: the way the box's edge faces where [t] lies.
pub fn outward_of(t: Tile, w: i32, h: i32) -> Dir {
    if t.x < 0 {
        Dir::W
    } else if t.x >= w {
        Dir::E
    } else if t.y < 0 {
        Dir::N
    } else if t.y >= h {
        Dir::S
    } else if t.x == 0 {
        Dir::W
    } else if t.x == w - 1 {
        Dir::E
    } else if t.y == 0 {
        Dir::N
    } else {
        Dir::S
    }
}

/// A tile on a port's way out: on its [ExitTile::line] straight out (nothing of an end goes there), else beside a
/// pipe's line.
#[derive(Clone, Debug, PartialEq)]
pub struct ExitTile {
    pub item: String,
    pub line: bool,
}

/// The way out of each port that goes on to the corridors (end `edge`): the tiles straight out of it (two for a belt,
/// which may turn right after; four for a pipe, whose stitch may need a pipe-to-ground pair and somewhere clean to
/// come up) and, for a pipe, the tiles beside them, where another fluid's pipe or a machine would join it. An end
/// built there walls the port in: Py production science's molten-glass port, between molten-silver's void pipes and
/// molten-solder's sinkhole, could reach no corridor at all.
///
/// (A `HashMap` in the Kotlin version: the map iterates in Java's order.)
pub fn exit_room<'e>(
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
    plan: &ProductionPlan,
    w: i32,
    h: i32,
    at: impl Fn(Tile) -> Option<&'e PlacedEntity>,
) -> JMap<Tile, ExitTile> {
    let mut room: JMap<Tile, ExitTile> = JMap::new();
    let mut keep = |port: i32, t: Tile, item: &str, fluid: bool, output: bool| {
        let p = port_of(plan, port);
        if p.map(|p| p.end.as_str()).unwrap_or("edge") != "edge" {
            return;
        }
        let edge = p.and_then(|p| {
            let mut ds: Vec<Dir> = Vec::new();
            for d in p.specs.iter().filter_map(|s| s.edge.as_deref().and_then(Dir::try_from_name)) {
                if !ds.contains(&d) {
                    ds.push(d);
                }
            }
            if ds.len() == 1 {
                Some(ds[0])
            } else {
                None
            }
        });
        let d = edge
            .or_else(|| at(t).filter(|e| e.kind.belt_family()).map(|e| if output { e.dir } else { e.dir.opposite() }))
            .unwrap_or_else(|| outward_of(t, w, h));
        for i in 1..=(if fluid { 4 } else { 2 }) {
            let u = t.step(d, i);
            room.insert(u, ExitTile { item: item.to_string(), line: true });
            if fluid {
                for x in [u + d.cw(), u + d.ccw()] {
                    if room.get(&x).map(|r| r.line) != Some(true) {
                        room.insert(x, ExitTile { item: item.to_string(), line: false });
                    }
                }
            }
        }
    };
    for o in outputs {
        if !o.local {
            keep(o.port, o.tile, &o.item, o.fluid, true);
        }
    }
    for s in sources {
        if !s.requester {
            keep(s.port, s.tile, &s.item, s.fluid, false);
        }
    }
    room
}

/// The first port of a finished block layout whose way out ([exit_room]) one of its port ends stands on, or none:
/// layouts from before ends kept off it. Ends are the chests, inserters, valves, pipes and voids a block has outside
/// its box apart from its ports' own tiles.
pub fn walled_port(
    entities: &[PlacedEntity],
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
    plan: &ProductionPlan,
    w: i32,
    h: i32,
) -> Option<String> {
    let mut occ: HashMap<Tile, usize> = HashMap::new();
    for (i, e) in entities.iter().enumerate() {
        for t in e.rect().iter_tiles() {
            occ.insert(t, i);
        }
    }
    let room = exit_room(sources, outputs, plan, w, h, |t| occ.get(&t).map(|&i| &entities[i]));
    let port_tiles: HashSet<Tile> = sources.iter().map(|s| s.tile).chain(outputs.iter().map(|o| o.tile)).collect();
    const END_KINDS: [Kind; 5] = [Kind::Chest, Kind::Inserter, Kind::Valve, Kind::Pipe, Kind::Machine];
    for e in entities {
        if !END_KINDS.contains(&e.kind) {
            continue;
        }
        for t in e.rect().iter_tiles() {
            if in_box(t, w, h) || port_tiles.contains(&t) {
                continue;
            }
            let Some(r) = room.get(&t) else { continue };
            if r.line || JOINS_PIPES.contains(&e.kind) {
                return Some(format!("a {} on the way out of its {} port", e.name, r.item));
            }
        }
    }
    None
}

/// Building [name] (a fluid void, see [gc::GameTables::fluid_void]) set to [recipe], turned so that its one fluid
/// connection takes from a pipe on [pipe] lying [toward] of it; none if no turn does.
pub fn fluid_void_at(name: &str, recipe: &str, pipe: Tile, toward: Dir) -> Option<PlacedEntity> {
    let g = game();
    let inputs: Vec<_> = g.base_fluid_connections(name).into_iter().filter(|c| c.flow == Flow::Input).collect();
    let [c] = inputs.as_slice() else { return None };
    let &(w, h) = g.machine_sizes.get(name)?;
    for rot in 0..4 {
        if place_side(c, rot, false) != toward {
            continue;
        }
        let (dx, dy) = place_connection(c, w, h, rot, false);
        let (rw, rh) = if rot % 2 == 0 { (w, h) } else { (h, w) };
        return Some(PlacedEntity {
            recipe: Some(recipe.to_string()),
            w: rw,
            h: rh,
            ..PlacedEntity::new(name, Kind::Machine, pipe.x - dx, pipe.y - dy, Dir::from_ordinal(rot as usize))
        });
    }
    None
}
