//! Port of src/main/kotlin/power/Heat.kt: Aquilo heating.
//!
//! Aquilo heating: every entity that freezes (everything but poles by default, heat pipes, chests and test feeds)
//! must touch a heat pipe along an edge (not only at a corner), and every heat pipe must join the heat port through
//! other heat pipes. Heated entities do not pass heat on.
//!
//! [place_heat_pipes] lays them after routing: a tree grown from the port, each step the cheapest run to the nearest
//! tile beside an entity still cold, then pipes that warm nothing only they warm are taken off its leaves. Heat pipes
//! have no underground, so a belt line would wall an area off: a run may cross one where five belts go straight in a
//! line with nothing else touching the middle three, which become an underground hop (entrance, a free tile for the
//! heat pipe, exit). Where it still fails, the trial reroutes with room kept around what stayed cold.

use crate::config::RunConfiguration;
use crate::data::game_constants::{self as gc, game, GameTables};
use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use indexmap::IndexSet;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};

#[derive(Clone, Debug, PartialEq)]
pub struct HeatResult {
    pub ok: bool,
    /// The input entities, in the same order (so wire indices stay valid): where a heat pipe crosses a belt line the
    /// belts on either side are now an underground pair and the middle belt is a heat pipe.
    pub entities: Vec<PlacedEntity>,
    /// The other heat pipes, to add after [entities].
    pub pipes: Vec<PlacedEntity>,
    /// Heat port tiles (outside the box, where heat comes in), the first one first; empty if none could start.
    pub ports: Vec<Tile>,
    /// Entities left cold.
    pub cold: Vec<PlacedEntity>,
}

/// Whether [e] freezes on Aquilo and so needs a heat pipe beside it. \[G\] everything but poles, VERIFY poles (v23)
pub fn needs_heat(e: &PlacedEntity, poles: bool) -> bool {
    match e.kind {
        Kind::Pole => poles,
        Kind::HeatPipe | Kind::Chest | Kind::InfinityChest | Kind::InfinityPipe | Kind::LoaderIn | Kind::LoaderOut => {
            false
        }
        _ => true,
    }
}

/// Tiles of the heat lattice ([crate::config::HeatConfig::lattice]): every pitch-th row of the box, none without
/// heating.
pub fn heat_lattice_tiles(config: &RunConfiguration, w: i32, h: i32) -> IndexSet<Tile> {
    let Some(p) = config.heat.lattice else { return IndexSet::new() };
    if config.heat.mode == "off" {
        return IndexSet::new();
    }
    assert!(p > 0, "Step must be positive, was: {}.", p);
    ((p - 1)..(h - 1)).step_by(p as usize).flat_map(|y| (0..w).map(move |x| Tile::new(x, y))).collect()
}

/// Tiles sharing an edge with [e]'s footprint, outside it.
pub fn edge_neighbours(e: &PlacedEntity) -> Vec<Tile> {
    let r = e.rect();
    Dir::ALL.iter().flat_map(|d| r.side_tiles(*d, 1)).collect()
}

const CROSS_COST: i32 = 8;
const NEW_PORT_COST: i32 = 12;

/// The entities as heat pipes change them, and what decides where a heat pipe may go.
struct Ground {
    g: std::sync::Arc<GameTables>,
    w: i32,
    h: i32,
    ring: bool,
    ents: Vec<PlacedEntity>,
    at: HashMap<Tile, usize>,
    /// Tiles inserters pick up from or drop onto.
    touched: HashSet<Tile>,
    /// (underground name, axis) -> tiles under a pair.
    spans: HashMap<(String, i32), HashSet<Tile>>,
    locked: HashSet<Tile>,
    crossings: HashSet<Tile>,
}

impl Ground {
    fn in_box(&self, t: Tile) -> bool {
        (0..self.w).contains(&t.x) && (0..self.h).contains(&t.y)
    }
    // Heat pipes may also run on the ring around the box: a loop around the block reaches its edges and ports.
    fn on_ring(&self, t: Tile) -> bool {
        !self.in_box(t) && (-1..=self.w).contains(&t.x) && (-1..=self.h).contains(&t.y)
    }
    fn free(&self, t: Tile) -> bool {
        (self.in_box(t) || (self.ring && self.on_ring(t))) && !self.at.contains_key(&t)
    }
    fn ent_at(&self, t: Tile) -> Option<&PlacedEntity> {
        self.at.get(&t).map(|&i| &self.ents[i])
    }
    fn belt_at(&self, t: Tile, d: Dir) -> Option<&PlacedEntity> {
        self.ent_at(t).filter(|e| e.kind == Kind::Belt && e.dir == d)
    }

