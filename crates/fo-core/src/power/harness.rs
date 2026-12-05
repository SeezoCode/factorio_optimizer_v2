//! Port of src/main/kotlin/power/Harness.kt: the test-mode harness (feeds and voids around a block's ports), the test
//! copy of a finished layout (loaders, infinity chests and pipes on every port), overflow valves, farm modules and
//! seed requests for the blueprint.

use crate::config::RunConfiguration;
use crate::data::data_model::{Recipe, RootData};
use crate::data::game_constants::{self as gc, game};
use crate::data::temperatures::game_name;
use crate::geom::{Dir, Kind, Layout, PlacedEntity, Tile};
use crate::plan::model::{inserter_count, inserter_rate};
use crate::plan::modules::{machine_modules, needs_modules};
use crate::util::jhash::JSet;
use crate::util::{jmin, kotlin_list};
use crate::validate::{OutputSpec, SourceSpec};
use indexmap::{IndexMap, IndexSet};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub struct Harness {
    pub entities: Vec<PlacedEntity>,
    /// (A `HashSet` in the Kotlin version: iterated in Java's order, which the trial's outside tiles keep.)
    pub tiles: JSet<Tile>,
    pub warnings: Vec<String>,
}

const PIPE_KINDS: [Kind; 3] = [Kind::Pipe, Kind::PipeUg, Kind::InfinityPipe];

fn is_pipe_kind(k: Kind) -> bool {
    PIPE_KINDS.contains(&k)
}

fn in_box(t: Tile, w: i32, h: i32) -> bool {
    (0..w).contains(&t.x) && (0..h).contains(&t.y)
}

/// Sides of a fluid port tile holding [port] where a feed pipe connects, best first, out of the [outward] ones: a
/// pipe-to-ground only on its open side (on a corner the first outward side may be its closed one), a plain pipe on
/// any of them.
pub fn fluid_sides(port: Option<&PlacedEntity>, outward: &[Dir]) -> Vec<Dir> {
    match port {
        Some(p) if p.kind == Kind::PipeUg => outward.iter().copied().filter(|d| *d == p.dir).collect(),
        _ => outward.to_vec(),
    }
}

/// The overflow valve of a 0/s fluid output [o] (see plan.overflowItems): on the tile just outside the box beside its
/// port, taking from the port's pipe and letting out away from the box, where it and the tile after it are [free].
pub fn overflow_valve(
    o: &OutputSpec,
    by_tile: &HashMap<Tile, &PlacedEntity>,
    w: i32,
    h: i32,
    free: impl Fn(Tile) -> bool,
) -> Option<PlacedEntity> {
    let t = o.tile;
    let outward: Vec<Dir> = [(Dir::W, t.x <= 0), (Dir::E, t.x >= w - 1), (Dir::N, t.y <= 0), (Dir::S, t.y >= h - 1)]
        .into_iter()
        .filter(|&(d, on)| on && !in_box(t + d, w, h))
        .map(|(d, _)| d)
        .collect();
    let d = fluid_sides(by_tile.get(&t).copied(), &outward).into_iter().find(|&d| free(t + d) && free(t.step(d, 2)))?;
    let at = t + d;
    Some(PlacedEntity {
        fluid: Some(o.item.clone()),
        ..PlacedEntity::new(gc::OVERFLOW_VALVE, Kind::Valve, at.x, at.y, d.opposite())
    })
}

/// Most a by-product fluid output may carry to get an overflow valve (Py's passes 200/s).
pub const VALVE_RATE: f64 = 150.0;

/// The recipe a machine of [layout] names: as it is, or by its game name (a temperature or quality variant).
fn recipe_of<'d>(data: &'d RootData, recipe: &str) -> Option<&'d Recipe> {
    data.recipes.get(recipe).or_else(|| data.recipes.get(game_name_of(recipe)))
}

/// [layout] with each farm's modules (a machine that works only with modules in it: Py's farms and reproductive
/// complexes) chosen again for its recipe (see plan.farmModule): a layout searched before the recipe's own module
/// categories were known asks for an animal the recipe refuses, and the farm stands at 0.01% speed in game.
pub fn with_farm_modules(layout: &Layout, data: &RootData, config: &RunConfiguration) -> Layout {
    let entities = layout
        .entities
        .iter()
        .map(|e| {
            let Some(recipe) = e.recipe.as_deref() else { return e.clone() };
            if e.kind != Kind::Machine || !needs_modules(data, &e.name) {
                return e.clone();
            }
            let Some(r) = recipe_of(data, recipe) else { return e.clone() };
            let modules = machine_modules(data, config, r, &e.name);
            PlacedEntity { modules: if modules.is_empty() { None } else { Some(modules) }, ..e.clone() }
        })
        .collect();
    Layout { entities, ..layout.clone() }
}

