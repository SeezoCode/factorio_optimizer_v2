//! Port of the stitch of src/main/kotlin/blocks/Factory.kt: the finished blocks placed as a floorplan says and the
//! belts and pipes between them routed through the corridors ([stitch_route]); the padding grown near where routing
//! failed ([grow]) and given back where it stayed empty ([tighten]).
//!
//! Stitching runs only on command (docs/RUST_PORT.md): nothing here is started by the block search.

use crate::blocks::parallel_route::route_corridors;
use crate::blocks::rotate::turned;
use crate::blocks::split::{BlockPlan, Link, Split, EDGE, HUB};
use crate::config::{ConfigSource, RunConfiguration, Tuning};
use crate::data::game_constants::{game, PIPE_TO_GROUND, PIPE_TO_GROUND_GAP};
use crate::geom::{Dir, Kind, PlacedEntity, Rect, Tile};
use crate::place::{port_candidates, PlacedMachine, Placement};
use crate::plan::{Net, Port, ProductionPlan, Role, Terminal};
use crate::route::RouteProblem;
use crate::search::TrialResult;
use crate::validate::{OutputSpec, SourceSpec};
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A block's layout as the floorplan may place it: turned [rot] clockwise quarter turns from the search's.
#[derive(Clone, Debug)]
pub struct BlockShape {
    pub layout: Arc<TrialResult>,
    pub rot: i32,
}

/// Where everything goes: block boxes, reserved boxes, the factory size, which shape of each block and its turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Arrangement {
    pub boxes: Vec<Rect>,
    pub reserved: Vec<Rect>,
    pub w: i32,
    pub h: i32,
    pub shape: Vec<usize>,
    pub rot: Vec<i32>,
}

/// Everything placed and routed, before poles and validation.
#[derive(Clone, Debug)]
pub struct Stitched {
    pub entities: Vec<PlacedEntity>,
    pub machines: Vec<PlacedMachine>,
    pub sources: Vec<SourceSpec>,
    pub outputs: Vec<OutputSpec>,
    pub w: i32,
    pub h: i32,
    pub block_rects: Vec<Rect>,
    pub reserved_rects: Vec<Rect>,
    /// Each block's layout as placed (turned), and its turn.
    pub layouts: Vec<Arc<TrialResult>>,
    pub rot: Vec<i32>,
    /// What the stitch put on a corridor tile and why (link ends, junctions, the router's nets), for reports.
    pub tile_notes: HashMap<Tile, Vec<String>>,
}

/// A stitch that routed, or why not: tiles near the trouble, and factory edges a corridor link could not reach.
#[derive(Clone, Debug)]
pub struct StitchAttempt {
    pub stitched: Option<Stitched>,
    pub trouble: Vec<Tile>,
    pub why: String,
    pub edges: IndexSet<Dir>,
    /// Lane pairs (lower link id) whose belts did not route at their junction.
    pub bad_pairs: IndexSet<usize>,
}

impl StitchAttempt {
    fn failed(trouble: Vec<Tile>, why: impl Into<String>) -> StitchAttempt {
        StitchAttempt { stitched: None, trouble, why: why.into(), edges: IndexSet::new(), bad_pairs: IndexSet::new() }
    }
}

/// A stitch whose corridors did not route, for a report (the Kotlin version drew it; here the caller keeps it for the
/// live view): everything placed, the trouble marked, and the text the Kotlin version wrote beside its picture.
#[derive(Clone, Debug)]
pub struct FailedStitch {
    /// What it was: "stitch W x H" for corridors that did not route, the assembly's label for a factory that failed
    /// validation.
    pub title: String,
    pub w: i32,
    pub h: i32,
    pub entities: Vec<PlacedEntity>,
    pub trouble: Vec<Tile>,
    pub unreached: Vec<Tile>,
    pub report: String,
}

/// How a stitch routes: lane pairs whose junction goes in front of the consumer, the corridor links' coarse cells
/// (blocks.stitch "global"), threads for the corridors, and how long routing may take.
pub struct StitchOptions<'a> {
    /// Lane pairs (by their lower link id) whose junction goes right in front of the consumer instead.
    pub at_consumer: &'a IndexSet<usize>,
    /// Per link, the coarse cells its global route runs through (blocks.stitch "global").
    pub guides: &'a IndexMap<i32, Vec<Tile>>,
    /// Threads the corridors may be routed on, in groups by their global routes ([route_corridors]).
    pub threads: usize,
    /// The router's endgame without a work budget (its rounds alone bound it); the golden tests stitch so.
    pub untimed_endgame: bool,
    /// Routing stops by then with what it has (Kotlin: 33 minutes); negotiation goes on past [soft] (6 minutes) only
    /// while it converges, and stops by [negotiation] (25 minutes), leaving the rest for the endgame.
    pub hard: Duration,
    pub soft: Duration,
    pub negotiation: Duration,
    pub say: &'a (dyn Fn(&str) + Sync),
    /// Called with each stitch whose corridors did not route (none: nothing kept).
    pub debug: Option<&'a (dyn Fn(&FailedStitch) + Sync)>,
}

impl<'a> StitchOptions<'a> {
    pub fn new(at_consumer: &'a IndexSet<usize>, guides: &'a IndexMap<i32, Vec<Tile>>, say: &'a (dyn Fn(&str) + Sync)) -> Self {
        StitchOptions {
            at_consumer,
            guides,
            threads: 1,
            untimed_endgame: false,
            hard: Duration::from_millis(1_980_000),
            soft: Duration::from_millis(360_000),
            negotiation: Duration::from_millis(1_500_000),
            say,
            debug: None,
        }
    }
}

/// Kotlin's `List.toString()`.
fn kt_list<S: AsRef<str>>(xs: &[S]) -> String {
    format!("[{}]", xs.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", "))
}