    // Belt tiles a heat pipe may cross: the middle of five straight belts in a line, the middle three touched by no
    // inserter and fed by nothing but the belt behind; not inside an underground span of the same tier and axis.
    fn crossable(&self, t: Tile) -> bool {
        let Some(b) = self.ent_at(t) else { return false };
        if b.kind != Kind::Belt || !self.in_box(t) {
            return false;
        }
        let d = b.dir;
        let run: Vec<Tile> = (-2..=2).map(|k| t.step(d, k)).collect();
        // The middle three are belts in line; behind them anything that pushes items straight in (a belt, an exit, a
        // splitter), ahead anything that takes them straight on (a belt, an entrance).
        if run[1..4].iter().any(|m| self.belt_at(*m, d).is_none()) || run.iter().any(|r| self.locked.contains(r)) {
            return false;
        }
        match self.ent_at(run[0]) {
            Some(back) if back.dir == d && matches!(back.kind, Kind::Belt | Kind::UgOut | Kind::Splitter) => {}
            _ => return false,
        }
        match self.ent_at(run[4]) {
            Some(front) if front.dir == d && matches!(front.kind, Kind::Belt | Kind::UgIn) => {}
            _ => return false,
        }
        let mid = &run[1..4];
        if mid.iter().any(|m| self.touched.contains(m)) {
            return false;
        }
        // Nothing but the belt behind feeds the middle three (no sideloads).
        for &m in mid {
            for s in [d.cw(), d.ccw()] {
                let Some(n) = self.ent_at(m + s) else { continue };
                if n.kind.belt_family()
                    && (n.output_tile() == Some(m)
                        || (n.kind == Kind::Splitter && n.rect().iter_tiles().any(|x| x + n.dir == m)))
                {
                    return false;
                }
            }
        }
        let Some(ug) = self.g.tier_of_entity(&b.name).map(|t| t.underground.clone()) else { return false };
        match self.spans.get(&(ug, d.axis())) {
            None => true,
            Some(s) => !s.contains(&run[1]) && !s.contains(&run[3]),
        }
    }

    // A crossing: the belts on either side become an underground pair, the middle tile is freed.
    fn cross(&mut self, t: Tile) {
        let b = self.ents[self.at[&t]].clone();
        let d = b.dir;
        let ug = self.g.tier_of_entity(&b.name).expect("a crossed belt's tier").underground.clone();
        let before = t + d.opposite();
        let after = t + d;
        let ib = self.at[&before];
        self.ents[ib] = PlacedEntity { net: b.net, ..PlacedEntity::new(ug.clone(), Kind::UgIn, before.x, before.y, d) };
        let ia = self.at[&after];
        self.ents[ia] = PlacedEntity { net: b.net, ..PlacedEntity::new(ug.clone(), Kind::UgOut, after.x, after.y, d) };
        let gone = self.at.remove(&t).unwrap();
        // The belt's place in the list goes to the heat pipe that replaces it (it stays, whatever pruning says).
        self.ents[gone] = PlacedEntity::new(gc::HEAT_PIPE, Kind::HeatPipe, t.x, t.y, Dir::N);
        self.crossings.insert(t);
        self.locked.extend((-2..=2).map(|k| t.step(d, k)));
        self.spans.entry((ug, d.axis())).or_default().extend([before, t, after]);
    }
}

/// The heat tree as it grows: its tiles in the order they joined, and which entities they warm.
struct Tree<'b> {
    tiles: IndexSet<Tile>,
    warm: Vec<bool>,
    beside: &'b HashMap<Tile, Vec<usize>>,
}

impl Tree<'_> {
    fn add(&mut self, t: Tile) {
        self.tiles.insert(t);
        if let Some(l) = self.beside.get(&t) {
            for &i in l {
                self.warm[i] = true;
            }
        }
    }

    // Seed runs (the lattice): joined whole once a run reaches one of their tiles.
    fn add_seed_run(&mut self, t0: Tile, seed_free: &IndexSet<Tile>) {
        let mut q = VecDeque::from([t0]);
        let mut seen = HashSet::from([t0]);
        while let Some(t) = q.pop_front() {
            self.add(t);
            for d in Dir::ALL {
                let n = t + d;
                if seed_free.contains(&n) && seen.insert(n) {
                    q.push_back(n);
                }
            }
        }
    }
}