/// [layout] with production loop [seeds] (plan.loopSeeds) asked for in every machine taking one: a blueprint item
/// request into its input slot of a few crafts' worth (at most a stack), which construction bots bring when it is
/// built (the in-game check fills requests itself). Fluid seeds cannot come by bot: they stay for the player.
pub fn with_seed_requests(layout: &Layout, seeds: &[String], data: &RootData, carriers: &IndexSet<String>) -> Layout {
    let items: IndexSet<&str> = seeds.iter().filter(|s| data.items.contains_key(*s)).map(|s| s.as_str()).collect();
    if items.is_empty() {
        return layout.clone();
    }
    let entities = layout
        .entities
        .iter()
        .map(|e| {
            let Some(recipe) = e.recipe.as_deref() else { return e.clone() };
            if e.kind != Kind::Machine {
                return e.clone();
            }
            let Some(r) = recipe_of(data, recipe) else { return e.clone() };
            // Five crafts' worth of a seed a loop uses up; one and a half of one it only passes round (a carrier): a ring
            // of two machines handing bricks to each other directly holds little, and Py science 1's 100 warm bricks filled
            // both their outputs, after which neither took anything (a machine with a full output takes no ingredients).
            let asks: Vec<(String, i32, i32)> = r
                .ingredients
                .iter()
                .filter(|i| !i.is_fluid())
                .enumerate()
                .filter(|(_, ing)| items.contains(ing.name.as_str()))
                .map(|(i, ing)| {
                    let stack = data.items.get(&ing.name).map(|it| it.stack_size).unwrap_or(50);
                    let per = if carriers.contains(&ing.name) { 1.5 } else { 5.0 };
                    (ing.name.clone(), i as i32, stack.min((ing.amount * per).ceil() as i32))
                })
                .collect();
            if asks.is_empty() {
                e.clone()
            } else {
                PlacedEntity { seeds: Some(asks), ..e.clone() }
            }
        })
        .collect();
    Layout { entities, ..layout.clone() }
}

/// [layout] with an overflow valve at each 0/s fluid output (plan.overflowItems), and, with [byproducts], at each fluid
/// leaving as a by-product (not one of [targets]; up to [VALVE_RATE]): a plain drain there would empty the pipe the
/// block's own machines take that fluid from (Py's aromatics left at 160/s while polybutadiene had none). For the
/// blueprint to build.
pub fn with_overflow_valves(
    layout: &Layout,
    outputs: &[OutputSpec],
    byproducts: bool,
    targets: &IndexSet<String>,
) -> Layout {
    // A local fluid sink (blocks.local_sinks): the pipe between its port and the building destroying it becomes an
    // overflow valve, so the block's own users keep what they need (same entity count: wires stay right).
    let mut local_sinks: HashMap<Tile, &OutputSpec> = HashMap::new();
    for o in outputs.iter().filter(|o| o.fluid && o.local && o.sink.is_some()) {
        local_sinks.insert(o.sink.unwrap(), o);
    }
    let with_local = if local_sinks.is_empty() {
        layout.clone()
    } else {
        let entities = layout
            .entities
            .iter()
            .map(|e| match local_sinks.get(&e.tile()) {
                Some(o) if e.kind == Kind::Pipe => {
                    let d = Dir::ALL
                        .into_iter()
                        .find(|d| o.tile + *d == e.tile())
                        .expect("a local sink's pipe beside its port");
                    PlacedEntity {
                        fluid: Some(o.item.clone()),
                        ..PlacedEntity::new(gc::OVERFLOW_VALVE, Kind::Valve, e.x, e.y, d.opposite())
                    }
                }
                _ => e.clone(),
            })
            .collect();
        Layout { entities, ..layout.clone() }
    };
    let edge: Vec<OutputSpec> = outputs.iter().filter(|o| !o.local).cloned().collect();
    with_edge_valves(with_local, &edge, byproducts, targets)
}