/// The box side a port tile of a [w] x [h] block is on (on the ring around it, or on its edge).
fn side_of(t: Tile, w: i32, h: i32) -> Dir {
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

fn link_name(l: &Link) -> String {
    let end = |b: i32| {
        if b >= 0 {
            format!("block {}", b + 1)
        } else if l.hub() {
            "hub".to_string()
        } else {
            "edge".to_string()
        }
    };
    format!(
        "link {} {} {}->{}{}",
        l.id,
        l.item,
        end(l.from),
        end(l.to),
        l.pair.map(|p| format!(" (lane pair of {})", p)).unwrap_or_default()
    )
}

/// What the stitch has placed so far, by tile.
struct Board {
    w: i32,
    h: i32,
    entities: Vec<PlacedEntity>,
    by_tile: HashMap<Tile, usize>,
    block_tiles: HashSet<Tile>,
    no_tunnel: HashSet<Tile>,
    /// Where each fluid link's corridor pipe starts: two of different fluids side by side would join.
    fluid_heads: HashMap<Tile, String>,
    notes: HashMap<Tile, Vec<String>>,
}

impl Board {
    fn push(&mut self, e: PlacedEntity) {
        let i = self.entities.len();
        for t in e.rect().iter_tiles() {
            self.by_tile.insert(t, i);
        }
        self.entities.push(e);
    }
    fn at(&self, t: Tile) -> Option<&PlacedEntity> {
        self.by_tile.get(&t).map(|&i| &self.entities[i])
    }
    fn note(&mut self, t: Tile, what: String) {
        self.notes.entry(t).or_default().push(what);
    }
    fn in_bounds(&self, t: Tile) -> bool {
        t.x >= 0 && t.x < self.w && t.y >= 0 && t.y < self.h
    }
    fn free(&self, t: Tile) -> bool {
        self.in_bounds(t) && !self.block_tiles.contains(&t) && !self.by_tile.contains_key(&t)
    }
    /// A pipe of [fluid] on [t] would join something beside it other than its [port]: another fluid's pipe, a
    /// pipe-to-ground of another fluid open towards it, or a machine.
    fn foreign(&self, t: Tile, fluid: &str, port: Tile) -> bool {
        Dir::ALL.iter().any(|&d| {
            let u = t + d;
            u != port
                && self.at(u).is_some_and(|e| {
                    (e.kind == Kind::Pipe && e.fluid.as_deref() != Some(fluid))
                        || (e.kind == Kind::PipeUg && e.fluid.as_deref() != Some(fluid) && e.dir == d.opposite())
                        || e.kind == Kind::Machine
                })
        })
    }
    fn head_ok(&self, h: Tile, fluid: &str) -> bool {
        !self.fluid_heads.contains_key(&h)
            && Dir::ALL.iter().all(|&d| self.fluid_heads.get(&(h + d)).is_none_or(|f| f == fluid))
    }
    /// Where fluid link [item]'s corridor pipe starts from [t] going [out] (its port behind): [t] itself, else the
    /// tile after a pipe-to-ground pair (placed here) that clears what [t] would join; None if no pair fits.
    fn dive(&mut self, item: &str, net: Option<i32>, t: Tile, out: Dir) -> Option<Tile> {
        let port = t + out.opposite();
        if !self.foreign(t, item, port) && self.head_ok(t, item) {
            self.fluid_heads.insert(t, item.to_string());
            return Some(t);
        }
        for j in 1..=PIPE_TO_GROUND_GAP + 1 {
            let exit = t.step(out, j);
            let next = exit + out;
            let blocked = (0..=j).any(|i| {
                let u = t.step(out, i);
                !self.free(u) || self.no_tunnel.contains(&u) || self.fluid_heads.contains_key(&u)
            });
            if blocked || !self.free(next) || self.foreign(next, item, exit) || !self.head_ok(next, item) {
                continue;
            }
            for (p, open) in [(t, out.opposite()), (exit, out)] {
                let mut e = PlacedEntity::new(PIPE_TO_GROUND, Kind::PipeUg, p.x, p.y, open);
                e.fluid = Some(item.to_string());
                e.net = net;
                self.push(e);
            }
            for i in 0..=j {
                self.no_tunnel.insert(t.step(out, i));
            }
            self.fluid_heads.insert(next, item.to_string());
            return Some(next);
        }
        None
    }
}

/// The ports, terminals and nets of the corridors' own plan, as the stitch builds them.
struct StitchNets<'l> {
    ports: Vec<Port>,
    terminals: Vec<Terminal>,
    nets: Vec<Net>,
    edge_ports: HashSet<i32>,
    links_of_net: HashMap<i32, Vec<&'l Link>>,
}

impl<'l> StitchNets<'l> {
    fn port(&mut self, l: &Link, specs: Vec<ConfigSource>, output: bool) -> i32 {
        let id = self.ports.len() as i32;
        let mut p = Port::new(id, l.item.clone(), specs);
        p.fluid = l.fluid;
        p.output = output;
        p.single = true;
        self.ports.push(p);
        id
    }
    fn fixed_port(&mut self, l: &Link, tile: Tile, dir: Dir, output: bool) -> i32 {
        let mut s = ConfigSource::new(l.item.clone());
        s.x = Some(tile.x);
        s.y = Some(tile.y);
        s.dir = Some(dir.name().to_string());
        self.port(l, vec![s], output)
    }
    fn terminal(&mut self, role: Role, l: &Link, rate: f64, port: i32) -> i32 {
        let id = self.terminals.len() as i32;
        self.terminals.push(Terminal {
            id,
            role,
            item: l.item.clone(),
            rate,
            k: 1,
            machine: None,
            port: Some(port),
            fluid: l.fluid,
        });
        id
    }
    fn net(&mut self, links: Vec<&'l Link>, item: &str, flow: f64, terminals: Vec<i32>, fluid: bool) {
        let id = self.nets.len() as i32;
        self.links_of_net.insert(id, links);
        self.nets.push(Net { id, item: item.to_string(), flow, terminals, belt_count: 1, lane_pair: None, fluid });
    }
}

/// A plan of [ports], [terminals] and [nets] only (the corridors'), on [belt_tier].
fn corridor_plan(ports: Vec<Port>, terminals: Vec<Terminal>, nets: Vec<Net>, belt_tier: &str) -> ProductionPlan {
    ProductionPlan {
        machines: vec![],
        ports,
        terminals,
        nets,
        raw_rates: Default::default(),
        fluid_rates: Default::default(),
        recipe_rates: Default::default(),
        belt_tier: belt_tier.to_string(),
        warnings: vec![],
        outputs: Default::default(),
        belt_stack: 1,
        mixed: Default::default(),
        sushi: Default::default(),
        sushi_items: vec![],
        utilization: Default::default(),
        headroom: 1.0,
        launched: Default::default(),
        seeds: vec![],
        seed_carriers: vec![],
        margin: 0.0,
        rings: vec![],
    }
}