/// Heat pipes for [entities] in a [w] x [h] box, the port on one of [port_tiles] (ring tiles outside the box), then a
/// tree over free box tiles (and the ring, with [ring]) and crossable belt runs. [max_ports]: most heat ports the
/// network may use (more join areas a single tree cannot reach: belts and ports wall them off). [seeds]: tiles that
/// are heat pipes whatever else (a lattice laid first): each of their runs joins the network as a whole.
#[allow(clippy::too_many_arguments)]
pub fn place_heat_pipes(
    entities: &[PlacedEntity],
    w: i32,
    h: i32,
    port_tiles: &[Tile],
    poles: bool,
    ring: bool,
    max_ports: i32,
    seeds: &IndexSet<Tile>,
) -> HeatResult {
    let g = game();
    let ents: Vec<PlacedEntity> = entities.to_vec();
    let mut at: HashMap<Tile, usize> = HashMap::new();
    // Heat pipes already laid (a block's own network, in a factory of blocks) join the tree like seeds.
    let laid: IndexSet<Tile> = ents.iter().filter(|e| e.kind == Kind::HeatPipe).map(|e| e.tile()).collect();
    for (i, e) in ents.iter().enumerate() {
        if e.kind != Kind::HeatPipe {
            for t in e.rect().iter_tiles() {
                at.insert(t, i);
            }
        }
    }
    let needs: Vec<PlacedEntity> = ents.iter().filter(|e| needs_heat(e, poles)).cloned().collect();
    // Entities beside each tile.
    let mut beside: HashMap<Tile, Vec<usize>> = HashMap::new();
    for (i, e) in needs.iter().enumerate() {
        for t in edge_neighbours(e) {
            beside.entry(t).or_default().push(i);
        }
    }
    let mut touched: HashSet<Tile> = HashSet::new();
    for e in ents.iter().filter(|e| e.kind == Kind::Inserter) {
        touched.insert(e.pickup_tile_in(&g));
        touched.insert(e.drop_tile_in(&g));
    }
    let mut spans: HashMap<(String, i32), HashSet<Tile>> = HashMap::new();
    for e in ents.iter().filter(|e| e.kind == Kind::UgIn) {
        let Some(gap) = g.tier_of_entity(&e.name).map(|t| t.max_underground_gap) else { continue };
        for j in 1..=gap + 1 {
            let Some(o) = at.get(&e.tile().step(e.dir, j)).map(|&i| &ents[i]) else { continue };
            if o.name == e.name && o.kind == Kind::UgOut && o.dir == e.dir {
                let s = spans.entry((e.name.clone(), e.dir.axis())).or_default();
                for k in 0..=j {
                    s.insert(e.tile().step(e.dir, k));
                }
                break;
            }
        }
    }
    let mut ground = Ground {
        g: g.clone(),
        w,
        h,
        ring,
        ents,
        at,
        touched,
        spans,
        locked: HashSet::new(),
        crossings: HashSet::new(),
    };
    let mut tree = Tree { tiles: IndexSet::new(), warm: vec![false; needs.len()], beside: &beside };

    // The port: a free ring tile whose box neighbour is free; the one whose box tile warms the most first.
    let mut port: Option<Tile> = None;
    let mut port_score = 0;
    for &p in port_tiles {
        if ground.at.contains_key(&p) || !Dir::ALL.into_iter().any(|d| ground.free(p + d)) {
            continue;
        }
        let score = Dir::ALL
            .into_iter()
            .filter(|d| ground.free(p + *d))
            .map(|d| beside.get(&(p + d)).map(|l| l.len()).unwrap_or(0))
            .max()
            .unwrap();
        if port.is_none() || score > port_score {
            port = Some(p);
            port_score = score;
        }
    }
    let Some(port) = port else {
        return HeatResult { ok: false, entities: ground.ents, pipes: Vec::new(), ports: Vec::new(), cold: needs };
    };
    tree.add(port);
    let mut ports = vec![port];
    let port_set: HashSet<Tile> = port_tiles.iter().copied().collect();

    // Seed runs (the lattice): joined whole once a run reaches one of their tiles.
    let mut seeds_laid: IndexSet<Tile> = seeds.clone();
    seeds_laid.extend(laid.iter().copied());
    let seed_free: IndexSet<Tile> = seeds_laid.into_iter().filter(|t| ground.free(*t)).collect();
    let joined: Vec<Tile> = seed_free
        .iter()
        .copied()
        .filter(|s| tree.tiles.contains(s) || Dir::ALL.into_iter().any(|d| tree.tiles.contains(&(*s + d))))
        .collect();
    for s in joined {
        if !tree.tiles.contains(&s) {
            tree.add_seed_run(s, &seed_free);
        }
    }
    loop {
        let mut cold_targets: HashSet<Tile> = HashSet::new();
        for i in (0..needs.len()).filter(|&i| !tree.warm[i]) {
            for t in edge_neighbours(&needs[i]) {
                if ground.free(t) || ground.crossable(t) {
                    cold_targets.insert(t);
                }
            }
        }
        for t in seed_free.iter() {
            if !tree.tiles.contains(t) {
                cold_targets.insert(*t);
            }
        }
        if cold_targets.is_empty() {
            break;
        }
        // Cheapest run from the whole tree over free tiles (1) and crossable belts (CROSS_COST) to a tile beside
        // something cold.
        let mut dist: HashMap<Tile, i32> = HashMap::new();
        let mut prev: HashMap<Tile, Option<Tile>> = HashMap::new();
        // Min-heap on (cost, push order): of equally cheap tiles the one pushed first comes out first.
        let mut pq: BinaryHeap<Reverse<(i32, u32, Tile)>> = BinaryHeap::new();
        let mut pushed = 0u32;
        let mut push = |pq: &mut BinaryHeap<Reverse<(i32, u32, Tile)>>, cost: i32, t: Tile| {
            pq.push(Reverse((cost, pushed, t)));
            pushed += 1;
        };
        for &t in &tree.tiles {
            dist.insert(t, 0);
            prev.insert(t, None);
            push(&mut pq, 0, t);
        }
        // Another port may start a run, at a price, while the network has fewer than maxPorts.
        if (ports.len() as i32) < max_ports {
            for &p in port_tiles {
                if !tree.tiles.contains(&p)
                    && !ground.at.contains_key(&p)
                    && dist.get(&p).copied().unwrap_or(i32::MAX) > NEW_PORT_COST
                {
                    dist.insert(p, NEW_PORT_COST);
                    prev.insert(p, None);
                    push(&mut pq, NEW_PORT_COST, p);
                }
            }
        }
        let mut hit: Option<Tile> = None;
        while let Some(Reverse((dc, _, c))) = pq.pop() {
            if dc > dist.get(&c).copied().unwrap_or(i32::MAX) {
                continue;
            }
            if cold_targets.contains(&c) && !tree.tiles.contains(&c) {
                hit = Some(c);
                break;
            }
            for d in Dir::ALL {
                let n = c + d;
                let step = if ground.free(n) {
                    1
                } else if ground.crossable(n) {
                    CROSS_COST
                } else {
                    continue;
                };
                let nd = dc + step;
                if nd < dist.get(&n).copied().unwrap_or(i32::MAX) {
                    dist.insert(n, nd);
                    prev.insert(n, Some(c));
                    push(&mut pq, nd, n);
                }
            }
        }
        let Some(hit) = hit else { break };
        let mut path: Vec<Tile> = Vec::new();
        let mut c = Some(hit);
        while let Some(t) = c.filter(|t| !tree.tiles.contains(t)) {
            path.push(t);
            c = prev.get(&t).copied().flatten();
        }
        // A run that starts at a new port.
        if let Some(&last) = path.last() {
            if port_set.contains(&last) && prev.get(&last).copied().flatten().is_none() && !tree.tiles.contains(&last) {
                ports.push(last);
            }
        }
        // Crossings first (they change which tiles are free), then the pipes.
        let mut ok = true;
        for &t in &path {
            if !ground.free(t) {
                if ground.crossable(t) {
                    ground.cross(t);
                } else {
                    ok = false;
                }
            }
        }
        if !ok {
            break;
        }
        for &t in &path {
            tree.add(t);
        }
        for &t in path.iter().filter(|t| seed_free.contains(*t)) {
            tree.add_seed_run(t, &seed_free);
        }
    }

    // Prune leaves that warm nothing only they warm.
    let mut pruned = true;
    while pruned {
        pruned = false;
        let snapshot: Vec<Tile> = tree.tiles.iter().copied().collect();
        for t in snapshot {
            if ports.contains(&t) || ground.crossings.contains(&t) || seed_free.contains(&t) {
                continue;
            }
            let degree = Dir::ALL.into_iter().filter(|d| tree.tiles.contains(&(t + *d))).count();
            if degree > 1 {
                continue;
            }
            let warms: &[usize] = beside.get(&t).map(|l| l.as_slice()).unwrap_or(&[]);
            if warms.iter().all(|&i| edge_neighbours(&needs[i]).iter().any(|n| *n != t && tree.tiles.contains(n))) {
                tree.tiles.shift_remove(&t);
                pruned = true;
            }
        }
    }
    let mut warm_now = vec![false; needs.len()];
    for t in &tree.tiles {
        if let Some(l) = beside.get(t) {
            for &i in l {
                warm_now[i] = true;
            }
        }
    }
    // Underground ends made by crossings need heat like the belts they replaced (same tiles, so the same neighbours);
    // a belt that became a heat pipe needs none.
    let cold: Vec<PlacedEntity> = (0..needs.len())
        .filter(|&i| !warm_now[i] && !ground.crossings.contains(&needs[i].tile()))
        .map(|i| needs[i].clone())
        .collect();
    let pipes: Vec<PlacedEntity> = tree
        .tiles
        .iter()
        .filter(|t| !ground.crossings.contains(t) && !laid.contains(*t))
        .map(|t| PlacedEntity::new(gc::HEAT_PIPE, Kind::HeatPipe, t.x, t.y, Dir::N))
        .collect();
    HeatResult { ok: cold.is_empty(), entities: ground.ents, pipes, ports, cold }
}