fn with_edge_valves(layout: Layout, outputs: &[OutputSpec], byproducts: bool, targets: &IndexSet<String>) -> Layout {
    let overflows: Vec<&OutputSpec> = outputs
        .iter()
        .filter(|o| o.fluid && (o.rate <= 1e-12 || byproducts && !targets.contains(&o.item) && o.rate <= VALVE_RATE))
        .collect();
    if overflows.is_empty() {
        return layout;
    }
    let (w, h) = (layout.w, layout.h);
    let mut taken: HashSet<Tile> = HashSet::new();
    let mut by_tile: HashMap<Tile, &PlacedEntity> = HashMap::new();
    for e in &layout.entities {
        for t in e.rect().iter_tiles() {
            taken.insert(t);
            by_tile.insert(t, e);
        }
    }
    let mut valves = Vec::new();
    for o in overflows {
        let v = overflow_valve(o, &by_tile, w, h, |t| !in_box(t, w, h) && !taken.contains(&t));
        if let Some(v) = v {
            taken.insert(v.tile());
            valves.push(v);
        }
    }
    let mut entities = layout.entities.clone();
    entities.extend(valves);
    Layout { entities, ..layout }
}

/// Sides of an item input tile holding [port] a feed can come from, best first, out of the [outward] ones: from
/// behind first (a corner belt fed from its side gets one lane only), then from the sides for a plain belt, never
/// head-on. Undergrounds and splitters only take items from behind.
pub fn belt_feed_sides(port: Option<&PlacedEntity>, outward: &[Dir]) -> Vec<Dir> {
    match port {
        None => outward.to_vec(),
        Some(p) if p.kind == Kind::Belt => {
            let behind = outward.iter().copied().filter(|d| *d == p.dir.opposite());
            let sides = outward.iter().copied().filter(|d| *d != p.dir && *d != p.dir.opposite());
            behind.chain(sides).collect()
        }
        Some(p) => outward.iter().copied().filter(|d| *d == p.dir.opposite()).collect(),
    }
}

/// The first of [items] with the largest [key] (Kotlin's `maxByOrNull` over a Double key).
fn max_by_first<T: Clone>(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> f64) -> Option<T> {
    let mut best: Option<(T, f64)> = None;
    for x in items {
        let v = key(&x);
        match &best {
            Some((_, b)) if b.total_cmp(&v).is_ge() => {}
            _ => best = Some((x, v)),
        }
    }
    best.map(|(x, _)| x)
}