/// Places the finished blocks as [arr] says and routes the belts and pipes between them: a belt per link between two
/// blocks or between a block and the factory edge, and one pipe tree per fluid traded between blocks.
#[allow(clippy::too_many_arguments)]
pub fn stitch_route(
    config: &RunConfiguration,
    tuning: &Tuning,
    plan: &ProductionPlan,
    split: &Split,
    bps: &[BlockPlan],
    shapes: &[Vec<BlockShape>],
    arr: &Arrangement,
    opts: &StitchOptions,
) -> StitchAttempt {
    let k = bps.len();
    let results: Vec<&Arc<TrialResult>> = (0..k).map(|b| &shapes[b][arr.shape[b]].layout).collect();
    // A port's side in the factory: its side as searched, turned with the block.
    let side = |d: Option<Dir>, b: usize| d.map(|d| turned(d, arr.rot[b]));
    let (w, h) = (arr.w, arr.h);
    let ox: Vec<i32> = arr.boxes.iter().take(k).map(|r| r.x).collect();
    let oy: Vec<i32> = arr.boxes.iter().take(k).map(|r| r.y).collect();
    // Entities carry the full plan's net of their item (blocks number their nets on their own), so a corridor belt
    // handing over to a block's belt counts as the same net.
    let mut net_of_item: HashMap<&str, i32> = HashMap::new();
    for n in &plan.nets {
        net_of_item.insert(n.item.as_str(), n.id);
    }
    let global = |e: &PlacedEntity, local: &ProductionPlan| -> Option<i32> {
        let n = e.net?;
        let item = local.nets.get(usize::try_from(n).ok()?)?.item.as_str();
        net_of_item.get(item).copied()
    };
    let mut board = Board {
        w,
        h,
        entities: vec![],
        by_tile: HashMap::new(),
        block_tiles: HashSet::new(),
        no_tunnel: HashSet::new(),
        fluid_heads: HashMap::new(),
        notes: HashMap::new(),
    };
    let mut machines: Vec<PlacedMachine> = vec![];
    for b in 0..k {
        let lay = results[b].layout.as_ref().expect("a block layout");
        for e in lay.entities.iter().filter(|e| e.kind != Kind::Pole) {
            let mut c = e.clone();
            c.x += ox[b];
            c.y += oy[b];
            c.net = global(e, &bps[b].plan);
            board.push(c);
        }
        for pm in &results[b].placement.as_ref().expect("a block placement").machines {
            let mut m = *pm;
            m.id = bps[b].global_ids[pm.id as usize] as i32;
            m.x += ox[b];
            m.y += oy[b];
            machines.push(m);
        }
    }

    // Link ends: the tile just outside a block's port (and the way a belt points there). Ports that leave the factory
    // straight out must lie on its ring, on the side the job allows.
    // (By link id.)
    let mut starts: BTreeMap<i32, (Tile, Dir)> = BTreeMap::new();
    let mut ends: BTreeMap<i32, (Tile, Dir)> = BTreeMap::new();
    // Groups of links leaving by one shared output port.
    let mut shared_starts: Vec<Vec<usize>> = vec![];
    // Edge links whose port did not end up on its edge: they run through the corridors to it.
    let mut detoured: HashSet<usize> = HashSet::new();
    // Links whose port, as the block lies, already faces out of the factory on a side the job allows: they leave or
    // enter there, not through the corridors (a block a routed link was meant for that the floorplan put on the edge,
    // or a merged block).
    let mut direct: HashSet<usize> = HashSet::new();
    let mut sources: Vec<SourceSpec> = vec![];
    let mut outputs: Vec<OutputSpec> = vec![];
    // (On the ring, or on the box's own edge row: fluid ports start with a pipe-to-ground there.)
    let outside_on_side = |t: Tile, side: Option<Dir>| match side {
        Some(Dir::N) => t.y <= 0,
        Some(Dir::S) => t.y >= h - 1,
        Some(Dir::W) => t.x <= 0,
        Some(Dir::E) => t.x >= w - 1,
        None => false,
    };
    let in_bounds = |t: Tile| t.x >= 0 && t.x < w && t.y >= 0 && t.y < h;
    // Whether the job lets [item] enter ([output] false) or leave on factory side [d].
    let edge_allowed = |item: &str, output: bool, d: Dir| -> bool {
        let name = match d {
            Dir::N => "north",
            Dir::S => "south",
            Dir::W => "west",
            Dir::E => "east",
        };
        let Some(p) = plan.ports.iter().find(|p| p.item == item && p.output == output) else { return true };
        p.specs.iter().any(|s| match s.edge.as_deref() {
            None | Some("any") => true,
            Some(e) => e == name,
        })
    };
    for b in 0..k {
        let r = results[b];
        for o in &r.outputs {
            let Some(group) = usize::try_from(o.port).ok().and_then(|p| bps[b].links_of_port.get(&p)) else { continue };
            let l = &split.links[group[0]];
            let t = Tile::new(o.tile.x + ox[b], o.tile.y + oy[b]);
            // A local sink, a void or a robot link's sending end: its end was built with the block (port ends).
            if l.local || l.bot {
                if !o.local {
                    return StitchAttempt::failed(
                        vec![t],
                        format!("block {}'s {} port has no end (a layout from before ends belonged to blocks)", b + 1, l.item),
                    );
                }
                let mut c = o.clone();
                c.tile = t;
                c.port = -1;
                c.sink = o.sink.map(|s| Tile::new(s.x + ox[b], s.y + oy[b]));
                outputs.push(c);
                continue;
            }
            if !l.through_corridor() {
                if outside_on_side(t, side(l.from_side, b)) {
                    outputs.push(OutputSpec { tile: t, port: -1, ..o.clone() });
                    continue;
                }
                // Not on its edge (a block that must touch two opposite edges is narrower than the factory, so it slid
                // off one): its belt runs through the corridors to that edge instead.
                if o.fluid {
                    return StitchAttempt::failed(vec![t], format!("block {}'s {} output is not on the factory's edge", b + 1, l.item));
                }
                detoured.insert(l.id);
            }
            // A pipe port joins on the side the block was searched with it (a corner tile alone does not say which).
            let d = if o.fluid {
                side(l.from_side, b).expect("a fluid port's side")
            } else {
                match board.at(t) {
                    Some(e) => e.dir,
                    None => return StitchAttempt::failed(vec![t], "no belt at a port"),
                }
            };
            // A link to the factory's edge whose port already faces out of the factory on a side the job allows: it
            // leaves there (its corridor would start outside the factory).
            if group.len() == 1 && l.to == EDGE && !l.hub() && !in_bounds(t + d) && edge_allowed(&l.item, true, d) {
                outputs.push(OutputSpec { tile: t, port: -1, ..o.clone() });
                direct.insert(l.id);
                continue;
            }
            // Links sharing the port all start there (one belt, branching in the corridors).
            for &id in group {
                starts.insert(id as i32, (t + d, d));
            }
            if group.len() > 1 {
                shared_starts.push(group.clone());
            }
        }
        for s in &r.sources {
            let Some(&lid) = usize::try_from(s.port).ok().and_then(|p| bps[b].link_of_port.get(&p)) else { continue };
            let l = &split.links[lid];
            let t = Tile::new(s.tile.x + ox[b], s.tile.y + oy[b]);
            // A robot link's receiving end: its requester was built with the block. It stays a source (requester), so
            // validation counts what robots bring as its supply; the test harness and ports.json leave it out.
            if l.bot {
                if !s.requester {
                    return StitchAttempt::failed(
                        vec![t],
                        format!("block {}'s {} port has no requester (a layout from before ends belonged to blocks)", b + 1, l.item),
                    );
                }
                sources.push(SourceSpec { tile: t, port: -1, ..s.clone() });
                continue;
            }
            if !l.through_corridor() {
                if outside_on_side(t, side(l.to_side, b)) {
                    sources.push(SourceSpec { tile: t, port: -1, ..s.clone() });
                    continue;
                }
                if s.fluid {
                    return StitchAttempt::failed(vec![t], format!("block {}'s {} input is not on the factory's edge", b + 1, l.item));
                }
                detoured.insert(l.id);
            }
            let out = side(l.to_side, b).unwrap_or_else(|| side_of(s.tile, r.w, r.h));
            if l.from == EDGE && !l.hub() && !in_bounds(t + out) && edge_allowed(&l.item, false, out) {
                sources.push(SourceSpec { tile: t, port: -1, ..s.clone() });
                direct.insert(l.id);
                continue;
            }
            ends.insert(l.id as i32, (t + out, out.opposite()));
        }
    }
    let corridor_links: Vec<&Link> = split
        .links
        .iter()
        .filter(|l| (l.through_corridor() || detoured.contains(&l.id)) && !l.local && !l.bot && !direct.contains(&l.id))
        .collect();
    let has = |m: &BTreeMap<i32, (Tile, Dir)>, id: usize| m.contains_key(&(id as i32));
    let missing: Vec<&&Link> = corridor_links
        .iter()
        .filter(|l| (l.from >= 0 && !has(&starts, l.id)) || (l.to >= 0 && !has(&ends, l.id)))
        .collect();
    if !missing.is_empty() {
        let what: Vec<String> = missing
            .iter()
            .take(3)
            .map(|l| {
                let b = if l.from >= 0 && !has(&starts, l.id) { l.from } else { l.to };
                format!(
                    "block {}'s {} {} (link {}, its layout: {})",
                    b + 1,
                    l.item,
                    if b == l.from { "output" } else { "input" },
                    l.id,
                    results[b as usize].notes.first().map(String::as_str).unwrap_or("searched")
                )
            })
            .collect();
        return StitchAttempt::failed(vec![], format!("a block port is missing: {}", what.join(", ")));
    }

    // A pipe link whose first tile outside its port touches another fluid's pipe (ports of two fluids side by side) or
    // a machine starts with a pipe-to-ground pair out of the port instead: it joins only through its open sides.
    for b in 0..k {
        for y in oy[b]..oy[b] + results[b].h {
            for x in ox[b]..ox[b] + results[b].w {
                board.block_tiles.insert(Tile::new(x, y));
            }
        }
    }
    for r in &arr.reserved {
        board.block_tiles.extend(r.iter_tiles());
    }
    // Nothing tunnels under a block, nor under an underground belt or pipe-to-ground of one outside its box (a ring
    // port): ours would pair with it.
    board.no_tunnel = board.block_tiles.clone();
    let ug_tiles: Vec<Tile> = board
        .entities
        .iter()
        .filter(|e| matches!(e.kind, Kind::PipeUg | Kind::UgIn | Kind::UgOut))
        .flat_map(|e| e.rect().tiles())
        .collect();
    board.no_tunnel.extend(ug_tiles);
    // A corridor belt or pipe starts and ends inside the factory: a port side squeezed to its ring alone on the
    // factory's border leaves no tile for it.
    let off: Vec<(i32, Tile, &str)> = starts
        .iter()
        .map(|(&id, &(t, _))| (id, t, "from"))
        .chain(ends.iter().map(|(&id, &(t, _))| (id, t, "to")))
        .filter(|(_, t, _)| !in_bounds(*t))
        .collect();
    if !off.is_empty() {
        let what: Vec<String> = off
            .iter()
            .take(3)
            .map(|&(id, _, end)| {
                let l = &split.links[id as usize];
                let b = if end == "from" { l.from } else { l.to };
                let at = if b >= 0 {
                    let bu = b as usize;
                    format!(
                        " block {} at ({},{}) {}x{} turn {}, side {}",
                        b + 1,
                        ox[bu],
                        oy[bu],
                        results[bu].w,
                        results[bu].h,
                        arr.rot[bu],
                        l.side(b).map(|d| d.name()).unwrap_or("null")
                    )
                } else {
                    String::new()
                };
                let to = if l.to == EDGE {
                    "edge".to_string()
                } else if l.hub() {
                    "hub".to_string()
                } else {
                    (l.to + 1).to_string()
                };
                let how = if l.routed {
                    "routed"
                } else if l.inner() {
                    "inner"
                } else {
                    "direct"
                };
                format!("{} {}->{} ({} end; {};{})", l.item, l.from + 1, to, end, how, at)
            })
            .collect();
        return StitchAttempt::failed(
            off.iter().map(|o| o.1).collect(),
            format!("{} link end(s) outside the factory: {}", off.len(), what.join(", ")),
        );
    }
    for l in corridor_links.iter().filter(|l| l.fluid) {
        let net = net_of_item.get(l.item.as_str()).copied();
        if let Some(&(t, d)) = starts.get(&(l.id as i32)) {
            match board.dive(&l.item, net, t, d) {
                Some(n) => {
                    starts.insert(l.id as i32, (n, d));
                }
                None => return StitchAttempt::failed(vec![t], format!("{} cannot leave its port", l.item)),
            }
        }
        if let Some(&(t, d)) = ends.get(&(l.id as i32)) {
            match board.dive(&l.item, net, t, d.opposite()) {
                Some(n) => {
                    ends.insert(l.id as i32, (n, d));
                }
                None => return StitchAttempt::failed(vec![t], format!("{} cannot reach its port", l.item)),
            }
        }
    }
    // A shared output port: splitters near it give each of its links a belt of its own (two or three), reached by a
    // short belt from the port (the nearest spot with room, found by a small search).
    let shared_ids: HashSet<i32> = shared_starts.iter().flatten().map(|&i| i as i32).collect();
    let other_ends: HashSet<Tile> = starts
        .iter()
        .filter(|(k, _)| !shared_ids.contains(k))
        .map(|(_, v)| v.0)
        .chain(ends.values().map(|v| v.0))
        .collect();
    // Tiles another group needs: the first tile outside each shared port, and what was handed out so far.
    let mut claimed: HashSet<Tile> = shared_starts.iter().map(|g| starts.get(&(g[0] as i32)).unwrap().0).collect();
    let tier = game().belt_tier(&config.belt_tier).clone();
    for g in &shared_starts {
        let (s0, d0) = *starts.get(&(g[0] as i32)).unwrap();
        let item = split.links[g[0]].item.clone();
        let net = net_of_item.get(item.as_str()).copied();
        let found = shared_tree(&board, &claimed, &other_ends, g.len(), s0, d0, &tier.splitter, net);
        let Some((path, es, ts)) = found else {
            return StitchAttempt::failed(vec![s0], format!("no room for the splitters of a shared {} output", item));
        };
        // The belts on the way: each heads to the next tile (the last into the splitter).
        let links = g.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ");
        for i in 0..path.len() - 1 {
            let t = path[i].0;
            let mut e = PlacedEntity::new(&tier.belt, Kind::Belt, t.x, t.y, path[i + 1].1);
            e.net = net;
            board.push(e);
            claimed.insert(t);
            board.note(t, format!("belt to the splitters of a shared {} output (links {})", item, links));
        }
        for e in es {
            claimed.extend(e.rect().iter_tiles());
            board.push(e);
        }
        let end_h = path.last().unwrap().1;
        for (i, &id) in g.iter().enumerate() {
            starts.insert(id as i32, (ts[i], end_h));
        }
        claimed.extend(ts);
    }

    // The belts and pipes through the corridors.
    let mut sn = StitchNets {
        ports: vec![],
        terminals: vec![],
        nets: vec![],
        edge_ports: HashSet::new(),
        links_of_net: HashMap::new(),
    };
    let edge_specs = |item: &str, output: bool| -> Vec<ConfigSource> {
        // Leftovers (a mixed belt) that cannot leave their block straight out leave at whichever edge is nearest.
        if output && plan.mixed.values().any(|v| v == item) {
            let mut s = ConfigSource::new(item);
            s.edge = Some("any".to_string());
            return vec![s];
        }
        let specs = &plan.ports.iter().find(|p| p.item == item && p.output == output).expect("a port of the plan").specs;
        if !config.test_mode {
            return specs.clone();
        }
        // Test mode: every fifth tile of the edge only, so each port's harness (a feeder with inserters and chests on
        // both sides) has room next to its neighbours.
        port_candidates(specs, w, h, true)
            .into_iter()
            .filter(|(t, d)| (if matches!(d, Some(Dir::N) | Some(Dir::S)) { t.x } else { t.y }) % 5 == 2)
            .map(|(t, d)| {
                let mut s = ConfigSource::new(item);
                s.x = Some(t.x);
                s.y = Some(t.y);
                s.dir = d.map(|d| d.name().to_string());
                s
            })
            .collect()
    };
    let edge_port = |sn: &mut StitchNets, l: &Link, output: bool| -> i32 {
        let id = sn.port(l, edge_specs(&l.item, output), output);
        sn.edge_ports.insert(id);
        id
    };
    // Lane pairs the consuming block took on one belt: next to the supplier the two items' belts side-load onto a
    // junction belt from either side (a belt fed from both sides and not from behind stays straight and takes one item
    // per lane), and one belt runs on from there.
    let mut paired: HashSet<usize> = HashSet::new();
    let mut junction_keep_free: HashSet<Tile> = HashSet::new();
    let mut lane_of: HashMap<usize, i32> = HashMap::new();
    for b in 0..k {
        for s in &results[b].sources {
            if let Some(&lid) = usize::try_from(s.port).ok().and_then(|p| bps[b].link_of_port.get(&p)) {
                if s.lane >= 0 {
                    lane_of.insert(lid, s.lane);
                }
            }
        }
    }
    let mut end_tiles: HashSet<Tile> = starts.values().chain(ends.values()).map(|v| v.0).collect();
    let start_of = |starts: &BTreeMap<i32, (Tile, Dir)>, id: usize| *starts.get(&(id as i32)).expect("a link start");
    let belt_name = tier.belt.clone();
    for &l in &corridor_links {
        let Some(pair) = l.pair else { continue };
        if pair <= l.id || !l.inner() {
            continue;
        }
        let m = &split.links[pair];
        let end_l = ends.get(&(l.id as i32)).map(|v| v.0);
        if end_l.is_none() || end_l != ends.get(&(m.id as i32)).map(|v| v.0) || !lane_of.contains_key(&l.id) || !lane_of.contains_key(&m.id) {
            continue;
        }
        let (left, right) = if lane_of[&l.id] == 0 { (l, m) } else { (m, l) };
        let (sl, dl) = start_of(&starts, left.id);
        let (sr, dr) = start_of(&starts, right.id);
        let (end, end_h) = *ends.get(&(l.id as i32)).unwrap();
        if opts.at_consumer.contains(&l.id) {
            // The fallback: the junction belt is the tile in front of the consumer's port, fed from both sides; where
            // that has no room (a neighbouring port's end beside it), up to 4 tiles further out, with a straight belt on
            // to the port.
            let hd = end_h;
            let kk = (0..=4).find(|&kk| {
                let j = end.step(hd.opposite(), kk);
                (1..=kk).all(|i| {
                    let u = end.step(hd.opposite(), i);
                    board.free(u) && !end_tiles.contains(&u)
                }) && [j + hd.ccw(), j + hd.cw()].iter().all(|u| board.free(*u) && !end_tiles.contains(u))
                    && !board.by_tile.contains_key(&(j + hd.opposite()))
            });
            let Some(kk) = kk else {
                let mut a = StitchAttempt::failed(
                    vec![end],
                    format!("no room for the junction of {} and {} at the consumer", left.item, right.item),
                );
                a.bad_pairs.insert(l.id);
                return a;
            };
            let jt = end.step(hd.opposite(), kk);
            board.note(
                jt,
                format!(
                    "junction at the consumer of {} (from its {} side) and {}, heading {}",
                    link_name(left),
                    hd.ccw(),
                    link_name(right),
                    hd
                ),
            );
            for i in 0..=kk {
                let t = end.step(hd.opposite(), i);
                board.push(PlacedEntity::new(&belt_name, Kind::Belt, t.x, t.y, hd));
            }
            junction_keep_free.insert(jt + hd.opposite());
            end_tiles.insert(jt + hd.ccw());
            end_tiles.insert(jt + hd.cw());
            let pl = sn.fixed_port(left, jt + hd.ccw(), hd.cw(), true);
            let pr = sn.fixed_port(right, jt + hd.cw(), hd.ccw(), true);
            for (lk, p_end) in [(left, pl), (right, pr)] {
                let (st, sd) = start_of(&starts, lk.id);
                let p1 = sn.fixed_port(lk, st, sd.opposite(), false);
                let t1 = sn.terminal(Role::Source, lk, lk.rate, p1);
                let t2 = sn.terminal(Role::Output, lk, lk.rate, p_end);
                sn.net(vec![lk], &lk.item, lk.rate, vec![t1, t2], false);
            }
            paired.insert(left.id);
            paired.insert(right.id);
            continue;
        }
        let mid = Tile::new((sl.x + sr.x) / 2, (sl.y + sr.y) / 2);
        // Junction tiles keep a tile's distance from every link end, so the belts into and out of it have room.
        let ok = |t: Tile| {
            board.free(t)
                && !end_tiles.contains(&t)
                && !junction_keep_free.contains(&t)
                && Dir::ALL.iter().all(|&d| !end_tiles.contains(&(t + d)))
        };
        let mut cands: Vec<(f64, (Tile, Dir))> = vec![];
        for dy in -14..=14 {
            for dx in -14..=14 {
                for hd in Dir::ALL {
                    let j = Tile::new(mid.x + dx, mid.y + dy);
                    if j.manhattan(sl) < 3 || j.manhattan(sr) < 3 {
                        continue;
                    }
                    let behind = j + hd.opposite();
                    if !ok(j)
                        || !ok(j + hd.ccw())
                        || !ok(j + hd.cw())
                        || !ok(j + hd)
                        || board.by_tile.contains_key(&behind)
                        || end_tiles.contains(&behind)
                    {
                        continue;
                    }
                    // Room to turn: the corners around the junction are free too.
                    if [-1, 1].iter().any(|&a| [-1, 1].iter().any(|&c| !board.free(Tile::new(j.x + a, j.y + c)))) {
                        continue;
                    }
                    // Each item best comes from its own side, so neither belt crosses the shared one; facing the
                    // consumer matters most (an item from the wrong side only has to cross the shared belt, which an
                    // underground does).
                    let lv = hd.ccw();
                    let side_l = (sl.x - j.x) * lv.dx() + (sl.y - j.y) * lv.dy();
                    let side_r = (sr.x - j.x) * lv.dx() + (sr.y - j.y) * lv.dy();
                    let toward = (end.x - j.x) * hd.dx() + (end.y - j.y) * hd.dy();
                    let cost = j.manhattan(mid) as f64
                        + 0.2 * j.manhattan(end) as f64
                        + (if side_l > 0 { 0 } else { 3 }) as f64
                        + (if side_r < 0 { 0 } else { 3 }) as f64
                        + (if toward > 0 { 0 } else { 12 }) as f64;
                    cands.push((cost, (j, hd)));
                }
            }
        }
        // Can a belt get from [from] to [to] over free tiles, avoiding [avoid]? (Directions aside: a quick check.)
        let reaches = |from: Tile, to: Tile, avoid: &HashSet<Tile>| -> bool {
            if from == to {
                return true;
            }
            let mut seen: HashSet<Tile> = HashSet::from([from]);
            let mut q: VecDeque<Tile> = VecDeque::from([from]);
            while let Some(c) = q.pop_front() {
                for d in Dir::ALL {
                    let n = c + d;
                    if n == to {
                        return true;
                    }
                    if seen.contains(&n)
                        || n.manhattan(from) > 60
                        || !board.free(n)
                        || avoid.contains(&n)
                        || end_tiles.contains(&n)
                        || junction_keep_free.contains(&n)
                    {
                        continue;
                    }
                    seen.insert(n);
                    q.push_back(n);
                }
            }
            false
        };
        cands.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best: Option<(Tile, Dir)> = None;
        for &(_, (j, hd)) in cands.iter().take(40) {
            let mine: HashSet<Tile> = HashSet::from([j, j + hd.opposite(), j + hd.ccw(), j + hd.cw(), j + hd]);
            // Each item reaches the tile it arrives from (beyond its side of the junction), the shared belt the
            // consumer. (A link's first belt runs straight on out of its port, so the search starts past it.)
            let mut mine_l = mine.clone();
            mine_l.insert(sl);
            let mut mine_r = mine.clone();
            mine_r.insert(sr);
            if reaches(sl + dl, j + hd.ccw() + hd.ccw(), &mine_l)
                && reaches(sr + dr, j + hd.cw() + hd.cw(), &mine_r)
                && reaches(j + hd + hd, end, &mine)
            {
                best = Some((j, hd));
                break;
            }
        }
        let Some((j, hd)) = best else {
            let mut a = StitchAttempt::failed(vec![sl, sr], format!("no room for the junction of {} and {}", left.item, right.item));
            a.bad_pairs.insert(l.id);
            return a;
        };
        // No net: the junction belongs to both items (the validator's shape check is for belts of one item each).
        board.push(PlacedEntity::new(&belt_name, Kind::Belt, j.x, j.y, hd));
        board.note(
            j,
            format!("junction of {} (from its {} side) and {}, heading {}", link_name(left), hd.ccw(), link_name(right), hd),
        );
        junction_keep_free.insert(j);
        junction_keep_free.insert(j + hd.opposite());
        end_tiles.insert(j + hd.ccw());
        end_tiles.insert(j + hd.cw());
        end_tiles.insert(j + hd);
        // The two items to the junction's sides, heading into it; the shared belt from the tile after it.
        let pl = sn.fixed_port(left, j + hd.ccw(), hd.cw(), true);
        let pr = sn.fixed_port(right, j + hd.cw(), hd.ccw(), true);
        for (lk, p_end) in [(left, pl), (right, pr)] {
            let (st, sd) = start_of(&starts, lk.id);
            let p1 = sn.fixed_port(lk, st, sd.opposite(), false);
            let t1 = sn.terminal(Role::Source, lk, lk.rate, p1);
            let t2 = sn.terminal(Role::Output, lk, lk.rate, p_end);
            sn.net(vec![lk], &lk.item, lk.rate, vec![t1, t2], false);
        }
        let rate = left.rate + right.rate;
        let ps = sn.fixed_port(left, j + hd, hd.opposite(), false);
        let (en, ed) = *ends.get(&(left.id as i32)).expect("a link end");
        let pe = sn.fixed_port(left, en, ed, true);
        let t1 = sn.terminal(Role::Source, left, rate, ps);
        let t2 = sn.terminal(Role::Output, left, rate, pe);
        sn.net(vec![left, right], &left.item, rate, vec![t1, t2], false);
        paired.insert(left.id);
        paired.insert(right.id);
    }
    for &l in corridor_links.iter().filter(|l| !l.hub() && !paired.contains(&l.id)) {
        let p1 = if l.from < 0 {
            edge_port(&mut sn, l, false)
        } else {
            let (s, sd) = start_of(&starts, l.id);
            sn.fixed_port(l, s, sd.opposite(), false)
        };
        let p2 = if l.to < 0 {
            edge_port(&mut sn, l, true)
        } else {
            let (e, ed) = *ends.get(&(l.id as i32)).expect("a link end");
            sn.fixed_port(l, e, ed, true)
        };
        let t1 = sn.terminal(Role::Source, l, l.rate, p1);
        let t2 = sn.terminal(Role::Output, l, l.rate, p2);
        sn.net(vec![l], &l.item, l.rate, vec![t1, t2], l.fluid);
    }
    // A fluid's tree: rooted at the edge's supply if there is one, else at a block that gives the fluid.
    let mut trees: IndexMap<&str, Vec<&Link>> = IndexMap::new();
    for &l in corridor_links.iter().filter(|l| l.hub()) {
        trees.entry(l.item.as_str()).or_default().push(l);
    }
    for (_, ls) in trees {
        let rank = |l: &Link| {
            if l.from == EDGE {
                0
            } else if l.from >= 0 {
                1
            } else if l.to >= 0 {
                2
            } else {
                3
            }
        };
        let mut ordered = ls.clone();
        ordered.sort_by_key(|l| rank(l));
        let ts: Vec<i32> = ordered
            .iter()
            .map(|&l| {
                if l.from == EDGE {
                    let p = edge_port(&mut sn, l, false);
                    sn.terminal(Role::Source, l, l.rate, p)
                } else if l.to == EDGE {
                    let p = edge_port(&mut sn, l, true);
                    sn.terminal(Role::Output, l, l.rate, p)
                } else if l.from >= 0 {
                    let (s, sd) = start_of(&starts, l.id);
                    let p = sn.fixed_port(l, s, sd.opposite(), false);
                    sn.terminal(Role::Source, l, l.rate, p)
                } else {
                    let (e, ed) = *ends.get(&(l.id as i32)).expect("a link end");
                    let p = sn.fixed_port(l, e, ed, true);
                    sn.terminal(Role::Output, l, l.rate, p)
                }
            })
            .collect();
        let flow = ordered.iter().filter(|l| l.to != HUB).fold(0.0, |a, l| a + l.rate);
        let item = ls[0].item.clone();
        sn.net(ordered, &item, flow, ts, true);
    }
    let StitchNets { ports, terminals, nets, edge_ports, links_of_net } = sn;
    let stitch_plan = corridor_plan(ports, terminals, nets, &plan.belt_tier);
    // Tiles a block belt points into from inside (chain ends at the block edge) must not get a corridor belt, nor tiles
    // a block's inserter reaches out to.
    let start_tiles: HashSet<Tile> = starts.values().map(|v| v.0).collect();
    let entities = &board.entities;
    let block_tiles = &board.block_tiles;
    let pointed_at: Vec<Tile> = entities
        .iter()
        .filter(|e| e.kind.belt_family())
        .filter_map(|e| e.output_tile())
        .chain(
            entities
                .iter()
                .filter(|e| e.kind == Kind::Splitter)
                .flat_map(|sp| sp.rect().tiles().into_iter().map(move |t| t + sp.dir)),
        )
        .filter(|t| !block_tiles.contains(t) && !start_tiles.contains(t) && !end_tiles.contains(t))
        .collect();
    let reached: Vec<Tile> = entities
        .iter()
        .filter(|e| e.kind == Kind::Inserter)
        .flat_map(|e| [e.pickup_tile(), e.drop_tile()])
        .filter(|t| !block_tiles.contains(t))
        .collect();
    // The block port each link end points at (out of a block's box when the port moved onto its ring): no other
    // corridor belt may run over it, or the link's last belt feeds that one from the side (Py chemical science: lime's
    // last belt pointed into a zinc-plate belt routed over lime's port, SHAPE_CHANGED and a mixed lane).
    let end_tiles_all: HashSet<Tile> = starts.values().chain(ends.values()).map(|v| v.0).collect();
    let port_targets: Vec<Tile> = ends
        .values()
        .map(|&(e, ed)| e + ed)
        .chain(starts.values().map(|&(s, sd)| s + sd.opposite()))
        .filter(|t| !block_tiles.contains(t) && !end_tiles_all.contains(t))
        .collect();
    // Beside a block's belt (on its edge or ring): a corridor belt there pointing into it would feed it from the back
    // or a side and change its shape (Py science 2: one SHAPE_CHANGED kept a routed 641 x 737 factory out). A cost on
    // belts only: pipes go there freely (as obstacles, they walled a water port in and water never routed).
    let beside_belts: Vec<Tile> = entities
        .iter()
        .filter(|e| e.kind == Kind::Belt)
        .flat_map(|b| Dir::ALL.map(|d| b.tile() + d))
        .filter(|t| {
            !block_tiles.contains(t) && !start_tiles.contains(t) && !end_tiles.contains(t) && !board.by_tile.contains_key(t)
        })
        .collect();
    // (Heat stays on, so corridor belts keep a side free for a heat pipe, but the blocks' lattice is theirs alone.)
    let mut stitch_config = config.clone();
    stitch_config.blocks = None;
    stitch_config.lane_sharing = false;
    stitch_config.heat.lattice = None;
    // Everything the blocks put outside their boxes (ring ports) is in the way too.
    let entity_tiles: Vec<Tile> = entities.iter().flat_map(|e| e.rect().tiles()).collect();
    // A corridor pipe beside a block's pipe or machine would join it: keep those tiles free, except where a link ends.
    // A pipe-to-ground joins on its open side only: walling all four of its sides walled in the next port's link end
    // when a port beside it dived (Py science 2: always exactly one gasoline or water end no pipe could reach).
    let beside_pipes: IndexSet<Tile> = if corridor_links.iter().all(|l| !l.fluid) {
        IndexSet::new()
    } else {
        entities
            .iter()
            .filter(|e| e.kind == Kind::Pipe || e.kind == Kind::Machine)
            .flat_map(|e| e.rect().tiles())
            .flat_map(|t| Dir::ALL.map(|d| t + d))
            .chain(entities.iter().filter(|e| e.kind == Kind::PipeUg).map(|e| e.tile() + e.dir))
            .filter(|t| !block_tiles.contains(t) && !end_tiles_all.contains(t))
            .collect()
    };
    let mut notes: Vec<(Tile, String)> = vec![];
    for l in &corridor_links {
        if let Some(&(t, d)) = starts.get(&(l.id as i32)) {
            notes.push((t, format!("start of {}, out of its port heading {}", link_name(l), d)));
        }
        if let Some(&(t, d)) = ends.get(&(l.id as i32)) {
            notes.push((t, format!("end of {}, into its port heading {}", link_name(l), d)));
        }
    }
    // A machine at a block's edge may put what it makes onto a corridor tile (Py's wood processing units): none there.
    let g = game();
    let result_tiles: Vec<Tile> = entities
        .iter()
        .filter(|e| e.kind == Kind::Machine)
        .filter_map(|e| g.result_tile(&e.name, e.w, e.h, e.x, e.y, e.dir.ordinal() as i32, e.mirror))
        .collect();
    let obstacles: IndexSet<Tile> = block_tiles
        .iter()
        .copied()
        .chain(entity_tiles)
        .chain(pointed_at)
        .chain(reached)
        .chain(junction_keep_free.iter().copied())
        .chain(port_targets)
        .chain(result_tiles)
        .collect();
    let placement = Placement { w, h, machines: vec![] };
    let mut problem = RouteProblem::new(&stitch_plan, &stitch_config, &tuning.route, &placement);
    problem.obstacles = obstacles.into_iter().collect();
    problem.no_tunnel = board.no_tunnel.iter().copied().collect();
    // Beside a block's pipes and machines only pipes are kept out: as obstacles for belts too they walled in belt ports
    // beside a void's sinkhole (Py production science: the same six links unrouted on every floorplan, with either
    // router: an inserter on one side of the port's first tile, the sinkhole's neighbours on the others).
    problem.pipe_obstacles = beside_pipes.into_iter().collect();
    problem.belt_bias = beside_belts.into_iter().map(|t| (t, 40.0)).collect();
    if !opts.guides.is_empty() {
        for (&n, ls) in &links_of_net {
            let mut cells: IndexSet<Tile> = IndexSet::new();
            for l in ls {
                if let Some(gs) = opts.guides.get(&(l.id as i32)) {
                    cells.extend(gs.iter().copied());
                }
            }
            if !cells.is_empty() {
                problem.net_guides.insert(n, cells.into_iter().collect());
            }
        }
    }
    // (A heavier heuristic, 1.8 times, made each search cheaper but negotiation stopped converging: searches no longer
    // went round congestion, and Py production science's pass after the groups ended with 431 conflicts instead of 3.
    // heuristic_scale stays 1.)
    // 6 minutes, then on only while it converges, 30 at most: a big factory's corridors otherwise rip up and reroute
    // for hours (Py science 2), but a bigger one needs more than 6 minutes' worth of iterations. (Negotiation 25
    // minutes at most, so the endgame has up to 8 for the last few conflicts.)
    let now = Instant::now();
    problem.deadline = Some(now + opts.hard);
    problem.soft_deadline = Some(now + opts.soft);
    problem.negotiation_deadline = Some(now + opts.negotiation);
    problem.untimed_endgame = opts.untimed_endgame;
    let routed = route_corridors(&problem, opts.threads, opts.say);
    drop(problem);
    for (t, what) in notes {
        board.note(t, what);
    }
    if !routed.success {
        // Trouble: conflict tiles, and where a pipe tree could not get to (else the ends of every link that did not
        // route).
        let mut trouble = routed.conflicts.clone();
        if routed.unreached.is_empty() {
            for n in &routed.failed_nets {
                for l in links_of_net.get(n).into_iter().flatten() {
                    trouble.extend(starts.get(&(l.id as i32)).map(|v| v.0));
                    trouble.extend(ends.get(&(l.id as i32)).map(|v| v.0));
                }
            }
        } else {
            trouble.extend(routed.unreached.iter().copied());
        }
        let mut edges: IndexSet<Dir> = IndexSet::new();
        for n in &routed.failed_nets {
            for l in links_of_net.get(n).into_iter().flatten().filter(|l| l.from == EDGE || l.to == EDGE) {
                let port = plan.ports.iter().find(|p| p.item == l.item && p.output == (l.to == EDGE)).expect("a port of the plan");
                for s in &port.specs {
                    match s.edge.as_deref() {
                        Some("any") => edges.extend(Dir::ALL),
                        Some(e) => {
                            edges.insert(Dir::from_name(e));
                        }
                        None => {}
                    }
                }
            }
        }
        let unrouted: Vec<String> = routed
            .failed_nets
            .iter()
            .filter_map(|&n| stitch_plan.nets.get(usize::try_from(n).ok()?).map(|x| x.item.clone()))
            .collect();
        let bad_pairs: IndexSet<usize> = routed
            .failed_nets
            .iter()
            .flat_map(|n| links_of_net.get(n).into_iter().flatten())
            .filter_map(|l| l.pair.map(|p| l.id.min(p)))
            .collect();
        if let Some(debug) = opts.debug {
            let mut report = String::new();
            report += &format!("stitch {}x{}: {} conflicts, unrouted {}\n", w, h, routed.conflicts.len(), kt_list(&unrouted));
            if !routed.unreached.is_empty() {
                report += &format!("unreached (marked): {}\n", kt_list(&routed.unreached.iter().map(|t| t.to_string()).collect::<Vec<_>>()));
            }
            report += &format!(
                "trouble tiles: {}\n",
                kt_list(&trouble.iter().take(40).map(|t| t.to_string()).collect::<Vec<_>>())
            );
            report += "blocks (1-based: x, y, w x h, turn):\n";
            for b in 0..k {
                report += &format!("  {}: {}, {}, {} x {}, {}\n", b + 1, ox[b], oy[b], results[b].w, results[b].h, arr.rot[b]);
            }
            report += "router log (last 30):\n";
            for l in &routed.log[routed.log.len().saturating_sub(30)..] {
                report += &format!("  {}\n", l);
            }
            let mut all = board.entities.clone();
            all.extend(routed.entities.iter().cloned());
            debug(&FailedStitch { title: format!("stitch {}x{}", w, h), w, h, entities: all, trouble: trouble.clone(), unreached: routed.unreached.clone(), report });
        }
        // What clashes on the first conflict tiles: the corridor items there, and what of the blocks is beside them.
        let clash: Vec<String> = routed
            .conflicts
            .iter()
            .take(3)
            .map(|&t| {
                let here: Vec<String> = routed
                    .entities
                    .iter()
                    .filter(|e| e.rect().contains(t))
                    .map(|e| {
                        let what = e
                            .net
                            .and_then(|n| stitch_plan.nets.get(usize::try_from(n).ok()?).map(|x| x.item.as_str()))
                            .or(e.item.as_deref())
                            .or(e.fluid.as_deref())
                            .unwrap_or("");
                        format!("{} {}", e.kind.name().to_lowercase(), what).trim().to_string()
                    })
                    .collect();
                let mut near: Vec<String> = vec![];
                for d in Dir::ALL {
                    if let Some(e) = board.at(t + d) {
                        let what = e.item.as_deref().or(e.fluid.as_deref()).or(e.recipe.as_deref()).unwrap_or("");
                        let s = format!("{} {}", e.kind.name().to_lowercase(), what).trim().to_string();
                        if !near.contains(&s) {
                            near.push(s);
                        }
                    }
                }
                format!(
                    "({}) {}{}",
                    t,
                    here.join(", "),
                    if near.is_empty() { String::new() } else { format!(" beside {}", near.join(", ")) }
                )
            })
            .collect();
        let clash = clash.join("; ");
        let mut why = format!("{} conflicts, {} unrouted", routed.conflicts.len(), routed.failed_nets.len());
        if !clash.is_empty() {
            why += &format!(" [{}]", clash);
        }
        if !unrouted.is_empty() {
            let lines: Vec<&String> = routed.log.iter().filter(|l| unrouted.iter().any(|u| l.contains(u.as_str()))).collect();
            let last: Vec<&String> = lines[lines.len().saturating_sub(2)..].to_vec();
            why += &format!(" {}; {}", kt_list(&unrouted), kt_list(&last));
        }
        return StitchAttempt { stitched: None, trouble, why, edges, bad_pairs };
    }
    for e in &routed.entities {
        let mut c = e.clone();
        c.net = global(e, &stitch_plan);
        board.entities.push(c);
    }
    for e in &routed.entities {
        let Some(n) = e.net else { continue };
        let names = links_of_net.get(&n).map(|ls| ls.iter().map(|l| link_name(l)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        board.note(e.tile(), format!("corridor {} {} of router net {}: {}", e.kind.name().to_lowercase(), e.dir, n, names));
    }
    sources.extend(
        routed.sources.iter().filter(|s| edge_ports.contains(&s.port)).map(|s| SourceSpec { port: -1, ..s.clone() }),
    );
    outputs.extend(
        routed.outputs.iter().filter(|o| edge_ports.contains(&o.port)).map(|o| OutputSpec { port: -1, ..o.clone() }),
    );
    let block_rects: Vec<Rect> = (0..k).map(|b| Rect::new(ox[b], oy[b], results[b].w, results[b].h)).collect();
    StitchAttempt {
        stitched: Some(Stitched {
            entities: board.entities,
            machines,
            sources,
            outputs,
            w,
            h,
            block_rects,
            reserved_rects: arr.reserved.clone(),
            layouts: results.into_iter().cloned().collect(),
            rot: arr.rot.clone(),
            tile_notes: board.notes,
        }),
        trouble: vec![],
        why: "ok".to_string(),
        edges: IndexSet::new(),
        bad_pairs: IndexSet::new(),
    }
}

/// Splitters for a shared output port of [n] links (2 or 3) near its start [s0] (heading [d0]), reached by a short
/// belt: breadth first over belt paths from the port (each step a belt heading on, straight or turning), the first
/// spot where splitters fit. The path (tile, heading; its last tile the splitters' trunk), the splitters, and the
/// start tile each link gets.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn shared_tree(
    board: &Board,
    claimed: &HashSet<Tile>,
    other_ends: &HashSet<Tile>,
    n: usize,
    s0: Tile,
    d0: Dir,
    splitter_name: &str,
    net: Option<i32>,
) -> Option<(Vec<(Tile, Dir)>, Vec<PlacedEntity>, Vec<Tile>)> {
    let open = |t: Tile| board.free(t) && !other_ends.contains(&t) && (t == s0 || !claimed.contains(&t));
    // Nothing may push into [t] but [from] (the belt or splitter meant to feed it).
    let quiet = |t: Tile, from: Option<Tile>| {
        Dir::ALL.iter().all(|&dd| {
            let u = t + dd;
            !(Some(u) != from
                && board.at(u).is_some_and(|e| {
                    e.kind.belt_family()
                        && (e.output_tile() == Some(t)
                            || (e.kind == Kind::Splitter && e.rect().iter_tiles().any(|x| x + e.dir == t)))
                }))
        })
    };
    let splitter = |a: Tile, b: Tile, h: Dir| {
        let mut e = PlacedEntity::new(splitter_name, Kind::Splitter, a.x.min(b.x), a.y.min(b.y), h);
        e.net = net;
        e
    };
    // Splitters with their trunk half on [p] heading [h] (fed from [from]), and the start tiles they hand out.
    let tree = |p: Tile, h: Dir, from: Option<Tile>, used: &HashSet<Tile>| -> Option<(Vec<PlacedEntity>, Vec<Tile>)> {
        let ok = |t: Tile| open(t) && !used.contains(&t);
        for side in [h.cw(), h.ccw()] {
            let half = p + side;
            if !ok(p) || !ok(half) || !quiet(half, None) || !quiet(p, from) {
                continue;
            }
            let a = p + h;
            let b = half + h;
            if n == 2 {
                if ok(a) && ok(b) {
                    return Some((vec![splitter(p, half, h)], vec![a, b]));
                }
                continue;
            }
            let half2 = a + side.opposite();
            let a2 = a + h;
            let b2 = half2 + h;
            if [a, half2, b, a2, b2].iter().all(|&t| ok(t)) && quiet(half2, None) {
                return Some((vec![splitter(p, half, h), splitter(a, half2, h)], vec![a2, b2, b]));
            }
        }
        None
    };
    type St = (Tile, Dir);
    let mut prev: HashMap<St, Option<St>> = HashMap::new();
    let mut queue: VecDeque<St> = VecDeque::from([(s0, d0)]);
    prev.insert((s0, d0), None);
    let path_of = |prev: &HashMap<St, Option<St>>, cur: St| {
        let mut path = vec![cur];
        let mut c = cur;
        while let Some(Some(p)) = prev.get(&c) {
            path.push(*p);
            c = *p;
        }
        path
    };
    while let Some(cur) = queue.pop_front() {
        let path = path_of(&prev, cur);
        if path.len() > 10 {
            continue;
        }
        let path_tiles: HashSet<Tile> = path.iter().map(|s| s.0).collect();
        let from = prev.get(&cur).copied().flatten().map(|p| p.0).unwrap_or(s0 + d0.opposite());
        let mut used = path_tiles.clone();
        used.remove(&cur.0);
        if let Some((es, ts)) = tree(cur.0, cur.1, Some(from), &used) {
            let mut p = path;
            p.reverse();
            return Some((p, es, ts));
        }
        for nh in [cur.1, cur.1.cw(), cur.1.ccw()] {
            let next = (cur.0 + nh, nh);
            // The belt on cur heads nh into next; only it may feed next.
            if prev.contains_key(&next) || path_tiles.contains(&next.0) || !open(next.0) || !quiet(next.0, Some(cur.0)) {
                continue;
            }
            prev.insert(next, Some(cur));
            queue.push_back(next);
        }
    }
    None
}

/// More padding on the block sides near [trouble] (or everywhere, by one, if nothing is near), and between the blocks
/// along factory edges in [edges] (a link to that edge found no free edge tile). [pads] holds every floorplan block's
/// padding (reserved areas after the [k] blocks), per side as searched.
pub fn grow(pads: &[[i32; 4]], arr: &Arrangement, trouble: &[Tile], edges: &IndexSet<Dir>, k: usize) -> Vec<[i32; 4]> {
    let mut out = pads.to_vec();
    let mut any = false;
    // Padding is kept per side of the block as searched; factory side [d] of a turned block is its side d - turn.
    let i = |b: usize, d: Dir| (d.ordinal() as i32 - arr.rot[b]).rem_euclid(4) as usize;
    for b in 0..k {
        for &e in edges {
            let bx = arr.boxes[b];
            let dist = match e {
                Dir::N => bx.y,
                Dir::S => arr.h - 1 - bx.y2(),
                Dir::W => bx.x,
                Dir::E => arr.w - 1 - bx.x2(),
            };
            if dist > pads[b][i(b, e)] + 1 {
                continue;
            }
            for d in [e.cw(), e.ccw()] {
                if pads[b][i(b, d)] > 0 {
                    out[b][i(b, d)] += 2;
                    any = true;
                }
            }
        }
    }
    for b in 0..k {
        let bx = arr.boxes[b];
        for d in Dir::ALL {
            let p = pads[b][i(b, d)];
            if p == 0 {
                continue;
            }
            let near = trouble.iter().any(|t| {
                let along = if d.axis() == 0 {
                    t.y >= bx.y - 2 && t.y <= bx.y2() + 2
                } else {
                    t.x >= bx.x - 2 && t.x <= bx.x2() + 2
                };
                let dist = match d {
                    Dir::N => bx.y - t.y,
                    Dir::S => t.y - bx.y2(),
                    Dir::W => bx.x - t.x,
                    Dir::E => t.x - bx.x2(),
                };
                along && dist >= 0 && dist <= p + 3
            });
            if near {
                out[b][i(b, d)] = out[b][i(b, d)].max(p + 2);
                any = true;
            }
        }
    }
    if !any {
        for row in out.iter_mut().take(k) {
            for v in row.iter_mut() {
                if *v > 0 {
                    *v += 1;
                }
            }
        }
    }
    out
}

/// Padding with the lines nothing uses taken out: per block side, empty lines counted from the outside in.
pub fn tighten(pads: &[[i32; 4]], s: &Stitched, k: usize) -> Vec<[i32; 4]> {
    let used: HashSet<Tile> = s.entities.iter().flat_map(|e| e.rect().tiles()).collect();
    let mut out = pads.to_vec();
    for b in 0..k {
        let bx = s.block_rects[b];
        for d in Dir::ALL {
            let pi = (d.ordinal() as i32 - s.rot[b]).rem_euclid(4) as usize;
            let p = pads[b][pi];
            if p <= 1 {
                continue;
            }
            let mut empty = 0;
            // Line [dist] tiles out from the box; the ring (1) stays.
            for dist in (2..=p).rev() {
                let busy = match d {
                    Dir::N => (bx.x..=bx.x2()).any(|x| used.contains(&Tile::new(x, bx.y - dist))),
                    Dir::S => (bx.x..=bx.x2()).any(|x| used.contains(&Tile::new(x, bx.y2() + dist))),
                    Dir::W => (bx.y..=bx.y2()).any(|y| used.contains(&Tile::new(bx.x - dist, y))),
                    Dir::E => (bx.y..=bx.y2()).any(|y| used.contains(&Tile::new(bx.x2() + dist, y))),
                };
                if busy {
                    break;
                }
                empty += 1;
            }
            out[b][pi] = 1.max(p - empty);
        }
    }
    out
}