/// H1 (test mode): feed every source belt from outside the box with a straight feeder belt whose sides
/// carry inserters taking from infinity chests, enough inserters for the source's rate. Every output belt
/// runs on outside the box past inserters that empty it into void infinity chests; fluid ports get an
/// infinity pipe (a drain for outputs).
pub fn build_harness(
    sources0: &[SourceSpec],
    entities: &[PlacedEntity],
    w: i32,
    h: i32,
    config: &RunConfiguration,
    outputs: &[OutputSpec],
) -> Harness {
    let g = game();
    // (A port fed from a requester chest beside it, blocks.bot_links, needs no feed.)
    let sources: Vec<&SourceSpec> = sources0.iter().filter(|s| !s.requester).collect();
    let tier = g.belt_tier(&config.belt_tier).clone();
    let mut occupied: HashSet<Tile> = HashSet::new();
    for e in entities {
        occupied.extend(e.rect().iter_tiles());
    }
    let mut by_tile: HashMap<Tile, &PlacedEntity> = HashMap::new();
    for e in entities {
        by_tile.insert(e.tile(), e);
    }
    let ins_name =
        max_by_first(config.inserters.allowed.iter().filter(|n| *n != "long-handed-inserter").cloned(), |n| {
            inserter_rate(&g, n, config, false, true)
        })
        .unwrap_or_else(|| "inserter".to_string());
    let cap = inserter_rate(&g, &ins_name, config, false, true);
    let mut out: Vec<PlacedEntity> = Vec::new();
    let mut tiles: JSet<Tile> = JSet::new();
    let mut warnings: Vec<String> = Vec::new();
    let free = |tiles: &JSet<Tile>, t: Tile| !in_box(t, w, h) && !occupied.contains(&t) && !tiles.contains(&t);

    let fluid_port = |out: &mut Vec<PlacedEntity>,
                      tiles: &mut JSet<Tile>,
                      warnings: &mut Vec<String>,
                      at: Tile,
                      fluid: &str,
                      drain: bool| {
        // A fluid port gets an infinity pipe just outside the box, next to its pipe.
        let outward: Vec<Dir> = Dir::ALL.into_iter().filter(|d| !in_box(at + *d, w, h)).collect();
        let Some(o) = fluid_sides(by_tile.get(&at).copied(), &outward).into_iter().find(|d| free(tiles, at + *d))
        else {
            warnings.push(format!("no room for a fluid harness at {} ({})", at, fluid));
            return;
        };
        let t = at + o;
        out.push(PlacedEntity {
            fluid: Some(fluid.to_string()),
            drain,
            ..PlacedEntity::new(gc::INFINITY_PIPE, Kind::InfinityPipe, t.x, t.y, Dir::N)
        });
        tiles.insert(t);
    };
    for s in sources.iter().filter(|s| s.fluid) {
        fluid_port(&mut out, &mut tiles, &mut warnings, s.tile, &s.item, false);
    }
    for o in outputs.iter().filter(|o| o.fluid) {
        fluid_port(&mut out, &mut tiles, &mut warnings, o.tile, &o.item, true);
    }
    // Item sources, grouped by tile: a shared belt gets one feeder with each item's inserters on the side that
    // drops onto its lane (an inserter drops on the far lane).
    // A 0/s input fills a catalyst's loop (plan.Port.priming): fed without end, it would keep the loop's belt full and
    // the machines could not put the catalyst back. The in-game check puts some into those machines instead.
    for s in sources.iter().filter(|s| !s.fluid && s.rate <= 1e-12) {
        warnings.push(format!("{} at {} only primes a catalyst loop: not fed", s.item, s.tile));
    }
    let mut groups: IndexMap<Tile, Vec<&SourceSpec>> = IndexMap::new();
    for s in sources.iter().filter(|s| !s.fluid && s.rate > 1e-12) {
        groups.entry(s.tile).or_default().push(s);
    }
    for (tile, group) in &groups {
        let tile = *tile;
        let first = by_tile.get(&tile).copied();
        let laned = group.iter().any(|s| s.lane >= 0);
        // Outward direction: off the box, and not the way the first belt faces (it cannot take items head-on);
        // a laned belt must be fed straight from behind so its lanes stay as they are.
        let dirs: Vec<Dir> = match first {
            Some(f) if laned => [f.dir.opposite()].into_iter().filter(|d| !in_box(tile + *d, w, h)).collect(),
            _ => belt_feed_sides(first, &Dir::ALL.into_iter().filter(|d| !in_box(tile + *d, w, h)).collect::<Vec<_>>()),
        };
        let Some(o) = dirs.into_iter().find(|d| free(&tiles, tile + *d)) else {
            warnings.push(format!(
                "no room for a harness at {} ({})",
                tile,
                kotlin_list(group.iter().map(|s| s.item.as_str()))
            ));
            continue;
        };
        // Feeder heading o.opposite: inserters on its o.ccw side drop on the left lane, on o.cw the right lane.
        let mut pending: Vec<(&SourceSpec, i32)> = group.iter().map(|s| (*s, inserter_count(s.rate, cap))).collect();
        let sides_for = |s: &SourceSpec| match s.lane {
            0 => vec![o.ccw()],
            1 => vec![o.cw()],
            _ => vec![o.cw(), o.ccw()],
        };
        let total: i32 = pending.iter().map(|p| p.1).sum();
        let mut i = 1;
        while pending.iter().any(|p| p.1 > 0) && i <= total + 4 {
            let f = tile.step(o, i);
            if !free(&tiles, f) {
                warnings.push(format!("harness at {} blocked at {}", tile, f));
                break;
            }
            out.push(PlacedEntity::new(tier.belt.clone(), Kind::Belt, f.x, f.y, o.opposite()));
            tiles.insert(f);
            for side in [o.cw(), o.ccw()] {
                let Some(k) = pending.iter().position(|(s, n)| *n > 0 && sides_for(s).contains(&side)) else {
                    continue;
                };
                let ins_t = f + side;
                let chest_t = f.step(side, 2);
                if !free(&tiles, ins_t) || !free(&tiles, chest_t) {
                    continue;
                }
                out.push(PlacedEntity::new(ins_name.clone(), Kind::Inserter, ins_t.x, ins_t.y, side)); // picks from the chest side
                out.push(PlacedEntity {
                    item: Some(pending[k].0.item.clone()),
                    ..PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, chest_t.x, chest_t.y, Dir::N)
                });
                tiles.insert(ins_t);
                tiles.insert(chest_t);
                pending[k].1 -= 1;
            }
            i += 1;
        }
        for (s, n) in pending.iter().filter(|p| p.1 > 0) {
            warnings.push(format!("harness for {} is short of {} inserters", s.item, n));
        }
    }
    // Outputs after inputs: an input's feeder must run straight out, an output's void inserters can go either side.
    let pick_cap = inserter_rate(&g, &ins_name, config, true, false);
    for o in outputs.iter().filter(|o| !o.fluid && !o.local) {
        let d = by_tile.get(&o.tile).map(|e| e.dir);
        let Some(d) = d.filter(|d| !in_box(o.tile + *d, w, h)) else {
            warnings.push(format!("output of {} at {} does not leave the box", o.item, o.tile));
            continue;
        };
        let k = inserter_count(o.rate, pick_cap);
        let mut placed_ins = 0;
        let mut i = 1;
        while placed_ins < k && i <= k + 4 {
            let f = o.tile.step(d, i);
            if !free(&tiles, f) {
                warnings.push(format!("output harness for {} blocked at {}", o.item, f));
                break;
            }
            out.push(PlacedEntity::new(tier.belt.clone(), Kind::Belt, f.x, f.y, d));
            tiles.insert(f);
            for side in [d.cw(), d.ccw()] {
                if placed_ins >= k {
                    break;
                }
                let ins_t = f + side;
                let chest_t = f.step(side, 2);
                if !free(&tiles, ins_t) || !free(&tiles, chest_t) {
                    continue;
                }
                out.push(PlacedEntity::new(ins_name.clone(), Kind::Inserter, ins_t.x, ins_t.y, side.opposite())); // picks from the belt
                out.push(PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, chest_t.x, chest_t.y, Dir::N));
                tiles.insert(ins_t);
                tiles.insert(chest_t);
                placed_ins += 1;
            }
            i += 1;
        }
        if placed_ins < k {
            warnings.push(format!("output harness for {} has {} of {} inserters", o.item, placed_ins, k));
        }
    }
    Harness { entities: out, tiles, warnings }
}

/// A layout with test feeds on its ports, and what could not be fed.
#[derive(Clone, Debug, PartialEq)]
pub struct TestCopy {
    pub layout: Layout,
    pub warnings: Vec<String>,
}

/// The test copy's feeds as they are laid: what is taken outside the box, and the layout's own entities by tile.
struct Feeds<'a> {
    w: i32,
    h: i32,
    by_tile: HashMap<Tile, &'a PlacedEntity>,
    occupied: HashSet<Tile>,
    out: Vec<PlacedEntity>,
    loader: String,
}

impl Feeds<'_> {
    fn in_box(&self, t: Tile) -> bool {
        in_box(t, self.w, self.h)
    }
    fn free(&self, t: Tile) -> bool {
        !self.in_box(t) && !self.occupied.contains(&t)
    }
    fn take(&mut self, e: PlacedEntity) {
        self.occupied.extend(e.rect().iter_tiles());
        self.out.push(e);
    }
    /// Away from the box: the side a port on the ring (or on the edge) is on.
    fn outward(&self, t: Tile) -> Vec<Dir> {
        [(Dir::W, t.x <= 0), (Dir::E, t.x >= self.w - 1), (Dir::N, t.y <= 0), (Dir::S, t.y >= self.h - 1)]
            .into_iter()
            .filter(|&(d, on)| on && !self.in_box(t + d))
            .map(|(d, _)| d)
            .collect()
    }

    /// An infinity pipe of [fluid] could go on [t]: free, and touching no pipe of another fluid (but [except]).
    fn pipe_fits(&self, t: Tile, fluid: &str, except: Tile) -> bool {
        self.free(t)
            && Dir::ALL.into_iter().all(|n| {
                t + n == except
                    || self
                        .by_tile
                        .get(&(t + n))
                        .map(|e| !is_pipe_kind(e.kind) || e.fluid.as_deref() == Some(fluid))
                        .unwrap_or(true)
            })
            && !self.out.iter().any(|e| {
                is_pipe_kind(e.kind)
                    && e.fluid.as_deref() != Some(fluid)
                    && e.tile().manhattan(t) == 1
                    && (e.kind != Kind::PipeUg || e.tile() + e.dir == t)
            })
    }

    fn infinity_pipe(t: Tile, fluid: &str, drain: bool, keep_at_most: Option<f64>) -> PlacedEntity {
        PlacedEntity {
            fluid: Some(fluid.to_string()),
            drain,
            keep_at_most,
            ..PlacedEntity::new(gc::INFINITY_PIPE, Kind::InfinityPipe, t.x, t.y, Dir::N)
        }
    }

    // An infinity pipe next to a fluid port, on a side the port's pipe connects to, touching no pipe of another fluid.
    // Where it would (two fluid ports side by side), a pipe-to-ground pair carries the feed out first: it touches
    // nothing on its way, and the infinity pipe at its far end is clear of the neighbour's feed.
    fn fluid_feed(&mut self, tile: Tile, fluid: &str, drain: bool, keep_at_most: Option<f64>) -> bool {
        let sides = fluid_sides(self.by_tile.get(&tile).copied(), &self.outward(tile));
        if let Some(d) = sides.iter().copied().find(|d| self.pipe_fits(tile + *d, fluid, tile)) {
            self.take(Self::infinity_pipe(tile + d, fluid, drain, keep_at_most));
            return true;
        }
        for d in sides {
            let near = tile + d;
            if !self.free(near) {
                continue;
            }
            for k in 2..=gc::PIPE_TO_GROUND_GAP + 1 {
                let far = tile.step(d, k);
                let end = tile.step(d, k + 1);
                if !self.free(far) || !self.pipe_fits(end, fluid, far) {
                    continue;
                }
                let ug = |t: Tile, dir: Dir| PlacedEntity {
                    fluid: Some(fluid.to_string()),
                    ..PlacedEntity::new(gc::PIPE_TO_GROUND, Kind::PipeUg, t.x, t.y, dir)
                };
                self.take(ug(near, d.opposite()));
                self.take(ug(far, d));
                self.take(Self::infinity_pipe(end, fluid, drain, keep_at_most));
                return true;
            }
        }
        false
    }

    /// A loader on the two tiles out from the port, the chest on the third.
    fn loader_at(&self, port: Tile, d: Dir, into: bool) -> Option<PlacedEntity> {
        let a = port + d;
        let b = port.step(d, 2);
        let c = port.step(d, 3);
        if !self.free(a) || !self.free(b) || !self.free(c) {
            return None;
        }
        let travel = if into { d.opposite() } else { d };
        let (lw, lh) = PlacedEntity::default_size(&self.loader, Kind::LoaderOut, travel);
        let x = a.x.min(b.x);
        let y = a.y.min(b.y);
        let kind = if into { Kind::LoaderOut } else { Kind::LoaderIn };
        Some(PlacedEntity { w: lw, h: lh, ..PlacedEntity::new(self.loader.clone(), kind, x, y, travel) })
    }
}

/// The finished [layout] as it is, plus a feed on every port for trying it in the editor: an item input gets a
/// loader pointing at its port belt with an infinity chest of the item behind it, an item output a loader taking
/// its belt into a void infinity chest, and a fluid port an infinity pipe (a drain for outputs). Each feed runs
/// straight out from its port, one tile wide, so ports next to each other all fit. A belt carrying two items on
/// its lanes cannot take a loader (it fills both lanes); it gets the test-mode feeder with inserters instead,
/// where there is room. Nothing inside the box changes.
pub fn test_copy(
    layout0: &Layout,
    sources: &[SourceSpec],
    outputs: &[OutputSpec],
    config: &RunConfiguration,
) -> TestCopy {
    let g = game();
    // Overflow valves come out: their fluid outputs are held at most half full instead (see below), a valve back where
    // that has no room.
    let valves: Vec<PlacedEntity> = layout0.entities.iter().filter(|e| e.kind == Kind::Valve).cloned().collect();
    // Local fluid sinks: their valve and the building destroying the fluid come out; an infinity pipe on the valve's tile
    // holds the port's network at most half full instead, as for an overflow at the edge.
    let local_fluid: Vec<&OutputSpec> = outputs.iter().filter(|o| o.fluid && o.local && o.sink.is_some()).collect();
    // Local sinks (blocks.local_sinks): their chest becomes an infinity chest the in-game check empties.
    let sink_chests: HashSet<Tile> = outputs
        .iter()
        .filter(|o| o.local && !o.fluid && !o.bot)
        .filter_map(|o| {
            layout0
                .entities
                .iter()
                .find(|e| e.kind == Kind::Inserter && e.pickup_tile() == o.tile)
                .map(|e| e.drop_tile())
        })
        .collect();
    // (Wire ends follow the entities left: poles' copper wires, the gates' and crackers' circuit wires.)
    let kept: Vec<usize> = (0..layout0.entities.len())
        .filter(|&i| {
            let e = &layout0.entities[i];
            e.kind != Kind::Valve
                && !(e.kind == Kind::Machine && !local_fluid.is_empty() && g.is_fluid_void_recipe(e.recipe.as_deref()))
                && !(e.kind == Kind::Pipe && local_fluid.iter().any(|o| o.sink == Some(e.tile())))
        })
        .collect();
    let new_index: HashMap<usize, usize> = kept.iter().enumerate().map(|(j, &i)| (i, j)).collect();
    // Requester chests (robot links): with no roboport in the layout (a block on its own) an infinity chest of their item.
    let robots = layout0.entities.iter().any(|e| e.kind == Kind::Roboport);
    let entities: Vec<PlacedEntity> = kept
        .iter()
        .map(|&i| &layout0.entities[i])
        .map(|e| {
            if e.kind == Kind::Chest && sink_chests.contains(&e.tile()) {
                PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, e.x, e.y, Dir::N)
            } else if e.kind == Kind::Chest && e.request.is_some() && !robots {
                PlacedEntity {
                    item: e.item.clone(),
                    ..PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, e.x, e.y, Dir::N)
                }
            } else {
                e.clone()
            }
        })
        .collect();
    let layout = Layout {
        entities,
        wires: layout0.wires.iter().filter_map(|(a, b)| Some((*new_index.get(a)?, *new_index.get(b)?))).collect(),
        circuit_wires: layout0
            .circuit_wires
            .iter()
            .filter_map(|(a, b, c)| Some((*new_index.get(a)?, *new_index.get(b)?, *c)))
            .collect(),
        ..layout0.clone()
    };
    let (w, h) = (layout.w, layout.h);
    let loader = gc::loader_for(&config.belt_tier).unwrap_or("express-loader").to_string();
    let mut occupied: HashSet<Tile> = HashSet::new();
    let mut by_tile: HashMap<Tile, &PlacedEntity> = HashMap::new();
    for e in &layout.entities {
        for t in e.rect().iter_tiles() {
            occupied.insert(t);
            by_tile.insert(t, e);
        }
    }
    let mut f = Feeds { w, h, by_tile, occupied, out: Vec::new(), loader };
    let mut warnings: Vec<String> = Vec::new();

    // A 0/s fluid input primes a catalyst's loop (plan.Port.priming): an infinity pipe would keep the loop full, and the
    // machines could not put the catalyst back. The in-game check fills those machines once instead.
    for s in sources.iter().filter(|s| s.fluid && s.rate <= 1e-12) {
        warnings.push(format!("{} at {} only primes a catalyst loop: not fed", s.item, s.tile));
    }
    for s in sources.iter().filter(|s| s.fluid && s.rate > 1e-12) {
        if !f.fluid_feed(s.tile, &s.item, false, None) {
            warnings.push(format!("no room to feed {} at {}", s.item, s.tile));
        }
    }
    for o in &local_fluid {
        let t = o.sink.unwrap();
        f.out.push(Feeds::infinity_pipe(t, &o.item, true, Some(0.5)));
        f.occupied.insert(t);
    }
    // A fluid output with an overflow valve (see withOverflowValves) is drained behind it; an overflow without one
    // (a 0/s output, see plan.overflowItems) gets one; any other output is drained at its port.
    let valve_at = |o: &OutputSpec| valves.iter().find(|v| v.tile().manhattan(o.tile) == 1).cloned();
    for o in outputs.iter().filter(|o| o.fluid && !o.local && o.rate > 1e-12 && valve_at(o).is_none()) {
        if !f.fluid_feed(o.tile, &o.item, true, None) {
            warnings.push(format!("no room to drain {} at {}", o.item, o.tile));
        }
    }
    for o in outputs.iter().filter(|o| o.fluid && !o.local && (o.rate <= 1e-12 || valve_at(o).is_some())) {
        // Held at most half full: the users in the factory keep their fluid, and a producer always has room for a batch.
        // Behind an overflow valve (it passes above 80% full) a producer whose batch does not fit the last fifth of its
        // box stood still (Py science 1's washers, 100 muddy sludge a craft, and nexelit with them).
        if f.fluid_feed(o.tile, &o.item, true, Some(0.5)) {
            continue;
        }
        let valve = match valve_at(o) {
            Some(v) => {
                if f.free(v.tile()) {
                    f.take(v.clone());
                }
                Some(v)
            }
            None => {
                let v = overflow_valve(o, &f.by_tile, w, h, |t| f.free(t));
                if let Some(v) = &v {
                    f.take(v.clone());
                }
                v
            }
        };
        let end = valve.as_ref().map(|v| v.tile() + v.dir.opposite());
        match end {
            Some(end) if f.free(end) => f.take(Feeds::infinity_pipe(end, &o.item, true, None)),
            _ => warnings.push(format!("no room for the overflow of {} at {}", o.item, o.tile)),
        }
    }
    let mut laned: Vec<SourceSpec> = Vec::new();
    let mut groups: IndexMap<Tile, Vec<&SourceSpec>> = IndexMap::new();
    for s in sources.iter().filter(|s| !s.fluid && !s.requester) {
        groups.entry(s.tile).or_default().push(s);
    }
    for (tile, group) in &groups {
        let tile = *tile;
        let distinct: IndexSet<&str> = group.iter().map(|s| s.item.as_str()).collect();
        if distinct.len() > 1 || group.iter().any(|s| s.lane >= 0) {
            laned.extend(group.iter().map(|s| (*s).clone()));
            continue;
        }
        let d = belt_feed_sides(f.by_tile.get(&tile).copied(), &f.outward(tile))
            .into_iter()
            .find(|d| f.loader_at(tile, *d, true).is_some());
        let Some(d) = d else {
            warnings.push(format!("no room to feed {} at {}", group[0].item, tile));
            continue;
        };
        let l = f.loader_at(tile, d, true).unwrap();
        f.take(l);
        let c = tile.step(d, 3);
        f.take(PlacedEntity {
            item: Some(group[0].item.clone()),
            ..PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, c.x, c.y, Dir::N)
        });
    }
    for o in outputs.iter().filter(|o| !o.fluid && !o.local) {
        let d = f.by_tile.get(&o.tile).map(|e| e.dir);
        let Some(d) = d.filter(|d| !f.in_box(o.tile + *d) && f.loader_at(o.tile, *d, false).is_some()) else {
            warnings.push(format!("no room to empty {} at {}", o.item, o.tile));
            continue;
        };
        let l = f.loader_at(o.tile, d, false).unwrap();
        f.take(l);
        let c = o.tile.step(d, 3);
        f.take(PlacedEntity::new(gc::INFINITY_CHEST, Kind::InfinityChest, c.x, c.y, Dir::N));
    }
    if !laned.is_empty() {
        let mut all = layout.entities.clone();
        all.extend(f.out.iter().cloned());
        let hz = build_harness(&laned, &all, w, h, config, &[]);
        for e in hz.entities {
            f.take(e);
        }
        warnings.extend(hz.warnings);
    }
    // The feeders' inserters stand outside the box, beyond the factory's poles (loaders need no power, inserters
    // do): each one out of reach gets a pole beside it, wired to the nearest pole within reach.
    let pole_name = Some(g.pole(&config.power.pole)).filter(|p| p.size == 1).map(|p| p.name.clone());
    let pole_name = pole_name.unwrap_or_else(|| "medium-electric-pole".to_string());
    let spec = g.pole(&pole_name).clone();
    let mut wires = layout.wires.clone();
    let n0 = layout.entities.len();
    let covers = |p: &PlacedEntity, t: Tile| {
        let half = g.pole(&p.name).supply_half;
        (t.x as f64 + 0.5 - (p.x as f64 + p.w as f64 / 2.0)).abs() <= half
            && (t.y as f64 + 0.5 - (p.y as f64 + p.h as f64 / 2.0)).abs() <= half
    };
    let inserters: Vec<PlacedEntity> = f.out.iter().filter(|e| e.kind == Kind::Inserter).cloned().collect();
    for ins in &inserters {
        let poles: Vec<(usize, &PlacedEntity)> =
            layout.entities.iter().chain(f.out.iter()).enumerate().filter(|(_, e)| e.kind == Kind::Pole).collect();
        if poles.iter().any(|(_, p)| covers(p, ins.tile())) {
            continue;
        }
        let spot = (1..=3)
            .flat_map(|r| (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (dx, dy))))
            .map(|(dx, dy)| Tile::new(ins.x + dx, ins.y + dy))
            .find(|t| f.free(*t));
        let Some(spot) = spot else {
            warnings.push(format!("no room for a pole by the feeder at {}", ins.tile()));
            continue;
        };
        let mut near: Option<(usize, PlacedEntity)> = None;
        let mut near_d = i32::MAX;
        for (i, p) in &poles {
            let d = p.tile().manhattan(spot);
            if near.is_none() || d < near_d {
                near = Some((*i, (*p).clone()));
                near_d = d;
            }
        }
        f.take(PlacedEntity::new(pole_name.clone(), Kind::Pole, spot.x, spot.y, Dir::N));
        let idx = n0 + f.out.len() - 1;
        if let Some((i, p)) = near {
            let reach = jmin(spec.wire_reach, g.pole(&p.name).wire_reach);
            let dx = spot.x as f64 + 0.5 - (p.x as f64 + p.w as f64 / 2.0);
            let dy = spot.y as f64 + 0.5 - (p.y as f64 + p.h as f64 / 2.0);
            if (dx * dx + dy * dy).sqrt() <= reach {
                wires.push((i, idx));
            }
        }
    }
    let mut entities = layout.entities.clone();
    entities.extend(f.out);
    let label = format!("{} (test feeds)", layout.label);
    TestCopy { layout: Layout { entities, wires, label, ..layout }, warnings }
}

/// A recipe's name in the game data (without a quality mark or temperature).
fn game_name_of(recipe: &str) -> &str {
    game_name(recipe.split('@').next().unwrap_or(recipe))
}

/// Whether the game data has an overflow valve (Pyanodon's), for overflow outputs and by-product fluid outputs.
pub fn has_overflow_valve(d: &RootData) -> bool {
    d.items.contains_key(gc::OVERFLOW_VALVE)
}
