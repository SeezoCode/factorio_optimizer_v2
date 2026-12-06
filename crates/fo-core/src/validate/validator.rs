//! The validator; port of src/main/kotlin/validate/Validator.kt. Re-derives belts, items, rates, power and fluids from
//! the entity list alone, so a router bug cannot hide itself. Net ids on entities are used only in messages.
//!
//! Where an iteration order decides a result (the order edges go into a max flow, and so which of several maximum
//! flows it finds; the order of errors and of items in messages), it is fixed: maps keyed by entity index iterate in
//! index order (`BTreeMap`, `BTreeSet`), the others in the order their keys came (`IndexMap`, `IndexSet`) or sorted.
//! Lookup-only maps are `HashMap`s.
//!
//! The rate walk follows belts recursively up to 4000 deep: run it on a thread with a large stack (a few MB) for big
//! layouts.

use super::max_flow::MaxFlow;
use super::spec::*;
use crate::data::game_constants::{self as gc, Flow, GameTables};
use crate::data::game_name;
use crate::geom::{Dir, Kind, Layout, PlacedEntity, Rect, Tile};
use crate::place::{connections_of, ConnTile};
use crate::plan::in_beacon_range;
use crate::plan::model::SUSHI_BELT;
use crate::power::heat::{edge_neighbours, needs_heat};
use crate::util::fmt::fixed;
use crate::util::{jmax, jmin, kotlin_list, ksum};
use indexmap::{IndexMap, IndexSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

/// Every error [layout] has against [spec], each once, in the order the checks find them.
pub fn validate(layout: &Layout, spec: &ValidationSpec) -> Vec<ValidationError> {
    Validator::new(layout, spec, spec.spoilage).run()
}

/// Gleba: the belt ends of [layout] where spoilage would collect without a drain (the validator's own reading, with
/// the spoilage checks on).
pub fn spoilage_ends(layout: &Layout, spec: &ValidationSpec) -> Vec<StuckEnd> {
    let v = Validator::new(layout, spec, true);
    v.run();
    v.stuck.into_inner()
}

fn opt(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("null")
}
fn opt_i(v: Option<i32>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "null".into())
}
fn fmt2(d: f64) -> String {
    fixed(d, 2)
}
fn sorted<'x, I: IntoIterator<Item = &'x String>>(items: I) -> Vec<String> {
    let mut v: Vec<String> = items.into_iter().cloned().collect();
    v.sort();
    v
}
fn add_all(to: &mut IndexSet<String>, from: &IndexSet<String>) -> bool {
    let mut changed = false;
    for x in from {
        if to.insert(x.clone()) {
            changed = true;
        }
    }
    changed
}
fn two() -> [IndexSet<String>; 2] {
    [IndexSet::new(), IndexSet::new()]
}

/// Does belt-family [f] take items pushed into it travelling in direction [d]? A belt or underground entrance from
/// anywhere but its front, an underground exit from its sides only (its back is underground, its front faces away),
/// a splitter only from behind.
pub fn belt_accepts(f: &PlacedEntity, d: Dir) -> bool {
    match f.kind {
        Kind::Belt | Kind::UgIn => d != f.dir.opposite(),
        Kind::UgOut => d.axis() != f.dir.axis(),
        Kind::Splitter => d == f.dir,
        _ => false,
    }
}

/// The belt graph: successors and feeders of each belt-family entity, and the items on each and on each lane (0 left,
/// 1 right of its heading).
struct Belts {
    next: BTreeMap<usize, Vec<usize>>,
    prev: BTreeMap<usize, Vec<usize>>,
    items: BTreeMap<usize, IndexSet<String>>,
    lane_items: BTreeMap<usize, [IndexSet<String>; 2]>,
    injected_lane: BTreeMap<usize, [IndexSet<String>; 2]>,
}

impl Belts {
    /// The single item on a belt entity, if exactly one.
    fn item_on(&self, i: usize) -> Option<String> {
        self.items.get(&i).and_then(|s| if s.len() == 1 { s.first().cloned() } else { None })
    }
    fn has(&self, i: usize, item: &str) -> bool {
        self.items.get(&i).is_some_and(|s| s.contains(item))
    }
    /// Lanes of entity [i] that carry [item] (bit 0 left, bit 1 right).
    fn lanes_with(&self, i: usize, item: &str) -> i32 {
        match self.lane_items.get(&i) {
            None => 0,
            Some(l) => (if l[0].contains(item) { 1 } else { 0 }) | (if l[1].contains(item) { 2 } else { 0 }),
        }
    }
    fn next_of(&self, i: usize) -> &[usize] {
        self.next.get(&i).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

/// A max-flow route: [flow] items/s of [item] dropped on belt [from] taken at belt [to] (a pickup or an output port).
#[derive(Clone, Debug)]
struct Route {
    from: usize,
    to: usize,
    item: String,
    edge: usize,
    flow: f64,
}

/// A machine's draw of an item from belts: what it still needs after direct insertion ([quota]), the inserters that
/// may serve it, and what it takes running flat out ([full]).
struct Draw {
    item: String,
    quota: f64,
    pickups: Vec<usize>,
    full: f64,
}

/// (item, items/s, consumer inserters that may serve it).
type DrawRow = (String, f64, Vec<usize>);
/// (item, items/s, belt).
type OutRow = (String, f64, usize);
type Key = (usize, String);
/// Belts reachable from a belt (see [Validator::downstream]).
type Reach = Rc<HashSet<usize>>;

struct Validator<'s, 'a> {
    layout: &'s Layout,
    spec: &'s ValidationSpec<'a>,
    g: Arc<GameTables>,
    ents: &'s [PlacedEntity],
    at: HashMap<Tile, usize>,
    /// Pickup and drop tiles of inserters (the entity's own tile for anything else).
    pick: Vec<Tile>,
    drop: Vec<Tile>,
    /// What each machine should do ([ValidationSpec::machines], else its recipe's facts).
    info: Vec<Option<MachineSpec>>,
    spoilage: bool,
    spoil_results: HashSet<&'static str>,
    /// Circuit wires by colour (red, green): entity -> entities wired to it.
    circuit_adj: [HashMap<usize, Vec<usize>>; 2],
    errors: RefCell<Vec<ValidationError>>,
    /// The routes the last max flow of [Validator::allocate_producers] found that carry anything.
    routes: RefCell<Vec<Route>>,
    /// Belts an item dropped on a belt can reach (none: any item), by belt and item.
    reach: RefCell<HashMap<(usize, Option<String>), Reach>>,
    stuck: RefCell<Vec<StuckEnd>>,
}

impl<'s, 'a> Validator<'s, 'a> {
    fn new(layout: &'s Layout, spec: &'s ValidationSpec<'a>, spoilage: bool) -> Self {
        let g = gc::game();
        let ents = layout.entities.as_slice();
        let mut errors = Vec::new();
        // ---- 1. overlap and bounds ----
        let bx = Rect::new(0, 0, layout.w, layout.h);
        let mut at: HashMap<Tile, usize> = HashMap::new();
        let ring = spec.pole_ring;
        for (i, e) in ents.iter().enumerate() {
            for t in e.rect().iter_tiles() {
                if let Some(prev) = at.insert(t, i) {
                    errors.push(ValidationError {
                        type_: ErrorType::Overlap,
                        tile: t,
                        message: format!("{} and {} share a tile", ents[prev].name, e.name),
                    });
                }
                let inside = bx.contains(t);
                let in_ring = e.kind == Kind::Pole
                    && ring > 0
                    && t.x >= -ring
                    && t.y >= -ring
                    && t.x < layout.w + ring
                    && t.y < layout.h + ring;
                if !inside && !in_ring && !spec.outside_allowed.contains(&t) {
                    errors.push(ValidationError {
                        type_: ErrorType::OutOfBounds,
                        tile: t,
                        message: format!("{} lies outside the box", e.name),
                    });
                }
            }
        }
        let (pick, drop): (Vec<Tile>, Vec<Tile>) = ents
            .iter()
            .map(|e| {
                if e.kind == Kind::Inserter {
                    (e.pickup_tile_in(&g), e.drop_tile_in(&g))
                } else {
                    (e.tile(), e.tile())
                }
            })
            .unzip();
        let info = ents
            .iter()
            .map(|e| {
                if e.kind != Kind::Machine {
                    return None;
                }
                spec.machines
                    .get(&e.tile())
                    .cloned()
                    .or_else(|| e.recipe.as_ref().and_then(|r| (spec.recipe_info)(r, Some(&e.name))))
            })
            .collect();
        let mut circuit_adj = [HashMap::new(), HashMap::new()];
        for (k, colour) in [gc::WIRE_RED, gc::WIRE_GREEN].iter().enumerate() {
            let adj: &mut HashMap<usize, Vec<usize>> = &mut circuit_adj[k];
            for (a, b, c) in &layout.circuit_wires {
                if c == colour {
                    adj.entry(*a).or_default().push(*b);
                    adj.entry(*b).or_default().push(*a);
                }
            }
        }
        Validator {
            layout,
            spec,
            g,
            ents,
            at,
            pick,
            drop,
            info,
            spoilage,
            spoil_results: gc::SPOILS.iter().filter_map(|s| s.1).collect(),
            circuit_adj,
            errors: RefCell::new(errors),
            routes: RefCell::new(vec![]),
            reach: RefCell::new(HashMap::new()),
            stuck: RefCell::new(vec![]),
        }
    }

    fn run(&self) -> Vec<ValidationError> {
        self.check_machines();
        let pairs = self.pair_undergrounds();
        let mut belts = self.belt_graph(&pairs);
        self.check_inserter_ends();
        self.propagate_items(&mut belts);
        self.check_inserter_items(&belts);
        self.check_sushi(&belts);
        self.check_deadlocks(&belts);
        self.check_outputs(&belts);
        if self.spec.check_rates {
            self.check_rates(&belts);
        } else {
            self.check_reachability_only(&belts);
        }
        self.check_power();
        self.check_beacons();
        self.check_fluids();
        self.check_heat();
        if self.spoilage {
            self.check_spoilage(&belts);
        }
        let mut seen = HashSet::new();
        self.errors.borrow().iter().filter(|e| seen.insert((*e).clone())).cloned().collect()
    }

    fn err(&self, type_: ErrorType, tile: Tile, message: String) {
        self.errors.borrow_mut().push(ValidationError { type_, tile, message });
    }
    fn index_at(&self, t: Tile) -> Option<usize> {
        self.at.get(&t).copied()
    }
    fn entity_at(&self, t: Tile) -> Option<&'s PlacedEntity> {
        self.index_at(t).map(|i| &self.ents[i])
    }
    fn info(&self, i: usize) -> Option<&MachineSpec> {
        self.info[i].as_ref()
    }
    fn pick_idx(&self, i: usize) -> Option<usize> {
        self.index_at(self.pick[i])
    }
    fn drop_idx(&self, i: usize) -> Option<usize> {
        self.index_at(self.drop[i])
    }
    fn kind_at(&self, i: Option<usize>) -> Option<Kind> {
        i.map(|i| self.ents[i].kind)
    }

    // ---- machines ----
    fn check_machines(&self) {
        let ents = self.ents;
        for (i, m) in ents.iter().enumerate() {
            if m.kind != Kind::Machine {
                continue;
            }
            if m.recipe.is_none() || self.info(i).is_none() {
                self.err(
                    ErrorType::UnknownRecipe,
                    m.tile(),
                    format!("machine without a known recipe ({})", opt(&m.recipe)),
                );
            }
            // A recycler would put its results onto a belt or into a container in front of its output end.
            if m.name == "recycler" {
                for t in gc::recycler_output_tiles(&m.rect(), m.dir) {
                    if let Some(it) = self.entity_at(t) {
                        if it.kind.belt_family() || it.kind == Kind::Chest || it.kind == Kind::InfinityChest {
                            self.err(
                                ErrorType::Unsupported,
                                t,
                                format!("the recycler at {} would drop its results onto {}", m.tile(), it.name),
                            );
                        }
                    }
                }
            }
            // A machine that puts what it makes onto the tile in front of it (Py's wood processing units): a belt,
            // chest, loader or machine there gets it, wanted or not.
            if let Some(t) = self.g.result_tile(&m.name, m.w, m.h, m.x, m.y, m.dir.ordinal() as i32, m.mirror) {
                if let Some(it) = self.entity_at(t) {
                    if it.kind.belt_family()
                        || matches!(
                            it.kind,
                            Kind::Chest | Kind::InfinityChest | Kind::LoaderIn | Kind::LoaderOut | Kind::Machine
                        )
                    {
                        self.err(
                            ErrorType::Unsupported,
                            t,
                            format!(
                                "{} at {} puts what it makes onto the tile in front of it, where {} stands",
                                m.name,
                                m.tile(),
                                it.name
                            ),
                        );
                    }
                }
            }
        }
        // The game drops an inserter given more filters than it has slots (Py's long-handed inserter has 3).
        for ins in ents.iter() {
            if ins.kind != Kind::Inserter || (ins.item.is_none() && ins.blacklist.is_none() && ins.whitelist.is_none())
            {
                continue;
            }
            let Some(spec) = self.g.inserters.get(&ins.name) else { continue };
            let slots = spec.filter_slots;
            let filters = ins
                .blacklist
                .as_ref()
                .map(|b| b.len())
                .or_else(|| ins.whitelist.as_ref().map(|w| w.len()))
                .unwrap_or(1) as i32;
            if filters > slots {
                self.err(
                    ErrorType::Unsupported,
                    ins.tile(),
                    format!("{} has {} filters but {} filter slots: the game leaves it out", ins.name, filters, slots),
                );
            }
        }
    }

    // ---- 3. underground pairing, simulated with the game's nearest-same-axis rule ----
    /// entrance index -> exit index
    fn pair_undergrounds(&self) -> HashMap<usize, usize> {
        let ents = self.ents;
        let mut pairs = HashMap::new();
        let mut paired_exits = HashSet::new();
        for (i, e) in ents.iter().enumerate() {
            if e.kind != Kind::UgIn {
                continue;
            }
            let tier = self.g.tier_of_entity(&e.name).expect("an underground belt's tier");
            let mut found = None;
            for j in 1..=tier.max_underground_gap + 1 {
                let t = e.tile().step(e.dir, j);
                let Some(k) = self.index_at(t) else { continue };
                let o = &ents[k];
                if o.name != e.name || o.dir.axis() != e.dir.axis() {
                    continue;
                }
                if o.kind == Kind::UgOut && o.dir == e.dir {
                    found = Some(k);
                }
                break;
            }
            match found {
                None => self.err(
                    ErrorType::UgUnpaired,
                    e.tile(),
                    format!("underground entrance has no exit within reach (net {})", opt_i(e.net)),
                ),
                Some(k) => {
                    pairs.insert(i, k);
                    paired_exits.insert(k);
                }
            }
        }
        for (i, e) in ents.iter().enumerate() {
            if e.kind == Kind::UgOut && !paired_exits.contains(&i) {
                self.err(
                    ErrorType::UgUnpaired,
                    e.tile(),
                    format!("underground exit has no entrance (net {})", opt_i(e.net)),
                );
            }
        }
        pairs
    }

    // ---- 2. belt graph ----
    /// Does belt-family [f] take items pushed into it travelling in direction [d]? (See [belt_accepts].)
    fn accepts(f: &PlacedEntity, d: Dir) -> bool {
        belt_accepts(f, d)
    }

    fn belt_graph(&self, ug_pairs: &HashMap<usize, usize>) -> Belts {
        let ents = self.ents;
        let mut next: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut prev: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (i, e) in ents.iter().enumerate() {
            if !e.kind.belt_family() {
                continue;
            }
            let succs: Vec<usize> = match e.kind {
                Kind::UgIn => ug_pairs.get(&i).copied().into_iter().collect(),
                Kind::Splitter => {
                    let mut v: IndexSet<usize> = IndexSet::new();
                    for t in e.rect().iter_tiles() {
                        if let Some(k) = self.index_at(t + e.dir) {
                            if k != i && Self::accepts(&ents[k], e.dir) {
                                v.insert(k);
                            }
                        }
                    }
                    v.into_iter().collect()
                }
                _ => e
                    .output_tile()
                    .and_then(|t| self.index_at(t))
                    .filter(|k| Self::accepts(&ents[*k], e.dir))
                    .into_iter()
                    .collect(),
            };
            for succ in succs {
                next.entry(i).or_default().push(succ);
                prev.entry(succ).or_default().push(i);
            }
        }
        Belts { next, prev, items: BTreeMap::new(), lane_items: BTreeMap::new(), injected_lane: BTreeMap::new() }
    }

    /// Puts [item] onto entity [i]: on [lane] (0 left, 1 right), or both lanes for -1.
    fn inject(b: &mut Belts, i: usize, item: &str, lane: i32) {
        let l = b.injected_lane.entry(i).or_insert_with(two);
        if lane != 1 {
            l[0].insert(item.to_string());
        }
        if lane != 0 {
            l[1].insert(item.to_string());
        }
    }

    /// Items arriving on [lane] of entity [i]: from its feeders, and injected there.
    fn arriving(&self, b: &Belts, i: usize, lane: i32) -> Vec<IndexSet<String>> {
        let mut out = Vec::new();
        if let Some(ps) = b.prev.get(&i) {
            for &p in ps {
                let (to_l, to_r) = self.lane_into(&self.ents[p], &self.ents[i], &b.prev);
                let mut s = IndexSet::new();
                if let Some(pl) = b.lane_items.get(&p) {
                    if to_l == lane {
                        s.extend(pl[0].iter().cloned());
                    }
                    if to_r == lane {
                        s.extend(pl[1].iter().cloned());
                    }
                }
                out.push(s);
            }
        }
        out.push(b.injected_lane.get(&i).map(|l| l[lane as usize].clone()).unwrap_or_default());
        out
    }

    fn propagate_items(&self, b: &mut Belts) {
        let ents = self.ents;
        for s in self.spec.sources.iter().filter(|s| !s.fluid) {
            match self.index_at(s.tile) {
                Some(i) if ents[i].kind.belt_family() => Self::inject(b, i, &s.item, s.lane),
                _ => self.err(ErrorType::Unreachable, s.tile, format!("source of {} has no belt", s.item)),
            }
        }
        for (k, e) in ents.iter().enumerate() {
            if e.kind != Kind::Inserter {
                continue;
            }
            let Some(d) = self.drop_idx(k) else { continue };
            if ents[d].kind != Kind::Belt {
                continue;
            }
            if let Some(it) = self.carried_by_inserter(k, None) {
                let lane = self.drop_lane(k, d, &b.prev);
                Self::inject(b, d, &it, lane);
            }
        }
        // Fixpoint: items flow downstream along next, lane by lane.
        let mut queue = VecDeque::new();
        let injected: Vec<(usize, [IndexSet<String>; 2])> =
            b.injected_lane.iter().map(|(i, l)| (*i, l.clone())).collect();
        for (i, l) in injected {
            let t = b.lane_items.entry(i).or_insert_with(two);
            t[0].extend(l[0].iter().cloned());
            t[1].extend(l[1].iter().cloned());
            queue.push_back(i);
        }
        while let Some(i) = queue.pop_front() {
            let src = b.lane_items.get(&i).unwrap().clone();
            let nexts = b.next_of(i).to_vec();
            for n in nexts {
                let (to_l, to_r) = self.lane_into(&ents[i], &ents[n], &b.prev);
                let t = b.lane_items.entry(n).or_insert_with(two);
                let a = to_l >= 0 && add_all(&mut t[to_l as usize], &src[0]);
                let c = to_r >= 0 && add_all(&mut t[to_r as usize], &src[1]);
                if a || c {
                    queue.push_back(n);
                }
            }
        }
        let all: Vec<(usize, IndexSet<String>)> = b
            .lane_items
            .iter()
            .map(|(i, l)| {
                let mut s = l[0].clone();
                s.extend(l[1].iter().cloned());
                (*i, s)
            })
            .collect();
        for (i, s) in all {
            b.items.insert(i, s);
        }
        // An inserter putting its item onto a lane that already carries something else.
        for (k, e) in ents.iter().enumerate() {
            if e.kind != Kind::Inserter {
                continue;
            }
            let Some(d) = self.drop_idx(k) else { continue };
            if ents[d].kind != Kind::Belt {
                continue;
            }
            let Some(mine) = self.carried_by_inserter(k, None) else { continue };
            let lane = self.drop_lane(k, d, &b.prev);
            let mut there: IndexSet<String> = IndexSet::new();
            for s in self.arriving(b, d, lane) {
                there.extend(s);
            }
            if there.iter().any(|x| *x != mine) {
                self.err(
                    ErrorType::InserterWrongItem,
                    e.tile(),
                    format!("{} drops {} onto a lane of {}", e.name, mine, kotlin_list(sorted(&there))),
                );
            }
        }
        self.check_shapes(b);
        // Report merge points: a lane carrying several items where no single input already did. Two items on the
        // two lanes of one belt are fine (lanes move independently).
        for (i, l) in b.lane_items.iter() {
            for lane in 0..2 {
                let set = &l[lane];
                if set.len() <= 1 {
                    continue;
                }
                let injected_many = b.injected_lane.get(i).map(|x| x[lane].len()).unwrap_or(0) > 1;
                if injected_many || !self.arriving(b, *i, lane as i32).iter().any(|a| set.iter().all(|x| a.contains(x)))
                {
                    self.err(
                        ErrorType::Contamination,
                        ents[*i].tile(),
                        format!("items {} meet on one lane (net {})", kotlin_list(sorted(set)), opt_i(ents[*i].net)),
                    );
                }
            }
        }
    }

    /// Connected belt chains: entity index -> a representative of its chain.
    fn components(&self, b: &Belts) -> HashMap<usize, usize> {
        let mut parent: HashMap<usize, usize> = HashMap::new();
        fn find(parent: &mut HashMap<usize, usize>, x: usize) -> usize {
            let mut a = x;
            loop {
                let p = *parent.entry(a).or_insert(a);
                if p == a {
                    return a;
                }
                a = p;
            }
        }
        for (i, e) in self.ents.iter().enumerate() {
            if e.kind.belt_family() {
                find(&mut parent, i);
            }
        }
        let nexts: Vec<(usize, Vec<usize>)> = b.next.iter().map(|(k, v)| (*k, v.clone())).collect();
        for (a, bs) in nexts {
            for bb in bs {
                let ra = find(&mut parent, a);
                let rb = find(&mut parent, bb);
                if ra != rb {
                    parent.insert(ra, rb);
                }
            }
        }
        let keys: Vec<usize> = parent.keys().copied().collect();
        keys.into_iter().map(|k| (k, find(&mut parent, k))).collect()
    }

    /// Belt shape follows its feeders: a rear feeder makes it straight; else exactly one side feeder makes it a
    /// curve. When net ids are known, report belts whose shape a feeder from another net changes.
    fn check_shapes(&self, b: &Belts) {
        let ents = self.ents;
        // None: straight; Some(d): a curve fed heading d.
        let shape = |e: &PlacedEntity, feeders: &[usize]| -> Option<Dir> {
            let dirs: Vec<Dir> = feeders.iter().map(|f| ents[*f].dir).collect();
            if dirs.contains(&e.dir) {
                None
            } else if dirs.len() == 1 {
                Some(dirs[0])
            } else {
                None
            }
        };
        for (i, feeders) in b.prev.iter() {
            let e = &ents[*i];
            if e.kind != Kind::Belt || e.net.is_none() || feeders.iter().any(|f| ents[*f].net.is_none()) {
                continue;
            }
            let own: Vec<usize> = feeders.iter().copied().filter(|f| ents[*f].net == e.net).collect();
            if own.len() == feeders.len() {
                continue;
            }
            if shape(e, &own) != shape(e, feeders) {
                let f = &ents[*feeders.iter().find(|x| ents[**x].net != e.net).unwrap()];
                self.err(
                    ErrorType::ShapeChanged,
                    e.tile(),
                    format!(
                        "a belt of net {} ({} {} at {}{}) changes the shape of net {}'s belt (heading {}, fed by {} of its own)",
                        opt_i(f.net),
                        f.kind.name().to_lowercase(),
                        f.dir,
                        f.tile(),
                        f.item.as_ref().map(|x| format!(" {}", x)).unwrap_or_default(),
                        opt_i(e.net),
                        e.dir,
                        own.len()
                    ),
                );
            }
        }
    }

    /// What inserter [k] moves, judged from its pickup tile alone.
    fn carried_by_inserter(&self, k: usize, belts: Option<&Belts>) -> Option<String> {
        let p = self.pick_idx(k)?;
        let src = &self.ents[p];
        match src.kind {
            Kind::Machine => self.info(p).map(|mi| self.takes(&self.ents[k], mi)),
            Kind::InfinityChest | Kind::Chest => src.item.clone(),
            Kind::Belt | Kind::Splitter => belts.and_then(|b| b.item_on(p)),
            _ => None,
        }
    }

    /// What inserter [k] takes out of a machine: its filter, else the machine's product.
    fn machine_output(&self, k: usize) -> Option<String> {
        let p = self.pick_idx(k)?;
        if self.ents[p].kind != Kind::Machine {
            return None;
        }
        self.info(p).map(|mi| self.takes(&self.ents[k], mi))
    }

    /// The one product [ins] takes out of a machine of [mi]: its filter; with a blacklist the one product it leaves in
    /// (a group of items leaving on a mixed belt counts as one); else the machine's product.
    fn takes(&self, ins: &PlacedEntity, mi: &MachineSpec) -> String {
        let alias = |x: &String| mi.filter_aliases.get(x).cloned().unwrap_or_else(|| x.clone());
        if let Some(it) = &ins.item {
            return alias(it);
        }
        if let Some(wl) = &ins.whitelist {
            let v: IndexSet<String> = wl.iter().map(alias).collect();
            if v.len() == 1 {
                return v[0].clone();
            }
        }
        if let Some(bl) = &ins.blacklist {
            let outs = mi.outputs();
            let v: Vec<&String> = outs.keys().filter(|k| !bl.contains(k)).collect();
            if v.len() == 1 {
                return v[0].clone();
            }
        }
        mi.product.clone()
    }

    // ---- 5. inserter ends ----
    fn check_inserter_ends(&self) {
        let ents = self.ents;
        for (k, ins) in ents.iter().enumerate() {
            if ins.kind != Kind::Inserter {
                continue;
            }
            let pick = self.entity_at(self.pick[k]);
            let drop = self.entity_at(self.drop[k]);
            // A splitter is a pickup too: the dead-end splitter trick takes items off a splitter half whose output
            // leads nowhere (B14).
            let ok_pick = pick.is_some_and(|p| {
                matches!(p.kind, Kind::Belt | Kind::Splitter | Kind::Machine | Kind::Chest | Kind::InfinityChest)
            });
            let ok_drop =
                drop.is_some_and(|d| matches!(d.kind, Kind::Belt | Kind::Machine | Kind::Chest | Kind::InfinityChest));
            if !ok_pick {
                self.err(
                    ErrorType::InserterBadPickup,
                    ins.tile(),
                    format!(
                        "{} picks from {} at {}",
                        ins.name,
                        pick.map(|p| p.name.as_str()).unwrap_or("nothing"),
                        self.pick[k]
                    ),
                );
            }
            if !ok_drop {
                self.err(
                    ErrorType::InserterBadDrop,
                    ins.tile(),
                    format!(
                        "{} drops into {} at {}",
                        ins.name,
                        drop.map(|d| d.name.as_str()).unwrap_or("nothing"),
                        self.drop[k]
                    ),
                );
            }
            // Out of a machine with several products, an unfiltered inserter takes all of them.
            if pick.is_some_and(|p| p.kind == Kind::Machine) {
                let p = pick.unwrap();
                let pi = self.pick_idx(k).unwrap();
                if let Some(mi) = self.info(pi) {
                    let outs = mi.outputs();
                    let alias = |x: &String| mi.filter_aliases.get(x).cloned().unwrap_or_else(|| x.clone());
                    let left: Option<Vec<String>> = if let Some(wl) = &ins.whitelist {
                        let v: IndexSet<String> = wl.iter().map(alias).collect();
                        Some(v.into_iter().filter(|x| outs.contains_key(x)).collect())
                    } else {
                        ins.blacklist.as_ref().map(|bl| outs.keys().filter(|x| !bl.contains(x)).cloned().collect())
                    };
                    if ins.item.is_none() && mi.multi_product() && left.as_ref().is_none_or(|l| l.len() != 1) {
                        let shown = match &left {
                            Some(l) => sorted(l),
                            None => sorted(outs.keys()),
                        };
                        self.err(
                            ErrorType::InserterWrongItem,
                            ins.tile(),
                            format!(
                                "{} takes {} out of {}; it needs a filter that leaves one",
                                ins.name,
                                kotlin_list(shown),
                                opt(&p.recipe)
                            ),
                        );
                    }
                    if let Some(it) = &ins.item {
                        if !outs.contains_key(&alias(it)) {
                            self.err(
                                ErrorType::InserterWrongItem,
                                ins.tile(),
                                format!("{} is filtered to {}, which {} does not make", ins.name, it, opt(&p.recipe)),
                            );
                        }
                    }
                }
            }
        }
    }

    /// The sushi belt (config SushiConfig): a machine taking an item off it must pick downstream of every drop of
    /// every machine making that item onto it (the router passes every maker before any user). Everywhere else the
    /// belt's name stands for all its items, so this is where an item taken off before it came aboard shows.
    fn check_sushi(&self, b: &Belts) {
        let ents = self.ents;
        // Inserters putting onto the sushi belt (maker, belt) and taking off it (user, belt).
        let mut drops: Vec<(usize, usize)> = Vec::new();
        let mut picks: Vec<(usize, usize)> = Vec::new();
        for (k, ins) in ents.iter().enumerate() {
            if ins.kind != Kind::Inserter {
                continue;
            }
            let (Some(p), Some(d)) = (self.pick_idx(k), self.drop_idx(k)) else { continue };
            if ents[p].kind == Kind::Machine && ents[d].kind.belt_family() {
                if self.info(p).is_some_and(|m| !m.sushi_makes.is_empty())
                    && self.carried_by_inserter(k, Some(b)).as_deref() == Some(SUSHI_BELT)
                {
                    drops.push((p, d));
                }
            } else if ents[p].kind.belt_family()
                && ents[d].kind == Kind::Machine
                && self.info(d).is_some_and(|m| !m.sushi_takes.is_empty())
                && b.items.get(&p).is_some_and(|on| on.contains(SUSHI_BELT))
            {
                picks.push((d, p));
            }
        }
        if drops.is_empty() {
            return;
        }
        // A loop: no belt of it ends. (One that ends gathers what no machine took at its end and backs up: then no
        // maker can put on what a user is waiting for.)
        let comp = self.components(b);
        let loops: BTreeSet<usize> = drops.iter().map(|&(_, d)| comp[&d]).collect();
        for (i, e) in ents.iter().enumerate() {
            if e.kind.belt_family() && comp.get(&i).is_some_and(|c| loops.contains(c)) && b.next_of(i).is_empty() {
                self.err(
                    ErrorType::Deadlock,
                    e.tile(),
                    "the sushi belt ends here instead of running back into its start: what no machine took piles up \
                     at the end, and once it backs up no maker can put on what a user is waiting for"
                        .to_string(),
                );
            }
        }
        // Every maker gated: its inserter works only while the loop holds fewer than some of its item (a belt of the
        // loop reading all of it on the inserter's network), or one item fills the loop and shuts out the rest.
        for (k, ins) in ents.iter().enumerate() {
            if ins.kind != Kind::Inserter {
                continue;
            }
            let (Some(p), Some(d)) = (self.pick_idx(k), self.drop_idx(k)) else { continue };
            if !drops.contains(&(p, d)) {
                continue;
            }
            let item = self.info(p).and_then(|m| m.sushi_makes.first()).expect("a sushi maker's item");
            let c = comp[&d];
            let gated = ins.circuit.as_ref().is_some_and(|cond| {
                !cond.fluid
                    && cond.signal == *item
                    && cond.comparator == "<"
                    && self
                        .circuit_network_of(k)
                        .iter()
                        .any(|j| ents[*j].read_belt && ents[*j].kind.belt_family() && comp.get(j) == Some(&c))
            });
            if !gated {
                self.err(
                    ErrorType::Deadlock,
                    ins.tile(),
                    format!(
                        "{} puts {} on the sushi loop with no gate (work only while the loop holds fewer than a few): \
                         with its users full it fills the loop, and no other maker can put anything on",
                        opt(&ents[p].recipe),
                        item
                    ),
                );
            }
        }
        let users: IndexSet<usize> = picks.iter().map(|&(m, _)| m).collect();
        for m in users {
            let info = self.info(m).expect("a sushi user's spec");
            for item in &info.sushi_takes {
                let from: Vec<usize> = drops
                    .iter()
                    .filter(|(p, _)| self.info(*p).is_some_and(|pi| pi.sushi_makes.contains(item)))
                    .map(|&(_, d)| d)
                    .collect();
                let aboard = !from.is_empty()
                    && picks.iter().filter(|&&(u, _)| u == m).any(|&(_, belt)| {
                        from.iter().all(|&d| self.downstream(b, d, Some(SUSHI_BELT)).contains(&belt))
                    });
                if !aboard {
                    self.err(
                        ErrorType::Starved,
                        ents[m].tile(),
                        format!(
                            "{} takes {} off the sushi belt where not every machine making it has put it on",
                            opt(&ents[m].recipe),
                            item
                        ),
                    );
                }
            }
        }
    }

    fn check_inserter_items(&self, b: &Belts) {
        let ents = self.ents;
        for (k, ins) in ents.iter().enumerate() {
            if ins.kind != Kind::Inserter {
                continue;
            }
            let Some(pick_idx) = self.pick_idx(k) else { continue };
            let Some(drop_i) = self.drop_idx(k) else { continue };
            let drop = &ents[drop_i];
            let pick = &ents[pick_idx];
            let item = self.carried_by_inserter(k, Some(b));
            match drop.kind {
                Kind::Machine => {
                    let Some(info) = self.info(drop_i) else { continue };
                    if pick.kind == Kind::Belt || pick.kind == Kind::Splitter {
                        let empty = IndexSet::new();
                        let on_belt = b.items.get(&pick_idx).unwrap_or(&empty);
                        if !on_belt.is_empty() && !on_belt.iter().any(|x| info.ingredients.contains(x)) {
                            self.err(
                                ErrorType::InserterWrongItem,
                                ins.tile(),
                                format!(
                                    "{} feeds {} from a belt of {}",
                                    ins.name,
                                    opt(&drop.recipe),
                                    kotlin_list(sorted(on_belt))
                                ),
                            );
                        }
                        // A recycler takes any item: from a belt of several, its inserter must be filtered.
                        if drop.name == "recycler"
                            && on_belt.iter().any(|x| !info.ingredients.contains(x))
                            && ins.item.as_ref().is_none_or(|x| !info.ingredients.contains(x))
                        {
                            self.err(
                                ErrorType::InserterWrongItem,
                                ins.tile(),
                                format!(
                                    "{} feeds a recycler from a belt of {} without a filter",
                                    ins.name,
                                    kotlin_list(sorted(on_belt))
                                ),
                            );
                        }
                    } else if let Some(item) = &item {
                        if !info.ingredients.contains(item) {
                            self.err(
                                ErrorType::InserterWrongItem,
                                ins.tile(),
                                format!(
                                    "{} moves {} into {}, which does not use it",
                                    ins.name,
                                    item,
                                    opt(&drop.recipe)
                                ),
                            );
                        }
                    }
                }
                // (A local sink's inserter takes its by-product off the end of the belt.)
                Kind::Chest
                    if pick.kind != Kind::Machine
                        && !self.is_drain(k)
                        && !self.spec.outputs.iter().any(|o| o.local && o.tile == self.pick[k]) =>
                {
                    self.err(
                        ErrorType::InserterWrongItem,
                        ins.tile(),
                        format!("chest is fed from {}, not a machine", pick.name),
                    );
                }
                _ => {}
            }
        }
    }

    // ---- deadlocks ----
    /// Machines that give back what they take (Py's catalysts), wired so that the game can stop them for good. A
    /// machine stops once its output holds a couple of crafts' worth; when it alone could have emptied the belt its
    /// returns go to, it never starts again.
    /// 1. Per belt chain and item: every machine taking the item from the chain also puts it back there, the chain has
    ///    no other way out (no other user, output port or chest), and something else feeds it too (another machine
    ///    or a port). Once the chain is full, the returns cannot go down.
    /// 2. A machine's own loop (a chain only it puts the item onto and takes it from) while it also gets the item from
    ///    elsewhere: each such inserter must be gated on the loop (works only while the item is under 1 on a circuit
    ///    network with a belt of the loop reading it). Else its returns pile up on the loop and in its output until
    ///    it stops.
    fn check_deadlocks(&self, b: &Belts) {
        #[derive(Default)]
        struct Use {
            puts: BTreeSet<usize>,
            takes: BTreeSet<usize>,
            outside: bool,
            outlet: bool,
        }
        let ents = self.ents;
        let comp = self.components(b);
        let mut uses: BTreeMap<Key, Use> = BTreeMap::new();
        let mut ported: HashSet<usize> = HashSet::new();
        let inserters: Vec<usize> = (0..ents.len()).filter(|i| ents[*i].kind == Kind::Inserter).collect();
        // Items inserter [ins] takes off belt [p] (its filter, else what is on the belt and [into] uses, if given).
        let off_belt = |ins: &PlacedEntity, p: usize, into: Option<&MachineSpec>| -> IndexSet<String> {
            match b.items.get(&p) {
                None => IndexSet::new(),
                Some(on) => on
                    .iter()
                    .filter(|it| {
                        ins.item.as_ref().is_none_or(|x| x == *it) && into.is_none_or(|m| m.ingredients.contains(*it))
                    })
                    .cloned()
                    .collect(),
            }
        };
        for &i in &inserters {
            let ins = &ents[i];
            let (Some(p), Some(d)) = (self.pick_idx(i), self.drop_idx(i)) else { continue };
            if ents[d].kind.belt_family() {
                let c = comp[&d];
                let item = if ents[p].kind.belt_family() { None } else { self.carried_by_inserter(i, Some(b)) };
                match item {
                    None => {
                        if let Some(on) = b.items.get(&d) {
                            for it in on {
                                uses.entry((c, it.clone())).or_default().outside = true;
                            }
                        }
                    }
                    Some(item) if ents[p].kind == Kind::Machine => {
                        uses.entry((c, item)).or_default().puts.insert(p);
                    }
                    Some(item) => uses.entry((c, item)).or_default().outside = true,
                }
            }
            if ents[p].kind.belt_family() {
                let c = comp[&p];
                match ents[d].kind {
                    Kind::Machine => {
                        if let Some(mi) = self.info(d) {
                            for it in off_belt(ins, p, Some(mi)) {
                                uses.entry((c, it)).or_default().takes.insert(d);
                            }
                        }
                    }
                    _ => {
                        for it in off_belt(ins, p, None) {
                            uses.entry((c, it)).or_default().outlet = true;
                        }
                    }
                }
            }
        }
        for s in self.spec.sources.iter().filter(|s| !s.fluid) {
            if let Some(i) = self.index_at(s.tile).filter(|i| ents[*i].kind.belt_family()) {
                uses.entry((comp[&i], s.item.clone())).or_default().outside = true;
            }
        }
        for o in self.spec.outputs.iter().filter(|o| !o.fluid) {
            if let Some(i) = self.index_at(o.tile).filter(|i| ents[*i].kind.belt_family()) {
                uses.entry((comp[&i], o.item.clone())).or_default().outlet = true;
            }
        }
        // Loaders (a test copy's ports) feed or empty the chains beside them.
        for (i, e) in ents.iter().enumerate() {
            if e.kind != Kind::LoaderIn && e.kind != Kind::LoaderOut {
                continue;
            }
            for t in e.rect().iter_tiles() {
                for d in Dir::ALL {
                    if let Some(j) = self.index_at(t + d) {
                        if j != i && ents[j].kind.belt_family() {
                            ported.insert(comp[&j]);
                        }
                    }
                }
            }
        }
        for ((c, item), u) in uses.iter() {
            if ported.contains(c) || u.takes.is_empty() || u.outlet {
                continue;
            }
            if u.puts.is_superset(&u.takes) && (u.puts.len() >= 2 || u.outside) {
                let m = &ents[*u.takes.iter().next().unwrap()];
                self.err(
                    ErrorType::Deadlock,
                    m.tile(),
                    format!(
                        "{} takes {} from a belt it gives it back onto, and only machines giving it back take from that belt, which {} feeds too: once it is full they cannot put their returns down, stand with a full output, and nothing empties it",
                        opt(&m.recipe),
                        item,
                        if u.outside { "something else" } else { "another machine" }
                    ),
                );
                continue;
            }
            if u.outside || u.puts.len() != 1 || u.takes != u.puts {
                continue;
            }
            // Machine m's own loop of item: its other inserters bringing the item must be gated on the loop.
            let m = *u.takes.iter().next().unwrap();
            for &i in &inserters {
                let ins = &ents[i];
                if self.drop_idx(i) != Some(m) {
                    continue;
                }
                let Some(p) = self.pick_idx(i) else { continue };
                if ents[p].kind.belt_family() && comp[&p] == *c {
                    continue;
                }
                let brings = if ents[p].kind.belt_family() {
                    off_belt(ins, p, self.info(m)).contains(item)
                } else {
                    self.carried_by_inserter(i, Some(b)).as_ref() == Some(item)
                };
                if !brings {
                    continue;
                }
                let gated = ins.circuit.as_ref().is_some_and(|cond| {
                    !cond.fluid
                        && cond.signal == *item
                        && cond.comparator == "<"
                        && cond.constant <= 1
                        && self
                            .circuit_network_of(i)
                            .iter()
                            .any(|j| ents[*j].read_belt && ents[*j].kind.belt_family() && comp.get(j) == Some(c))
                });
                if !gated {
                    self.err(
                        ErrorType::Deadlock,
                        ins.tile(),
                        format!(
                            "{} gets {} back on its own loop and also from here, with no gate (work only while the loop is empty): with its input kept full from here, its returns pile up until its output is full and it stops",
                            opt(&ents[m].recipe),
                            item
                        ),
                    );
                }
            }
        }
    }

    // ---- 4 and 6. reachability, prefix condition and rates ----
    fn belt_capacity(&self, e: &PlacedEntity) -> f64 {
        self.g.tier_of_entity(&e.name).map(|t| t.throughput).unwrap_or(f64::MAX)
    }

    fn check_reachability_only(&self, b: &Belts) {
        for (k, ins) in self.ents.iter().enumerate() {
            if ins.kind != Kind::Inserter {
                continue;
            }
            let Some(p) = self.pick_idx(k) else { continue };
            if matches!(self.ents[p].kind, Kind::Belt | Kind::Splitter)
                && b.items.get(&p).is_none_or(|s| s.is_empty())
                && !self.is_drain(k)
            {
                self.err(
                    ErrorType::Unreachable,
                    self.pick[k],
                    format!("{} picks from a belt no item reaches", ins.name),
                );
            }
        }
    }

    fn feeder_is_machine_of(&self, ins: usize, item: &str) -> bool {
        let Some(p) = self.pick_idx(ins) else { return false };
        self.ents[p].kind == Kind::Machine && self.machine_output(ins).as_deref() == Some(item)
    }

    fn feeder_carries(&self, ins: usize, item: &str, b: &Belts) -> bool {
        let Some(p) = self.pick_idx(ins) else { return false };
        let src = &self.ents[p];
        match src.kind {
            Kind::Belt | Kind::Splitter => b.has(p, item),
            Kind::Machine => self.machine_output(ins).as_deref() == Some(item),
            Kind::Chest | Kind::InfinityChest => src.item.as_deref() == Some(item),
            _ => false,
        }
    }

    fn check_rates(&self, b: &Belts) {
        self.check_reachability_only(b);
        let ents = self.ents;
        let inserters: Vec<usize> = (0..ents.len()).filter(|i| ents[*i].kind == Kind::Inserter).collect();
        let from_belt =
            |i: usize| self.kind_at(self.pick_idx(i)).is_some_and(|k| matches!(k, Kind::Belt | Kind::Splitter));
        let to_belt = |i: usize| {
            self.kind_at(self.drop_idx(i))
                .is_some_and(|k| matches!(k, Kind::Belt | Kind::Splitter | Kind::UgIn | Kind::UgOut))
        };
        let mut caps = vec![0.0; ents.len()];
        for &i in &inserters {
            caps[i] = (self.spec.inserter_rate)(&ents[i].name, from_belt(i), to_belt(i));
        }
        let cap = |i: usize| caps[i];

        let machines: Vec<usize> = (0..ents.len()).filter(|i| ents[*i].kind == Kind::Machine).collect();
        let mut out_ins: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut in_ins: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in &inserters {
            if let Some(p) = self.pick_idx(i) {
                out_ins.entry(p).or_default().push(i);
            }
            if let Some(d) = self.drop_idx(i) {
                in_ins.entry(d).or_default().push(i);
            }
        }
        let none: Vec<usize> = Vec::new();
        let outs_of = |m: usize| out_ins.get(&m).unwrap_or(&none);
        let ins_of = |m: usize| in_ins.get(&m).unwrap_or(&none);

        // Output and input inserter capacity per machine; sinks present.
        for &m in &machines {
            let Some(mi) = self.info(m) else { continue };
            let e = &ents[m];
            let outputs = mi.outputs();
            for (item, &rate) in outputs.iter() {
                let out_cap = ksum(
                    outs_of(m).iter().filter(|i| self.machine_output(**i).as_ref() == Some(item)).map(|i| cap(*i)),
                );
                if rate > TINY_RATE && out_cap + 1e-9 < rate {
                    let what = if outputs.len() > 1 { format!("{} ", item) } else { String::new() };
                    self.err(
                        ErrorType::InserterRate,
                        e.tile(),
                        format!(
                            "{} makes {}/s {}but its output inserters move {}/s",
                            opt(&e.recipe),
                            fmt2(rate),
                            what,
                            fmt2(out_cap)
                        ),
                    );
                }
                if mi.sink_of(item) > 1e-9
                    && !outs_of(m).iter().any(|i| {
                        self.machine_output(*i).as_ref() == Some(item)
                            && self.kind_at(self.drop_idx(*i)) == Some(Kind::Chest)
                    })
                {
                    self.err(
                        ErrorType::MissingSink,
                        e.tile(),
                        format!("{} makes {} for the sink but has no output chest for it", opt(&e.recipe), item),
                    );
                }
            }
            // Input inserters against demand. An inserter taking from a shared belt moves whichever of its items the
            // machine is short of, so capacity goes where it is needed: max flow inserter -> item -> demand.
            let feeders = ins_of(m);
            let needs: Vec<(&String, f64)> = mi.demand.iter().map(|(k, v)| (k, *v)).collect();
            let mut g = MaxFlow::new(2 + feeders.len() + needs.len());
            for (k, ins) in feeders.iter().enumerate() {
                g.edge(0, 2 + k, cap(*ins));
            }
            for (j, (item, _)) in needs.iter().enumerate() {
                for (k, ins) in feeders.iter().enumerate() {
                    if self.feeder_carries(*ins, item, b) {
                        g.edge(2 + k, 2 + feeders.len() + j, cap(*ins));
                    }
                }
            }
            let demand_edge: Vec<usize> =
                needs.iter().enumerate().map(|(j, (_, need))| g.edge(2 + feeders.len() + j, 1, *need)).collect();
            g.run(0, 1);
            for (j, (item, need)) in needs.iter().enumerate() {
                if *need <= TINY_RATE {
                    continue; // a sliver (see TINY_RATE): nothing is routed for it
                }
                if !feeders.iter().any(|f| self.feeder_carries(*f, item, b)) {
                    self.err(ErrorType::MissingInput, e.tile(), format!("{} gets no {}", opt(&e.recipe), item));
                } else {
                    let c = g.flow_on(demand_edge[j]);
                    if c + 1e-9 < *need {
                        self.err(
                            ErrorType::InserterRate,
                            e.tile(),
                            format!(
                                "{} needs {}/s of {}, its inserters move {}/s",
                                opt(&e.recipe),
                                fmt2(*need),
                                item,
                                fmt2(c)
                            ),
                        );
                    }
                }
            }
        }

        // Direct insertion: delivered = min(capacity, consumer share), scaled down to the producer's spare output (at
        // full speed: a machine whose output is taken runs as fast as it can).
        let mut delivered: HashMap<usize, f64> = HashMap::new();
        let mut groups: IndexMap<Key, Vec<usize>> = IndexMap::new();
        for &i in &inserters {
            if self.kind_at(self.pick_idx(i)) == Some(Kind::Machine)
                && self.kind_at(self.drop_idx(i)) == Some(Kind::Machine)
            {
                // (The Kotlin version failed here on a machine it knows nothing about; it is left out.)
                let Some(item) = self.machine_output(i) else { continue };
                groups.entry((self.pick_idx(i).unwrap(), item)).or_default().push(i);
            }
        }
        for ((p, item), list) in &groups {
            let Some(pi) = self.info(*p) else { continue };
            let want: Vec<(usize, f64)> = list
                .iter()
                .map(|&i| {
                    let m = self.drop_idx(i).unwrap();
                    let need = self.info(m).and_then(|x| x.demand.get(item)).copied().unwrap_or(0.0);
                    let n_di = ins_of(m).iter().filter(|f| self.feeder_is_machine_of(**f, item)).count();
                    (i, jmin(cap(i), need / (n_di.max(1) as f64)))
                })
                .collect();
            let top = pi.full_rates.get(item).copied().or_else(|| pi.outputs().get(item).copied()).unwrap_or(0.0);
            let spare = jmax(0.0, top - pi.sink_of(item));
            let total = ksum(want.iter().map(|w| w.1));
            let scale = if total > spare && total > 0.0 { spare / total } else { 1.0 };
            for (i, w) in want {
                delivered.insert(i, w * scale);
            }
        }

        // Producer outputs onto belts, after direct insertion.
        let mut belt_rate: BTreeMap<usize, f64> = BTreeMap::new(); // inserter -> items/s dropped onto its belt
        let mut belt_out: HashMap<Key, f64> = HashMap::new();
        let mut belt_full: HashMap<Key, f64> = HashMap::new();
        // (Producers in machine order, then their recipe's order of outputs: the max flows add their edges so.)
        let mut to_belt_map: IndexMap<Key, Vec<usize>> = IndexMap::new();
        for &m in &machines {
            let Some(mi) = self.info(m) else { continue };
            for (item, &rate) in mi.outputs().iter() {
                let mine: Vec<usize> =
                    outs_of(m).iter().copied().filter(|i| self.machine_output(*i).as_ref() == Some(item)).collect();
                let key = (m, item.clone());
                to_belt_map.insert(
                    key.clone(),
                    mine.iter().copied().filter(|i| self.kind_at(self.drop_idx(*i)) == Some(Kind::Belt)).collect(),
                );
                let di_out = ksum(mine.iter().map(|i| delivered.get(i).copied().unwrap_or(0.0)));
                let bo = jmax(0.0, rate - mi.sink_of(item) - di_out);
                belt_out.insert(key.clone(), bo);
                let full = mi.full_rates.get(item).copied().unwrap_or(rate);
                belt_full.insert(key, jmax(bo, full - mi.sink_of(item) - di_out));
            }
        }
        for &i in &inserters {
            if self.kind_at(self.pick_idx(i)) == Some(Kind::InfinityChest)
                && self.kind_at(self.drop_idx(i)) == Some(Kind::Belt)
            {
                belt_rate.insert(i, cap(i));
            }
        }

        // Consumers: what each machine still needs of each item after direct insertion, drawn through any of its
        // belt inserters (on one chain or several): it takes items as they pass, upstream machines first.
        let comp = self.components(b);
        let mut draws: Vec<Draw> = Vec::new();
        for &m in &machines {
            let Some(mi) = self.info(m) else { continue };
            for (item, &need) in &mi.demand {
                let di_in = ksum(
                    ins_of(m)
                        .iter()
                        .filter(|f| self.feeder_is_machine_of(**f, item))
                        .map(|f| delivered.get(f).copied().unwrap_or(0.0)),
                );
                let rest = jmax(0.0, need - di_in);
                let from_belts: Vec<usize> = ins_of(m)
                    .iter()
                    .copied()
                    .filter(|f| from_belt(*f) && b.has(self.pick_idx(*f).unwrap(), item))
                    .collect();
                if rest < 1e-12 || from_belts.is_empty() {
                    continue;
                }
                let made = ksum(mi.outputs().values().copied());
                let speed_up = if made > 1e-12 && !mi.full_rates.is_empty() {
                    jmax(1.0, ksum(mi.full_rates.values().copied()) / made)
                } else {
                    1.0
                };
                draws.push(Draw {
                    item: item.clone(),
                    quota: rest,
                    pickups: from_belts,
                    full: rest + need * (speed_up - 1.0),
                });
            }
        }
        let mut left: Vec<f64> = draws.iter().map(|d| d.quota).collect();
        let mut draws_at: HashMap<usize, Vec<(usize, usize)>> = HashMap::new(); // pickup belt -> (draw, inserter)
        for (j, d) in draws.iter().enumerate() {
            for &ins in &d.pickups {
                draws_at.entry(self.pick_idx(ins).unwrap()).or_default().push((j, ins));
            }
        }
        let mut outputs_at: BTreeMap<usize, Vec<usize>> = BTreeMap::new(); // belt -> output specs
        for (oi, o) in self.spec.outputs.iter().enumerate() {
            if o.fluid {
                continue;
            }
            if let Some(bb) = self.index_at(o.tile).filter(|i| ents[*i].kind.belt_family()) {
                outputs_at.entry(bb).or_default().push(oi);
            }
        }
        let output_list: Vec<(usize, usize)> =
            outputs_at.iter().flat_map(|(bb, os)| os.iter().map(move |o| (*bb, *o))).collect();
        let draw_list: Vec<DrawRow> = draws.iter().map(|d| (d.item.clone(), d.quota, d.pickups.clone())).collect();
        let out_list: Vec<OutRow> = output_list
            .iter()
            .map(|(bb, oi)| (self.spec.outputs[*oi].item.clone(), self.spec.outputs[*oi].rate, *bb))
            .collect();
        // Once as the game divides split producers' output (for what comes up short), once steered as planned (for
        // the walk below: a full lane makes a split producer send the rest the other way).
        let draw_full: Vec<f64> = draws.iter().map(|d| d.full).collect();
        let ctx = Alloc {
            belts: b,
            comp: &comp,
            belt_out: &belt_out,
            belt_full: &belt_full,
            to_belt: &to_belt_map,
            caps: &caps,
            draws: &draw_list,
            outputs: &out_list,
            draw_full: &draw_full,
        };
        let split_short = self.allocate_producers(&ctx, &mut belt_rate.clone(), true);
        let short = self.allocate_producers(&ctx, &mut belt_rate, false);
        // The max flow decides whether a chain is short of an item (a splitter sends items wherever they are drawn);
        // the walk below decides who starves when it is (upstream machines draw first).
        let mut short_groups: HashSet<(String, usize)> = HashSet::new();
        for (j, d) in draws.iter().enumerate() {
            if short[j] > 1e-6 {
                for ins in &d.pickups {
                    short_groups.insert((d.item.clone(), comp[&self.pick_idx(*ins).unwrap()]));
                }
            }
        }
        for (j, (bb, oi)) in output_list.iter().enumerate() {
            if short[draws.len() + j] > 1e-6 {
                short_groups.insert((self.spec.outputs[*oi].item.clone(), comp[bb]));
            }
        }
        // A machine putting one item onto separate belts, and a belt chain of that item comes up more than the split
        // tolerance short of what its consumers and output ports take, once split producers divide their output as
        // the game does (see allocate_producers).
        let mut chain_want: IndexMap<(String, Option<usize>), f64> = IndexMap::new();
        let mut chain_miss: IndexMap<(String, Option<usize>), f64> = IndexMap::new();
        for (j, d) in draw_list.iter().enumerate() {
            let c = d.2.first().and_then(|ins| self.pick_idx(*ins)).and_then(|p| comp.get(&p).copied());
            *chain_want.entry((d.0.clone(), c)).or_insert(0.0) += d.1;
            *chain_miss.entry((d.0.clone(), c)).or_insert(0.0) += split_short[j];
        }
        for (j, o) in out_list.iter().enumerate() {
            let c = comp.get(&o.2).copied();
            *chain_want.entry((o.0.clone(), c)).or_insert(0.0) += o.1;
            *chain_miss.entry((o.0.clone(), c)).or_insert(0.0) += split_short[draws.len() + j];
        }
        let mut worst: HashMap<String, (f64, f64)> = HashMap::new(); // item -> (largest share a chain misses, missing in all)
        for (key, miss) in chain_miss.iter() {
            let Some(want) = chain_want.get(key) else { continue };
            if *miss <= 1e-6 || *want <= 1e-9 {
                continue;
            }
            let (f, total) = worst.get(&key.0).copied().unwrap_or((0.0, 0.0));
            worst.insert(key.0.clone(), (jmax(f, miss / want), total + miss));
        }
        for ((m, item), chains) in self.split_producers(&comp, &to_belt_map) {
            let Some((f, miss)) = worst.get(&item).copied().filter(|w| w.0 > self.spec.split_tolerance) else {
                continue;
            };
            self.err(
                ErrorType::SplitOutput,
                ents[m].tile(),
                format!(
                    "{} puts {} onto {} separate belts; the game divides its output between them by inserter speed wherever there is room, not as planned, and then {}/s of {} is missing (up to {}% of what one belt's consumers take)",
                    opt(&ents[m].recipe),
                    item,
                    chains.len(),
                    fmt2(miss),
                    item,
                    (f * 100.0) as i32
                ),
            );
        }

        // Walk belt chains in flow order, lane by lane: consumers draw what passes, lane and belt capacity hold.
        // Straight feeds and curves keep lanes, a sideload goes to the near lane, an inserter drops on the far lane,
        // a splitter divides each lane by what the consumers below each side draw of its item.
        let mut add_l: HashMap<usize, f64> = HashMap::new();
        let mut add_r: HashMap<usize, f64> = HashMap::new();
        // What of it arrived unstacked (belt stacking: dropped by an inserter other than a stack inserter).
        let mut add_ul: HashMap<usize, f64> = HashMap::new();
        let mut add_ur: HashMap<usize, f64> = HashMap::new();
        let merge = |m: &mut HashMap<usize, f64>, k: usize, v: f64| *m.entry(k).or_insert(0.0) += v;
        let stack = self.spec.belt_stack.max(1);
        for s in self.spec.sources.iter().filter(|s| !s.fluid) {
            if let Some(i) = self.index_at(s.tile) {
                match s.lane {
                    0 => merge(&mut add_l, i, s.rate),
                    1 => merge(&mut add_r, i, s.rate),
                    _ => {
                        merge(&mut add_l, i, s.rate / 2.0);
                        merge(&mut add_r, i, s.rate / 2.0);
                    }
                }
            }
        }
        for (ins, r) in belt_rate.iter() {
            let Some(bb) = self.drop_idx(*ins).filter(|d| ents[*d].kind == Kind::Belt) else { continue };
            let is_left = self.drop_lane(*ins, bb, &b.prev) == 0;
            if is_left {
                merge(&mut add_l, bb, *r);
            } else {
                merge(&mut add_r, bb, *r);
            }
            if stack > 1 && ents[*ins].name != gc::STACK_INSERTER {
                if is_left {
                    merge(&mut add_ul, bb, *r);
                } else {
                    merge(&mut add_ur, bb, *r);
                }
            }
        }
        // Expected draw per belt and item (a machine's share spread over its pickups), for splitting at splitters.
        let mut est: HashMap<usize, IndexMap<String, f64>> = HashMap::new();
        for d in &draws {
            for &ins in &d.pickups {
                let at = est.entry(self.pick_idx(ins).unwrap()).or_default();
                *at.entry(d.item.clone()).or_insert(0.0) += d.quota / d.pickups.len() as f64;
            }
        }
        for (bb, os) in outputs_at.iter() {
            for oi in os {
                let o = &self.spec.outputs[*oi];
                *est.entry(*bb).or_default().entry(o.item.clone()).or_insert(0.0) += o.rate;
            }
        }
        let mut walk = Walk { est: &est, below: HashMap::new(), below_item: HashMap::new() };
        let succs = &b.next;
        let mut indeg: HashMap<usize, i32> = HashMap::new();
        for ns in succs.values() {
            for n in ns {
                *indeg.entry(*n).or_insert(0) += 1;
            }
        }
        let mut in_l: HashMap<usize, f64> = HashMap::new();
        let mut in_r: HashMap<usize, f64> = HashMap::new();
        let mut in_ul: HashMap<usize, f64> = HashMap::new();
        let mut in_ur: HashMap<usize, f64> = HashMap::new();
        let mut queue: VecDeque<usize> = (0..ents.len())
            .filter(|i| ents[*i].kind.belt_family() && indeg.get(i).copied().unwrap_or(0) == 0)
            .collect();
        let mut done: HashSet<usize> = HashSet::new();
        let mut order: HashMap<usize, usize> = HashMap::new();
        let mut ins_left: HashMap<usize, f64> = HashMap::new();
        let get = |m: &HashMap<usize, f64>, k: usize| m.get(&k).copied().unwrap_or(0.0);
        while let Some(i) = queue.pop_front() {
            if !done.insert(i) {
                continue;
            }
            order.insert(i, order.len());
            let e = &ents[i];
            let mut l = get(&in_l, i) + get(&add_l, i);
            let mut r = get(&in_r, i) + get(&add_r, i);
            let mut ul = get(&in_ul, i) + get(&add_ul, i);
            let mut ur = get(&in_ur, i) + get(&add_ur, i);
            let lane_cap = self.belt_capacity(e) / 2.0 * if e.kind == Kind::Splitter { 2.0 } else { 1.0 };
            // Slots a lane uses per second: a stack takes one, an unstacked item one.
            let slots = |all: f64, loose: f64| (all - loose) / stack as f64 + loose;
            // (Within LANE_SLACK over: the plan runs machines at 97% of their speed, and in the game a lane that full
            // just backs up a little.)
            if slots(l, ul) > lane_cap * LANE_SLACK + 1e-6 || slots(r, ur) > lane_cap * LANE_SLACK + 1e-6 {
                let items = b
                    .items
                    .get(&i)
                    .map(|s| s.iter().cloned().collect::<Vec<_>>().join(", "))
                    .unwrap_or_else(|| "?".into());
                let stacked = if stack > 1 {
                    format!(
                        " ({}/s in stacks of {}; {}/s and {}/s unstacked)",
                        fmt2(lane_cap * stack as f64),
                        stack,
                        fmt2(ul),
                        fmt2(ur)
                    )
                } else {
                    String::new()
                };
                self.err(
                    ErrorType::BeltOverCapacity,
                    e.tile(),
                    format!(
                        "lanes carry {}/s and {}/s ({}); a lane holds {}/s{}",
                        fmt2(l),
                        fmt2(r),
                        items,
                        fmt2(lane_cap),
                        stacked
                    ),
                );
            }
            // Takes up to [want] of [item] from the lane(s) that carry it; a belt with one item on both lanes drains
            // both evenly.
            let draw = |item: &str, want: f64, l: &mut f64, r: &mut f64, ul: &mut f64, ur: &mut f64| -> f64 {
                let mask = b.lanes_with(i, item);
                let have = (if mask & 1 != 0 { *l } else { 0.0 }) + (if mask & 2 != 0 { *r } else { 0.0 });
                let t = jmin(want, have);
                if have > 1e-12 {
                    let keep = jmax(0.0, 1.0 - t / have);
                    if mask & 1 != 0 {
                        *l *= keep;
                        *ul *= keep;
                    }
                    if mask & 2 != 0 {
                        *r *= keep;
                        *ur *= keep;
                    }
                }
                t
            };
            if let Some(list) = draws_at.get(&i) {
                for &(j, ins) in list {
                    if left[j] <= 1e-12 {
                        continue;
                    }
                    let c = *ins_left.entry(ins).or_insert_with(|| cap(ins));
                    let t = draw(&draws[j].item, jmin(left[j], c), &mut l, &mut r, &mut ul, &mut ur);
                    left[j] -= t;
                    ins_left.insert(ins, c - t);
                }
            }
            if let Some(os) = outputs_at.get(&i) {
                for oi in os {
                    let o = &self.spec.outputs[*oi];
                    let t = draw(&o.item, o.rate, &mut l, &mut r, &mut ul, &mut ur);
                    if t + 1e-6 < o.rate && short_groups.contains(&(o.item.clone(), comp[&i])) {
                        self.err(
                            ErrorType::Starved,
                            e.tile(),
                            format!("the {} output port gets {}/s of {}/s", o.item, fmt2(t), fmt2(o.rate)),
                        );
                    }
                }
            }
            let outs: Vec<usize> = b.next_of(i).to_vec();
            let share_l = self.shares(b, i, &outs, 0, &mut walk);
            let share_r = self.shares(b, i, &outs, 1, &mut walk);
            for (k, &n) in outs.iter().enumerate() {
                let (to_l, to_r) = self.lane_into(e, &ents[n], &b.prev);
                let fl = l * share_l[k];
                let fr = r * share_r[k];
                let ufl = ul * share_l[k];
                let ufr = ur * share_r[k];
                // to_l / to_r: where this node's left and right lanes land on the successor (0 = left, 1 = right,
                // -1 = blocked by an underground's hood: those items stop there and back up).
                if (to_l < 0 && fl > 1e-6) || (to_r < 0 && fr > 1e-6) {
                    let lane = if to_l < 0 { 0 } else { 1 };
                    let what: Vec<String> = b.lane_items.get(&i).map(|x| sorted(&x[lane])).unwrap_or_default();
                    self.err(
                        ErrorType::LaneBlocked,
                        ents[n].tile(),
                        format!(
                            "{}/s of {} arrive on the lane an underground's hood blocks (side feed)",
                            fmt2(if to_l < 0 { fl } else { fr }),
                            kotlin_list(what)
                        ),
                    );
                }
                if to_l == 0 {
                    merge(&mut in_l, n, fl);
                } else if to_l == 1 {
                    merge(&mut in_r, n, fl);
                }
                if to_r == 0 {
                    merge(&mut in_l, n, fr);
                } else if to_r == 1 {
                    merge(&mut in_r, n, fr);
                }
                if to_l == 0 {
                    merge(&mut in_ul, n, ufl);
                } else if to_l == 1 {
                    merge(&mut in_ur, n, ufl);
                }
                if to_r == 0 {
                    merge(&mut in_ul, n, ufr);
                } else if to_r == 1 {
                    merge(&mut in_ur, n, ufr);
                }
                let d = indeg.get(&n).copied().unwrap_or(1) - 1;
                indeg.insert(n, d);
                if d == 0 {
                    queue.push_back(n);
                }
            }
        }
        // A machine that did not get its share along a chain: reported at its last pickup on that chain.
        for (j, d) in draws.iter().enumerate() {
            if left[j] <= 1e-6
                || !d
                    .pickups
                    .iter()
                    .any(|p| short_groups.contains(&(d.item.clone(), comp[&self.pick_idx(*p).unwrap()])))
            {
                continue;
            }
            let mut at = None;
            let mut best = i64::MIN;
            for p in &d.pickups {
                let b_ = self.pick_idx(*p).unwrap();
                let o = order.get(&b_).map(|x| *x as i64).unwrap_or(-1);
                if at.is_none() || o > best {
                    at = Some(b_);
                    best = o;
                }
            }
            let at = at.unwrap();
            self.err(
                ErrorType::Starved,
                ents[at].tile(),
                format!(
                    "consumers here need {}/s of {} but only {}/s arrives (net {})",
                    fmt2(d.quota),
                    d.item,
                    fmt2(d.quota - left[j]),
                    opt_i(ents[at].net)
                ),
            );
        }
    }

    /// How a lane of belt [i] divides between its successors [outs]: by what the max flow sends through here to
    /// consumers below each side (a consumer below both counts half on each), else by demand below each side.
    fn shares(&self, b: &Belts, i: usize, outs: &[usize], lane: usize, walk: &mut Walk) -> Vec<f64> {
        if outs.len() == 1 {
            return vec![1.0];
        }
        let item = b.lane_items.get(&i).and_then(|x| if x[lane].len() == 1 { x[lane].first().cloned() } else { None });
        // Where several supplies feed the same consumers, demand below would count them on every side that reaches
        // them, and send one supply more than the consumers take of it.
        if let Some(item) = &item {
            let mut via = vec![0.0; outs.len()];
            for r in self.routes.borrow().iter() {
                if r.item != *item || !self.downstream(b, r.from, Some(item)).contains(&i) {
                    continue;
                }
                let sides: Vec<usize> = (0..outs.len())
                    .filter(|k| {
                        self.passes(b, i, outs[*k], item) && self.downstream(b, outs[*k], Some(item)).contains(&r.to)
                    })
                    .collect();
                for k in &sides {
                    via[*k] += r.flow / sides.len() as f64;
                }
            }
            let sum = ksum(via.iter().copied());
            if sum > 1e-9 {
                return via.iter().map(|v| v / sum).collect();
            }
        }
        let wants: Vec<f64> = outs
            .iter()
            .map(|n| match &item {
                Some(it) => self.demand_below_item(b, *n, it, 0, walk),
                None => self.demand_below(b, *n, 0, walk),
            })
            .collect();
        let sum = ksum(wants.iter().copied());
        wants.iter().map(|w| if sum > 1e-12 { w / sum } else { 1.0 / outs.len() as f64 }).collect()
    }

    fn demand_below(&self, b: &Belts, i: usize, depth: usize, w: &mut Walk) -> f64 {
        if let Some(v) = w.below.get(&i) {
            return *v;
        }
        let here = w.est_at(i);
        w.below.insert(i, here); // guards cycles
        let mut v = here;
        if depth <= 4000 {
            let mut s = 0.0;
            for n in b.next_of(i) {
                s += self.demand_below(b, *n, depth + 1, w);
            }
            v += s;
        } else {
            v += 0.0;
        }
        w.below.insert(i, v);
        v
    }

    fn demand_below_item(&self, b: &Belts, i: usize, item: &str, depth: usize, w: &mut Walk) -> f64 {
        let key = (i, item.to_string());
        if let Some(v) = w.below_item.get(&key) {
            return *v;
        }
        let here = w.est.get(&i).and_then(|m| m.get(&item.to_string()).copied()).unwrap_or(0.0);
        w.below_item.insert(key.clone(), here);
        let mut v = here;
        if depth <= 4000 {
            let mut s = 0.0;
            for n in b.next_of(i) {
                if self.passes(b, i, *n, item) {
                    s += self.demand_below_item(b, *n, item, depth + 1, w);
                }
            }
            v += s;
        } else {
            v += 0.0;
        }
        w.below_item.insert(key, v);
        v
    }

    /// Lane (0 left, 1 right of the belt's heading) inserter [ins] drops onto belt entity [b]: the far one, on a curve
    /// the far side of the bend (see [gc::drop_lane]).
    fn drop_lane(&self, ins: usize, b: usize, prev: &BTreeMap<usize, Vec<usize>>) -> i32 {
        let belt = &self.ents[b];
        gc::drop_lane(self.ents[ins].dir.opposite(), self.curve_into(b, prev).unwrap_or(belt.dir), belt.dir)
    }

    /// The heading items enter belt [b] with when it is a curve (fed from one side only), else none.
    fn curve_into(&self, b: usize, prev: &BTreeMap<usize, Vec<usize>>) -> Option<Dir> {
        let f = &self.ents[b];
        if f.kind != Kind::Belt {
            return None;
        }
        let feeders = prev.get(&b)?;
        if feeders.len() != 1 || feeders.iter().any(|x| self.ents[*x].dir == f.dir) {
            return None;
        }
        Some(self.ents[feeders[0]].dir)
    }

    /// Where [e]'s left and right lanes land on successor [f] (0 left, 1 right, -1 blocked): kept for a straight feed,
    /// a curve, an underground or a splitter; both onto the near lane for a sideload. Fed from the side, an
    /// underground end takes only the lane on its open half ([gc::ug_side_feed_passes]); the other lane is blocked and
    /// backs up.
    fn lane_into(&self, e: &PlacedEntity, f: &PlacedEntity, prev: &BTreeMap<usize, Vec<usize>>) -> (i32, i32) {
        if e.kind == Kind::UgIn || f.kind == Kind::Splitter || e.dir == f.dir {
            return (0, 1);
        }
        if f.kind == Kind::Belt {
            let fi = self.index_at(f.tile()).unwrap();
            let feeders: &[usize] = prev.get(&fi).map(|v| v.as_slice()).unwrap_or(&[]);
            let rear = feeders.iter().any(|x| self.ents[*x].dir == f.dir);
            if !rear && feeders.len() == 1 {
                return (0, 1); // a curve keeps lanes
            }
        }
        // Sideload: arriving from the belt's left side (moving towards its right) lands on its left lane.
        let near = if e.dir == f.dir.cw() { 0 } else { 1 };
        if (f.kind == Kind::UgIn || f.kind == Kind::UgOut) && e.dir.axis() != f.dir.axis() {
            let pass = gc::ug_side_feed_passes(e.dir, f.dir, f.kind == Kind::UgOut);
            return if pass == 0 { (near, -1) } else { (-1, near) };
        }
        (near, near)
    }

    /// Whether some of [item] on belt-family [i] can move on to its successor [n] (not only on a blocked lane).
    fn passes(&self, b: &Belts, i: usize, n: usize, item: &str) -> bool {
        let (a, c) = self.lane_into(&self.ents[i], &self.ents[n], &b.prev);
        if a >= 0 && c >= 0 {
            return true;
        }
        let mask = b.lanes_with(i, item);
        mask == 0 || (mask & 1 != 0 && a >= 0) || (mask & 2 != 0 && c >= 0)
    }

    /// Belts [item] dropped on [b] can reach (not through a lane an underground's hood blocks); any item for none.
    fn downstream(&self, b: &Belts, start: usize, item: Option<&str>) -> Rc<HashSet<usize>> {
        let key = (start, item.map(|s| s.to_string()));
        if let Some(s) = self.reach.borrow().get(&key) {
            return s.clone();
        }
        let mut seen: HashSet<usize> = HashSet::from([start]);
        let mut q = VecDeque::from([start]);
        while let Some(u) = q.pop_front() {
            for &n in b.next_of(u) {
                if item.is_none_or(|it| self.passes(b, u, n, it)) && seen.insert(n) {
                    q.push_back(n);
                }
            }
        }
        let s = Rc::new(seen);
        self.reach.borrow_mut().insert(key, s.clone());
        s
    }

    fn drop_belt(&self, ins: usize) -> Option<usize> {
        self.drop_idx(ins).filter(|d| self.ents[*d].kind.belt_family())
    }

    /// What [ins] can put on the belt it drops onto: its rate, but no more than the one lane it drops onto holds (a
    /// bulk inserter outruns a lane).
    fn drop_cap(&self, ins: usize, caps: &[f64]) -> f64 {
        let Some(b) = self.drop_belt(ins) else { return caps[ins] };
        let stack = self.spec.belt_stack.max(1);
        let lane = self.belt_capacity(&self.ents[b]) / 2.0
            * if stack > 1 && self.ents[ins].name == gc::STACK_INSERTER { stack as f64 } else { 1.0 };
        jmin(caps[ins], lane)
    }

    /// Producers (machine, item) whose belt inserters drop onto more than one belt chain, with those chains.
    fn split_producers(
        &self,
        comp: &HashMap<usize, usize>,
        to_belt: &IndexMap<Key, Vec<usize>>,
    ) -> Vec<(Key, IndexSet<usize>)> {
        to_belt
            .iter()
            .map(|(k, list)| {
                let chains: IndexSet<usize> =
                    list.iter().filter_map(|ins| self.drop_idx(*ins).and_then(|d| comp.get(&d).copied())).collect();
                (k.clone(), chains)
            })
            .filter(|(_, c)| c.len() > 1)
            .collect()
    }

    /// Where each producer's belt output goes. Within one belt chain a producer's output goes wherever it is taken (a
    /// full belt backs up and its inserters wait), and an item dropped on a belt reaches only what lies downstream of
    /// the drop. A producer whose inserters drop onto separate chains cannot steer its output: each inserter takes
    /// whenever its belt has room, so it divides between them by inserter speed. The producers of one item share the
    /// item's planned total, each up to full speed ([MachineSpec::full_rates]). Max flow: item pool -> producer ->
    /// each of its belt inserters (capped by the inserter's rate, and by its share for a split producer) -> each
    /// consumer inserter of its item picking downstream of the drop (capped by that inserter's rate) -> the machine's
    /// draw of the item along that chain -> sink (capped by the draw); output ports take directly. Fixed supplies
    /// (ports, harness chests) join as sources at their rate. Each producer inserter's belt rate is the flow through
    /// it; what the flow cannot meet shows up as starvation. Returns what each draw (then each output) misses.
    fn allocate_producers(&self, x: &Alloc, belt_rate: &mut BTreeMap<usize, f64>, split_shares: bool) -> Vec<f64> {
        let ents = self.ents;
        let b = x.belts;
        let caps = x.caps;
        let producers: Vec<Key> = x
            .to_belt
            .iter()
            .filter(|(k, v)| !v.is_empty() && x.belt_out.get(*k).copied().unwrap_or(0.0) > 1e-12)
            .map(|(k, _)| k.clone())
            .collect();
        let mut fixed_s: Vec<(usize, String, f64)> = Vec::new(); // belt, item, items/s
        for s in self.spec.sources.iter().filter(|s| !s.fluid) {
            if let Some(bb) = self.index_at(s.tile).filter(|i| ents[*i].kind.belt_family()) {
                fixed_s.push((bb, s.item.clone(), s.rate));
            }
        }
        for (ins, r) in belt_rate.iter() {
            if *r > 0.0 {
                if let Some(bb) = self.drop_belt(*ins) {
                    if let Some(it) = self.carried_by_inserter(*ins, None) {
                        fixed_s.push((bb, it, *r));
                    }
                }
            }
        }
        let ins_list: Vec<(Key, usize)> =
            producers.iter().flat_map(|m| x.to_belt.get(m).unwrap().iter().map(move |i| (m.clone(), *i))).collect();
        // A machine on separate belt chains makes its planned rate and divides it between them in proportion to its
        // inserters' speeds: each inserter takes from the machine whenever its belt has room.
        let mut cap_of: HashMap<usize, f64> = HashMap::new();
        if split_shares {
            for (m, _) in self.split_producers(x.comp, x.to_belt) {
                cap_of.extend(self.split_caps(&m, x));
            }
        }

        // One max flow with each producer inserter capped by [ins_cap]; what each draw (then each output) misses.
        let solve = |ins_cap: &dyn Fn(&Key, usize) -> f64, belt_rate: &mut BTreeMap<usize, f64>| -> Vec<f64> {
            // Consumer inserter nodes, one per (inserter, item), each capped by the inserter's rate.
            let mut pick_nodes: IndexSet<(usize, String)> = IndexSet::new();
            for (item, _, list) in x.draws {
                for ins in list {
                    pick_nodes.insert((*ins, item.clone()));
                }
            }
            // Nodes: 0 source, 1 sink, producers, producer inserters, fixed supplies, pickups (in, out), draws,
            // outputs.
            let p_base = 2;
            let i_base = p_base + producers.len();
            let f_base = i_base + ins_list.len();
            let k_base = f_base + fixed_s.len();
            let d_base = k_base + 2 * pick_nodes.len();
            let o_base = d_base + x.draws.len();
            let mut pool_of: IndexMap<String, usize> = IndexMap::new();
            for m in &producers {
                if !pool_of.contains_key(&m.1) {
                    let k = pool_of.len();
                    pool_of.insert(m.1.clone(), o_base + x.outputs.len() + k);
                }
            }
            let mut g = MaxFlow::new(o_base + x.outputs.len() + pool_of.len());
            for (k, (ins, _)) in pick_nodes.iter().enumerate() {
                g.edge(k_base + 2 * k, k_base + 2 * k + 1, caps[*ins]);
            }
            let mut sink_edge = vec![0usize; x.draws.len() + x.outputs.len()];
            for (j, (item, q, list)) in x.draws.iter().enumerate() {
                for ins in list {
                    let k = pick_nodes.get_index_of(&(*ins, item.clone())).unwrap();
                    g.edge(k_base + 2 * k + 1, d_base + j, f64::MAX);
                }
                sink_edge[j] = g.edge(d_base + j, 1, *q);
            }
            for (j, (_, r, _)) in x.outputs.iter().enumerate() {
                sink_edge[x.draws.len() + j] = g.edge(o_base + j, 1, *r);
            }
            let mut all_routes: Vec<Route> = Vec::new();
            let mut connect = |g: &mut MaxFlow, from: usize, bb: usize, item: &str| {
                let down = self.downstream(b, bb, Some(item));
                for (k, (ins, it2)) in pick_nodes.iter().enumerate() {
                    if it2 != item {
                        continue;
                    }
                    if let Some(p) = self.pick_idx(*ins).filter(|p| down.contains(p)) {
                        let e = g.edge(from, k_base + 2 * k, f64::MAX);
                        all_routes.push(Route { from: bb, to: p, item: item.to_string(), edge: e, flow: 0.0 });
                    }
                }
                for (j, (it2, _, ob)) in x.outputs.iter().enumerate() {
                    if it2 == item && down.contains(ob) {
                        let e = g.edge(from, o_base + j, f64::MAX);
                        all_routes.push(Route { from: bb, to: *ob, item: item.to_string(), edge: e, flow: 0.0 });
                    }
                }
            };
            // The machines making one item share its work: together they make what the plan says, each up to full
            // speed (planned rates first, then faster where something is still short).
            for (item, node) in &pool_of {
                let total = ksum(producers.iter().filter(|m| m.1 == *item).map(|m| x.belt_out[m]));
                g.edge(0, *node, total);
            }
            let prod_edge: Vec<usize> =
                producers.iter().enumerate().map(|(k, m)| g.edge(pool_of[&m.1], p_base + k, x.belt_out[m])).collect();
            let mut ins_edge = Vec::with_capacity(ins_list.len());
            for (k, (m, ins)) in ins_list.iter().enumerate() {
                let pi = producers.iter().position(|p| p == m).unwrap();
                let e = g.edge(
                    p_base + pi,
                    i_base + k,
                    jmin(ins_cap(m, *ins), cap_of.get(ins).copied().unwrap_or(f64::MAX)),
                );
                if let Some(bb) = self.drop_belt(*ins) {
                    connect(&mut g, i_base + k, bb, &m.1);
                }
                ins_edge.push(e);
            }
            for (k, (bb, item, r)) in fixed_s.iter().enumerate() {
                g.edge(0, f_base + k, *r);
                connect(&mut g, f_base + k, *bb, item);
            }
            g.run(0, 1);
            for (k, m) in producers.iter().enumerate() {
                g.raise(prod_edge[k], x.belt_full.get(m).copied().unwrap_or(0.0) - x.belt_out[m]);
            }
            g.run(0, 1);
            for (k, (_, ins)) in ins_list.iter().enumerate() {
                belt_rate.insert(*ins, g.flow_on(ins_edge[k]));
            }
            for r in all_routes.iter_mut() {
                r.flow = g.flow_on(r.edge);
            }
            *self.routes.borrow_mut() = all_routes.into_iter().filter(|r| r.flow > 1e-9).collect();
            (0..sink_edge.len())
                .map(|j| {
                    let want = if j < x.draws.len() { x.draws[j].1 } else { x.outputs[j - x.draws.len()].1 };
                    want - g.flow_on(sink_edge[j])
                })
                .collect::<Vec<f64>>()
        };
        // First the lane-true split (each producer inserter capped at what it drops there); where that misses (an
        // approximation: items sharing a lane are counted apart), any split, each up to its rate and lane.
        let (lanes, failed) = self.lane_drops(x, &producers, belt_rate);
        let mixed = |_: &Key, ins: usize| -> f64 {
            if failed.contains(&ins) {
                self.drop_cap(ins, caps)
            } else {
                lanes.get(&ins).copied().unwrap_or(0.0) + 1e-9
            }
        };
        // Per item: the lane-true split stands unless a split ignoring lanes meets more of that item's draws and
        // outputs (items do not share a flow).
        let r = solve(&mixed, belt_rate);
        if r.iter().all(|v| *v < 1e-6) {
            return r;
        }
        let any = solve(&|_: &Key, ins: usize| self.drop_cap(ins, caps), belt_rate);
        let item_of: Vec<&String> = x.draws.iter().map(|d| &d.0).chain(x.outputs.iter().map(|o| &o.0)).collect();
        let mut by_item: IndexMap<&String, Vec<usize>> = IndexMap::new();
        for (j, it) in item_of.iter().enumerate() {
            by_item.entry(*it).or_default().push(j);
        }
        let better: HashSet<&String> = by_item
            .iter()
            .filter(|(_, js)| ksum(js.iter().map(|j| any[*j])) < ksum(js.iter().map(|j| r[*j])) - 1e-6)
            .map(|(k, _)| *k)
            .collect();
        if better.is_empty() {
            return r;
        }
        solve(
            &|m: &Key, ins: usize| if better.contains(&m.1) { self.drop_cap(ins, caps) } else { mixed(m, ins) },
            belt_rate,
        )
    }

    /// How much each producer inserter drops, with no lane of any belt tile carrying more than a lane holds: per item
    /// and belt chain, a max flow over belt lanes (items keep their lane straight on, round a curve and into an
    /// underground; a sideload puts them on the near lane; an underground's hood blocks one lane of a side feed) from
    /// producer inserters and supplies to the inserters taking the item and to output ports. Producers make their
    /// planned rate first, then up to full speed where a draw is still short. Chains for which no split meets every
    /// draw are left out of the map, their inserters in the second value.
    fn lane_drops(
        &self,
        x: &Alloc,
        producers: &[Key],
        belt_rate: &BTreeMap<usize, f64>,
    ) -> (HashMap<usize, f64>, HashSet<usize>) {
        let ents = self.ents;
        let b = x.belts;
        let caps = x.caps;
        let mut out: HashMap<usize, f64> = HashMap::new();
        let mut failed: HashSet<usize> = HashSet::new();
        // Per item and belt chain: one chain without a lane-true split must not send every chain of the item to the
        // rough split.
        let mut items: IndexSet<&String> = IndexSet::new();
        for d in x.draws {
            items.insert(&d.0);
        }
        for o in x.outputs {
            items.insert(&o.0);
        }
        let mut chains: Vec<(&String, Vec<usize>)> = Vec::new();
        for item in items {
            let mut groups: IndexMap<Option<usize>, Vec<usize>> = IndexMap::new();
            for (i, e) in ents.iter().enumerate() {
                if e.kind.belt_family() && b.has(i, item) {
                    groups.entry(x.comp.get(&i).copied()).or_default().push(i);
                }
            }
            for (_, bs) in groups {
                chains.push((item, bs));
            }
        }
        for (item, bs) in chains {
            if bs.is_empty() {
                continue;
            }
            let at: HashMap<usize, usize> = bs.iter().enumerate().map(|(k, b_)| (*b_, k)).collect();
            let lane_in = |bb: usize, lane: usize| 2 + 4 * at[&bb] + 2 * lane;
            let my_ins: Vec<(Key, usize)> = producers
                .iter()
                .filter(|m| m.1 == *item)
                .flat_map(|m| x.to_belt.get(m).unwrap().iter().map(move |i| (m.clone(), *i)))
                .filter(|(_, ins)| self.drop_belt(*ins).is_some_and(|d| at.contains_key(&d)))
                .collect();
            let mut mine: Vec<Key> = Vec::new();
            for (m, _) in &my_ins {
                if !mine.contains(m) {
                    mine.push(m.clone());
                }
            }
            // A producer also dropping on other chains gives this one its inserters' share.
            let share = |m: &Key| -> f64 {
                let all = x.to_belt.get(m).unwrap();
                let here: Vec<usize> =
                    all.iter().copied().filter(|i| self.drop_belt(*i).is_some_and(|d| at.contains_key(&d))).collect();
                if here.len() == all.len() {
                    1.0
                } else {
                    let h = ksum(here.iter().map(|i| self.drop_cap(*i, caps)));
                    let a = ksum(all.iter().map(|i| self.drop_cap(*i, caps)));
                    h / if a < 1e-9 { 1e-9 } else { a }
                }
            };
            // Supplies: input ports (on their lane, or half on each) and harness chests' inserters.
            let mut supplies: Vec<(usize, usize, f64)> = Vec::new();
            for src in self.spec.sources.iter().filter(|s| !s.fluid && s.item == *item) {
                if let Some(bb) = self.index_at(src.tile).filter(|i| at.contains_key(i)) {
                    if src.lane >= 0 {
                        supplies.push((bb, src.lane as usize, src.rate));
                    } else {
                        supplies.push((bb, 0, src.rate / 2.0));
                        supplies.push((bb, 1, src.rate / 2.0));
                    }
                }
            }
            for (ins, r) in belt_rate.iter() {
                if *r > 0.0 && self.carried_by_inserter(*ins, None).as_ref() == Some(item) {
                    if let Some(bb) = self.drop_belt(*ins).filter(|d| at.contains_key(d) && ents[*d].kind == Kind::Belt)
                    {
                        supplies.push((bb, self.drop_lane(*ins, bb, &b.prev) as usize, *r));
                    }
                }
            }
            // The draws this chain serves: those picking from it. A draw also picking from other chains takes what this
            // one can give but need not get all of it here.
            let picks_here = |d: &DrawRow| {
                d.2.iter().filter(|ins| self.pick_idx(**ins).is_some_and(|p| at.contains_key(&p))).count()
            };
            let my_draws: Vec<(usize, &DrawRow)> =
                x.draws.iter().enumerate().filter(|(_, d)| d.0 == *item && picks_here(d) > 0).collect();
            let only_here: Vec<bool> = my_draws.iter().map(|(_, d)| picks_here(d) == d.2.len()).collect();
            let my_picks: Vec<(usize, usize, usize)> = my_draws
                .iter()
                .flat_map(|(j, d)| {
                    let at = &at;
                    d.2.iter().filter_map(move |ins| {
                        self.pick_idx(*ins).filter(|p| at.contains_key(p)).map(|p| (*j, *ins, p))
                    })
                })
                .collect();
            let my_outs: Vec<(usize, &OutRow)> =
                x.outputs.iter().enumerate().filter(|(_, o)| o.0 == *item && at.contains_key(&o.2)).collect();
            let p_base = 2 + 4 * bs.len();
            let i_base = p_base + mine.len();
            let s_base = i_base + my_ins.len();
            let k_base = s_base + supplies.len();
            let d_base = k_base + my_picks.len();
            let o_base = d_base + my_draws.len();
            let mut g = MaxFlow::new(o_base + my_outs.len());
            for &bb in &bs {
                let e = &ents[bb];
                let lane_cap = self.belt_capacity(e) / 2.0 * if e.kind == Kind::Splitter { 2.0 } else { 1.0 };
                let mask = b.lanes_with(bb, item);
                for lane in 0..2 {
                    if mask == 0 || mask & (1 << lane) != 0 {
                        g.edge(lane_in(bb, lane), lane_in(bb, lane) + 1, lane_cap);
                    }
                }
                for &n in b.next_of(bb) {
                    if !at.contains_key(&n) {
                        continue;
                    }
                    let (a, c) = self.lane_into(e, &ents[n], &b.prev);
                    if a >= 0 {
                        g.edge(lane_in(bb, 0) + 1, lane_in(n, a as usize), f64::MAX);
                    }
                    if c >= 0 {
                        g.edge(lane_in(bb, 1) + 1, lane_in(n, c as usize), f64::MAX);
                    }
                }
            }
            let prod_edge: Vec<usize> =
                mine.iter().enumerate().map(|(k, m)| g.edge(0, p_base + k, x.belt_out[m] * share(m))).collect();
            let ins_edge: Vec<usize> = my_ins
                .iter()
                .enumerate()
                .map(|(k, (m, ins))| {
                    let bb = self.drop_belt(*ins).unwrap();
                    g.edge(i_base + k, lane_in(bb, self.drop_lane(*ins, bb, &b.prev) as usize), f64::MAX);
                    let pi = mine.iter().position(|x| x == m).unwrap();
                    g.edge(p_base + pi, i_base + k, self.drop_cap(*ins, caps))
                })
                .collect();
            for (k, (bb, lane, r)) in supplies.iter().enumerate() {
                g.edge(0, s_base + k, *r);
                g.edge(s_base + k, lane_in(*bb, *lane), f64::MAX);
            }
            for (k, (j, ins, bb)) in my_picks.iter().enumerate() {
                for lane in 0..2 {
                    g.edge(lane_in(*bb, lane) + 1, k_base + k, f64::MAX);
                }
                let di = my_draws.iter().position(|(jj, _)| jj == j).unwrap();
                g.edge(k_base + k, d_base + di, caps[*ins]);
            }
            let mut sink: Vec<usize> =
                my_draws.iter().enumerate().map(|(k, (_, d))| g.edge(d_base + k, 1, d.1)).collect();
            for (k, (_, o)) in my_outs.iter().enumerate() {
                for lane in 0..2 {
                    g.edge(lane_in(o.2, lane) + 1, o_base + k, f64::MAX);
                }
                sink.push(g.edge(o_base + k, 1, o.1));
            }
            g.run(0, 1);
            let want: Vec<f64> = my_draws.iter().map(|(_, d)| d.1).chain(my_outs.iter().map(|(_, o)| o.1)).collect();
            // Draws picking from other chains too are not required here (indices past the draws are outputs).
            let short = |g: &MaxFlow| {
                (0..sink.len()).any(|k| (k >= my_draws.len() || only_here[k]) && g.flow_on(sink[k]) < want[k] - 1e-6)
            };
            if short(&g) {
                for (k, m) in mine.iter().enumerate() {
                    g.raise(prod_edge[k], (x.belt_full.get(m).copied().unwrap_or(0.0) - x.belt_out[m]) * share(m));
                }
                g.run(0, 1);
            }
            if short(&g) {
                for (_, ins) in &my_ins {
                    failed.insert(*ins);
                }
                // LANE_DEBUG=1: what a chain without a lane-true split has and needs.
                if std::env::var_os("LANE_DEBUG").is_some() {
                    let xs = bs.iter().map(|i| ents[*i].x);
                    let ys = bs.iter().map(|i| ents[*i].y);
                    let (x0, x1) = (xs.clone().min().unwrap(), xs.max().unwrap());
                    let (y0, y1) = (ys.clone().min().unwrap(), ys.max().unwrap());
                    eprintln!(
                        "LANE_DEBUG {} chain of {} belts x {}..{} y {}..{}: producers {} (planned {}, full {}), supplies {}, draws {} over {} pickups, outputs {}",
                        item,
                        bs.len(),
                        x0,
                        x1,
                        y0,
                        y1,
                        mine.len(),
                        fmt2(ksum(mine.iter().map(|m| x.belt_out[m] * share(m)))),
                        fmt2(ksum(mine.iter().map(|m| x.belt_full.get(m).copied().unwrap_or(0.0) * share(m)))),
                        fmt2(ksum(supplies.iter().map(|s| s.2))),
                        fmt2(ksum(my_draws.iter().map(|(_, d)| d.1))),
                        my_picks.len(),
                        fmt2(ksum(my_outs.iter().map(|(_, o)| o.1)))
                    );
                }
                continue;
            }
            for (k, (_, ins)) in my_ins.iter().enumerate() {
                out.insert(*ins, g.flow_on(ins_edge[k]));
            }
        }
        (out, failed)
    }

    /// How a producer on separate belt chains divides its output in the game, per inserter. Each chain pulls what the
    /// consumers downstream of the producer's drop take running flat out, less what producers upstream of the drop
    /// bring it running flat out (they fill its gaps first); a chain gets at most its inserters' share of the
    /// machine's speed, and what one chain cannot take goes to the others (a full belt makes its inserter wait).
    fn split_caps(&self, m: &Key, x: &Alloc) -> IndexMap<usize, f64> {
        let b = x.belts;
        let caps = x.caps;
        let item = &m.1;
        let drop_of = |ins: usize| self.drop_idx(ins);
        let mine = x.to_belt.get(m).unwrap();
        let mut by_chain: IndexMap<Option<usize>, Vec<usize>> = IndexMap::new();
        for &ins in mine {
            by_chain.entry(drop_of(ins).and_then(|d| x.comp.get(&d).copied())).or_default().push(ins);
        }
        // A machine whose outputs are all taken runs as fast as it can: the split only bites at full speed.
        let total = jmax(x.belt_out[m], x.belt_full.get(m).copied().unwrap_or(0.0));
        let all_cap = ksum(mine.iter().map(|i| caps[*i]));
        let chain_cap = |c: &Option<usize>| ksum(by_chain[c].iter().map(|i| caps[*i]));
        let mut pull: IndexMap<Option<usize>, f64> = IndexMap::new();
        for (c, list) in &by_chain {
            let mut down: HashSet<usize> = HashSet::new();
            for d in list.iter().filter_map(|i| drop_of(*i)) {
                down.extend(self.downstream(b, d, None).iter().copied());
            }
            let mut down_draw = 0.0;
            let mut up_draw = 0.0;
            for (j, (it2, _, pickups)) in x.draws.iter().enumerate() {
                if it2 != item {
                    continue;
                }
                for ins in pickups {
                    let Some(bb) = self.pick_idx(*ins) else { continue };
                    if x.comp.get(&bb).copied() != *c {
                        continue;
                    }
                    if down.contains(&bb) {
                        down_draw += x.draw_full[j] / pickups.len() as f64;
                    } else {
                        up_draw += x.draw_full[j] / pickups.len() as f64;
                    }
                }
            }
            for (it2, r, bb) in x.outputs {
                if it2 == item && down.contains(bb) {
                    down_draw += r;
                }
            }
            let mut up_supply = 0.0;
            for (o, o_list) in x.to_belt.iter() {
                if o == m || o.1 != *item {
                    continue;
                }
                for &ins in o_list {
                    let Some(d) = drop_of(ins) else { continue };
                    if x.comp.get(&d).copied() == *c
                        && list
                            .iter()
                            .any(|mi| drop_of(*mi).is_some_and(|md| self.downstream(b, d, None).contains(&md)))
                    {
                        let o_rate = x.belt_full.get(o).copied().unwrap_or_else(|| x.belt_out[o]);
                        up_supply += jmin(caps[ins], o_rate / o_list.len() as f64);
                    }
                }
            }
            for s in self.spec.sources.iter().filter(|s| !s.fluid && s.item == *item) {
                let Some(bb) = self.index_at(s.tile) else { continue };
                if x.comp.get(&bb).copied() == *c
                    && list.iter().any(|mi| drop_of(*mi).is_some_and(|md| self.downstream(b, bb, None).contains(&md)))
                {
                    up_supply += s.rate;
                }
            }
            pull.insert(*c, jmax(0.0, down_draw - jmax(0.0, up_supply - up_draw)));
        }
        // Water-filling: chains that pull less than their inserters' share take what they pull; the rest is shared by
        // the others in proportion to their inserters.
        let mut take: HashMap<Option<usize>, f64> = HashMap::new();
        let mut open: IndexSet<Option<usize>> = by_chain.keys().copied().collect();
        let mut left = total;
        while !open.is_empty() {
            let cap_open = ksum(open.iter().map(chain_cap));
            let limited: Vec<Option<usize>> =
                open.iter().copied().filter(|c| pull[c] < left * chain_cap(c) / cap_open).collect();
            if limited.is_empty() {
                for c in &open {
                    take.insert(*c, left * chain_cap(c) / cap_open);
                }
                break;
            }
            for c in &limited {
                take.insert(*c, pull[c]);
                left -= pull[c];
            }
            open = open.into_iter().filter(|c| !limited.contains(c)).collect();
        }
        if all_cap <= 0.0 {
            return IndexMap::new();
        }
        mine.iter()
            .map(|ins| {
                let c = drop_of(*ins).and_then(|d| x.comp.get(&d).copied());
                (*ins, take.get(&c).copied().unwrap_or(0.0) * caps[*ins] / chain_cap(&c))
            })
            .collect()
    }

    /// Item output ports: a belt of the item on the port tile that leads out of the box.
    fn check_outputs(&self, b: &Belts) {
        let bx = Rect::new(0, 0, self.layout.w, self.layout.h);
        let ents = self.ents;
        for o in self.spec.outputs.iter().filter(|o| !o.fluid) {
            let i = self.index_at(o.tile);
            let e = i.map(|i| &ents[i]);
            match e {
                Some(e) if e.kind.belt_family() => {
                    let i = i.unwrap();
                    if !b.has(i, &o.item) {
                        self.err(ErrorType::OutputMissing, o.tile, format!("no {} reaches its output port", o.item));
                    } else if o.local {
                        let taken = ents.iter().enumerate().any(|(k, it)| {
                            it.kind == Kind::Inserter
                                && self.pick[k] == o.tile
                                && self
                                    .entity_at(self.drop[k])
                                    .is_some_and(|d| d.kind == Kind::Chest || d.kind == Kind::InfinityChest)
                        });
                        if !taken {
                            self.err(
                                ErrorType::OutputMissing,
                                o.tile,
                                format!("nothing takes the {} at its sink into a chest", o.item),
                            );
                        }
                    } else if e.output_tile().map(|t| bx.contains(t)) != Some(false) {
                        self.err(
                            ErrorType::OutputMissing,
                            o.tile,
                            format!("the belt at the {} output port does not lead out of the box", o.item),
                        );
                    }
                }
                _ => self.err(ErrorType::OutputMissing, o.tile, format!("output port of {} has no belt", o.item)),
            }
        }
    }

    // ---- spoilage (Gleba) ----
    /// Whether [ins] takes [item] (no filter, a whitelist of it, or a blacklist without it).
    fn lets(ins: &PlacedEntity, item: &str) -> bool {
        match &ins.item {
            Some(x) => x == item,
            None => match &ins.whitelist {
                Some(wl) => wl.iter().any(|x| x == item),
                None => !ins.blacklist.as_ref().is_some_and(|bl| bl.iter().any(|x| x == item)),
            },
        }
    }

    /// A spoilage drain: from a belt into a chest, filtered to a spoil result or leaving listed items behind.
    fn is_drain(&self, k: usize) -> bool {
        let ins = &self.ents[k];
        if !self.spoilage || ins.kind != Kind::Inserter {
            return false;
        }
        let (Some(pick), Some(drop)) = (self.entity_at(self.pick[k]), self.entity_at(self.drop[k])) else {
            return false;
        };
        pick.kind.belt_family()
            && drop.kind == Kind::Chest
            && (ins.item.as_deref().is_some_and(|x| self.spoil_results.contains(x)) || ins.blacklist.is_some())
    }

    /// What spoils rides to the end of its belt as what it spoils into: every belt that may carry such an item, or that
    /// a machine holding something that spoils puts its output on, needs at each dead end a drain letting that
    /// through; such a machine needs an inserter onto a belt or into a chest that takes its spoilage out.
    fn check_spoilage(&self, b: &Belts) {
        let ents = self.ents;
        let mut prone: BTreeMap<usize, IndexSet<String>> = BTreeMap::new(); // machine -> what spoils into what there
        for (i, m) in ents.iter().enumerate() {
            if m.kind != Kind::Machine {
                continue;
            }
            let Some(mi) = self.info(i) else { continue };
            let rs: IndexSet<String> = mi
                .ingredients
                .iter()
                .chain(mi.outputs().keys())
                .chain(mi.demand.keys())
                .filter_map(|x| gc::spoil_result(x).map(|s| s.to_string()))
                .collect();
            if !rs.is_empty() {
                prone.insert(i, rs);
            }
        }
        let mut carry: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new(); // belt -> spoil results it may carry
        for (bb, items) in b.items.iter() {
            for it in items.iter().filter_map(|x| gc::spoil_result(x)) {
                carry.entry(*bb).or_default().insert(it.to_string());
            }
        }
        for (m, rs) in prone.iter() {
            let outlets: Vec<usize> = (0..ents.len())
                .filter(|k| ents[*k].kind == Kind::Inserter && self.pick_idx(*k) == Some(*m))
                .filter(|k| {
                    let d = self.entity_at(self.drop[*k]);
                    d.is_some_and(|d| d.kind.belt_family() || d.kind == Kind::Chest)
                        && rs.iter().all(|r| Self::lets(&ents[*k], r))
                })
                .collect();
            if outlets.is_empty() {
                self.err(
                    ErrorType::SpoilageClogs,
                    ents[*m].tile(),
                    format!(
                        "{} holds what spoils into {} and no inserter onto a belt or into a chest takes it out",
                        opt(&ents[*m].recipe),
                        kotlin_list(sorted(rs))
                    ),
                );
            }
            for k in outlets {
                if let Some(d) = self.drop_idx(k).filter(|d| ents[*d].kind.belt_family()) {
                    let c = carry.entry(d).or_default();
                    for r in rs {
                        c.insert(r.clone());
                    }
                }
            }
        }
        // Downstream, belt by belt.
        let mut queue: VecDeque<usize> = carry.keys().copied().collect();
        while let Some(bb) = queue.pop_front() {
            let from: Vec<String> = carry.get(&bb).map(|s| s.iter().cloned().collect()).unwrap_or_default();
            for &n in b.next_of(bb) {
                let c = carry.entry(n).or_default();
                let mut changed = false;
                for r in &from {
                    if c.insert(r.clone()) {
                        changed = true;
                    }
                }
                if changed {
                    queue.push_back(n);
                }
            }
        }
        let bx = Rect::new(0, 0, self.layout.w, self.layout.h);
        let mut drains_at: HashMap<Option<usize>, Vec<usize>> = HashMap::new();
        for k in 0..ents.len() {
            if self.is_drain(k) {
                drains_at.entry(self.pick_idx(k)).or_default().push(k);
            }
        }
        for (bb, rs) in carry.iter() {
            let e = &ents[*bb];
            if e.kind == Kind::UgIn || !b.next_of(*bb).is_empty() {
                continue;
            }
            if e.output_tile().map(|t| bx.contains(t)) == Some(false) {
                continue; // leaves the box: a port
            }
            let left: Vec<String> = rs
                .iter()
                .filter(|r| drains_at.get(&Some(*bb)).is_none_or(|ds| !ds.iter().any(|d| Self::lets(&ents[*d], r))))
                .cloned()
                .collect();
            if !left.is_empty() {
                self.stuck.borrow_mut().push(StuckEnd {
                    belt: *bb,
                    results: sorted(&left),
                    items: b.items.get(bb).cloned().unwrap_or_default(),
                });
                self.err(
                    ErrorType::SpoilageStuck,
                    e.tile(),
                    format!("{} would collect at this belt end: no drain takes it", kotlin_list(&left)),
                );
            }
        }
    }

    // ---- heat (Aquilo) ----
    /// Heat pipes join the ports through heat pipes (edge to edge); everything that freezes touches one along an edge.
    fn check_heat(&self) {
        let Some(hs) = &self.spec.heat else { return };
        let pipe_tiles: IndexSet<Tile> =
            self.ents.iter().filter(|e| e.kind == Kind::HeatPipe).map(|e| e.tile()).collect();
        let mut warm: HashSet<Tile> = HashSet::new();
        let mut queue: VecDeque<Tile> = hs.ports.iter().copied().filter(|t| pipe_tiles.contains(t)).collect();
        warm.extend(queue.iter().copied());
        while let Some(t) = queue.pop_front() {
            for d in Dir::ALL {
                let n = t + d;
                if pipe_tiles.contains(&n) && warm.insert(n) {
                    queue.push_back(n);
                }
            }
        }
        for t in &pipe_tiles {
            if !warm.contains(t) {
                self.err(ErrorType::HeatDisconnected, *t, "heat pipe not joined to a heat port".into());
            }
        }
        for e in self.ents.iter().filter(|e| needs_heat(e, hs.poles)) {
            if !edge_neighbours(e).iter().any(|t| warm.contains(t)) {
                self.err(ErrorType::Cold, e.tile(), format!("{} touches no heat pipe joined to the heat port", e.name));
            }
        }
    }

    // ---- 7. power ----
    fn check_power(&self) {
        let ents = self.ents;
        let poles: Vec<usize> = (0..ents.len()).filter(|i| ents[*i].kind == Kind::Pole).collect();
        if !self.spec.require_power {
            return;
        }
        for e in ents.iter() {
            if !matches!(e.kind, Kind::Machine | Kind::Inserter | Kind::Beacon | Kind::Roboport) {
                continue;
            }
            let r = e.rect();
            if !poles.iter().any(|p| self.covers(&ents[*p], &r)) {
                self.err(ErrorType::Unpowered, e.tile(), format!("{} is outside every pole's supply area", e.name));
            }
        }
        if poles.len() > 1 {
            let mut adj: HashMap<usize, Vec<usize>> = poles.iter().map(|p| (*p, vec![])).collect();
            for &(a, bb) in &self.layout.wires {
                let pa = &ents[a];
                let pb = &ents[bb];
                if pa.kind != Kind::Pole || pb.kind != Kind::Pole {
                    continue;
                }
                let reach = jmin(self.g.pole(&pa.name).wire_reach, self.g.pole(&pb.name).wire_reach);
                let d = (pa.x as f64 + pa.w as f64 / 2.0 - pb.x as f64 - pb.w as f64 / 2.0)
                    .hypot(pa.y as f64 + pa.h as f64 / 2.0 - pb.y as f64 - pb.h as f64 / 2.0);
                if d > reach + 1e-9 {
                    self.err(
                        ErrorType::WireTooLong,
                        pa.tile(),
                        format!("wire of {} tiles exceeds reach {}", fmt2(d), fmt2(reach)),
                    );
                }
                adj.get_mut(&a).unwrap().push(bb);
                adj.get_mut(&bb).unwrap().push(a);
            }
            let mut seen: HashSet<usize> = HashSet::new();
            let mut stack = vec![poles[0]];
            while let Some(p) = stack.pop() {
                if seen.insert(p) {
                    stack.extend(adj[&p].iter().copied());
                }
            }
            for p in &poles {
                if !seen.contains(p) {
                    self.err(ErrorType::PolesDisconnected, ents[*p].tile(), "pole is not wired to the rest".into());
                }
            }
        }
    }

    /// Every machine has the beacons in range its planned rate needs (a beacon reaches a machine its supply area
    /// overlaps).
    fn check_beacons(&self) {
        let Some(bs) = &self.spec.beacon else { return };
        let beacons: Vec<&PlacedEntity> = self.ents.iter().filter(|e| e.kind == Kind::Beacon).collect();
        for m in self.ents.iter().filter(|e| e.kind == Kind::Machine) {
            let need = self.spec.machines.get(&m.tile()).map(|s| s.beacon_need).unwrap_or(0);
            if need == 0 {
                continue;
            }
            let have = beacons.iter().filter(|b| in_beacon_range(bs, b.x, b.y, m.x, m.y, m.w, m.h)).count() as i32;
            if have < need {
                self.err(
                    ErrorType::BeaconShort,
                    m.tile(),
                    format!(
                        "{} has {} beacon(s) in range, its rate needs {}",
                        m.recipe.as_deref().unwrap_or(&m.name),
                        have,
                        need
                    ),
                );
            }
        }
    }

    fn covers(&self, pole: &PlacedEntity, r: &Rect) -> bool {
        let s = self.g.pole(&pole.name).supply_half;
        let cx = pole.x as f64 + pole.w as f64 / 2.0;
        let cy = pole.y as f64 + pole.h as f64 / 2.0;
        // Overlap of open intervals: touching edges do not count.
        (r.x as f64) < cx + s && ((r.x + r.w) as f64) > cx - s && (r.y as f64) < cy + s && ((r.y + r.h) as f64) > cy - s
    }

    // ---- 8. fluids ----
    /// Rebuilds fluid networks: pipes join adjacent pipes, pipe-to-ground ends join along their open side and to their
    /// pair, and a pipe on a machine's connection tile joins that connection. Each network may carry one fluid, every
    /// used input needs a supply of its fluid, every used output a consumer or a drain, and no pipe may touch a
    /// connection the recipe does not use.
    fn check_fluids(&self) {
        let ents = self.ents;
        let empty: IndexMap<String, i32> = IndexMap::new();
        let conns: Vec<(usize, Vec<ConnTile>)> = (0..ents.len())
            .filter(|i| ents[*i].kind == Kind::Machine)
            .map(|i| {
                let m = &ents[i];
                let info = self.info(i);
                let fin = info.map(|x| &x.fluid_in).unwrap_or(&empty);
                let fout = info.map(|x| &x.fluid_out).unwrap_or(&empty);
                (i, connections_of(&self.g, &m.name, m.w, m.h, fin, fout, m.x, m.y, m.dir.ordinal() as i32, m.mirror))
            })
            .collect();
        if self.spec.fluid_mode == "manual" {
            for (_, cs) in &conns {
                for c in cs.iter().filter(|c| c.fluid.is_some()) {
                    if let Some(it) = self.entity_at(c.tile) {
                        self.err(
                            ErrorType::FluidBlocked,
                            c.tile,
                            format!("fluid connection must stay free for manual piping, found {}", it.name),
                        );
                    }
                }
            }
            return;
        }
        // (An overflow valve joins only what lies in front of and behind it.)
        let is_pipe = |k: Kind| matches!(k, Kind::Pipe | Kind::PipeUg | Kind::InfinityPipe | Kind::Valve);
        let pipes: Vec<usize> = (0..ents.len()).filter(|i| is_pipe(ents[*i].kind)).collect();
        let opens_to = |i: usize, d: Dir| match ents[i].kind {
            Kind::PipeUg => ents[i].dir == d,
            Kind::Valve => ents[i].dir.axis() == d.axis(),
            _ => true,
        };
        // Union-find over pipe entities and machine connections (ids after the entities).
        let conn_list: Vec<(usize, &ConnTile)> =
            conns.iter().flat_map(|(m, cs)| cs.iter().map(move |c| (*m, c))).collect();
        let n0 = ents.len();
        let mut parent: Vec<usize> = (0..n0 + conn_list.len()).collect();
        fn find(parent: &mut [usize], x: usize) -> usize {
            let mut a = x;
            while parent[a] != a {
                parent[a] = parent[parent[a]];
                a = parent[a];
            }
            a
        }
        fn join(parent: &mut [usize], a: usize, b: usize) {
            let ra = find(parent, a);
            let rb = find(parent, b);
            if ra != rb {
                parent[ra] = rb;
            }
        }
        for &i in &pipes {
            let e = &ents[i];
            for d in Dir::ALL {
                let Some(j) = self.index_at(e.tile() + d) else { continue };
                if is_pipe(ents[j].kind) && opens_to(i, d) && opens_to(j, d.opposite()) {
                    join(&mut parent, i, j);
                }
            }
            // Pipe-to-ground pairing: the first pipe-to-ground on the axis behind the open side.
            if e.kind == Kind::PipeUg {
                let back = e.dir.opposite();
                for k in 1..=gc::PIPE_TO_GROUND_GAP + 1 {
                    let Some(j) = self.index_at(e.tile().step(back, k)) else { continue };
                    let o = &ents[j];
                    if o.kind != Kind::PipeUg || o.dir.axis() != e.dir.axis() {
                        continue;
                    }
                    if o.dir == back {
                        join(&mut parent, i, j);
                    }
                    break;
                }
            }
        }
        // Storage tanks join through their corner connections: to a pipe that opens back, a machine connection that
        // points at it, or another tank's connection facing it.
        let tanks: Vec<usize> = (0..ents.len()).filter(|i| ents[*i].kind == Kind::Tank).collect();
        let tank_opens = |i: usize| -> Vec<(Tile, Dir)> {
            let t = &ents[i];
            gc::storage_tank_connections(t.dir).into_iter().map(|(o, d)| (Tile::new(t.x + o.x, t.y + o.y), d)).collect()
        };
        for &i in &tanks {
            for (t, d) in tank_opens(i) {
                let Some(j) = self.index_at(t + d) else { continue };
                if is_pipe(ents[j].kind) && opens_to(j, d.opposite()) {
                    join(&mut parent, i, j);
                }
                if ents[j].kind == Kind::Tank && tank_opens(j).iter().any(|(u, e)| *u == t + d && *e == d.opposite()) {
                    join(&mut parent, i, j);
                }
            }
        }
        let mut attached = vec![false; conn_list.len()];
        for (k, (_, c)) in conn_list.iter().enumerate() {
            let Some(j) = self.index_at(c.tile) else { continue };
            if is_pipe(ents[j].kind) && opens_to(j, c.side.opposite()) {
                join(&mut parent, n0 + k, j);
                attached[k] = true;
            }
            if ents[j].kind == Kind::Tank && tank_opens(j).iter().any(|(u, e)| *u == c.tile && *e == c.side.opposite())
            {
                join(&mut parent, n0 + k, j);
                attached[k] = true;
            }
        }
        // Connections of one box are one network through it (Py's soil extractor passes water from east to west).
        let mut boxes: IndexMap<(usize, bool, i32), Vec<usize>> = IndexMap::new();
        for (k, (m, c)) in conn_list.iter().enumerate() {
            boxes.entry((*m, c.flow == Flow::Output, c.index)).or_default().push(k);
        }
        for ks in boxes.values() {
            for w in ks.windows(2) {
                join(&mut parent, n0 + w[0], n0 + w[1]);
            }
        }
        // What each network holds.
        let mut supplies: BTreeMap<usize, IndexSet<String>> = BTreeMap::new();
        let mut drains: BTreeMap<usize, IndexSet<String>> = BTreeMap::new();
        for &i in &pipes {
            let e = &ents[i];
            if e.kind == Kind::InfinityPipe {
                if let Some(f) = &e.fluid {
                    let r = find(&mut parent, i);
                    let to = if e.drain { &mut drains } else { &mut supplies };
                    to.entry(r).or_default().insert(f.clone());
                }
            }
        }
        for s in self.spec.sources.iter().filter(|s| s.fluid) {
            match self.index_at(s.tile).filter(|i| is_pipe(ents[*i].kind)) {
                None => self.err(ErrorType::FluidMissing, s.tile, format!("fluid port of {} has no pipe", s.item)),
                Some(i) => {
                    let r = find(&mut parent, i);
                    supplies.entry(r).or_default().insert(s.item.clone());
                }
            }
        }
        for o in self.spec.outputs.iter().filter(|o| o.fluid) {
            match self.index_at(o.tile).filter(|i| is_pipe(ents[*i].kind)) {
                None => {
                    self.err(ErrorType::OutputMissing, o.tile, format!("fluid output port of {} has no pipe", o.item))
                }
                // (A local one leaves through the building that destroys it: its connection is the drain.)
                Some(i) => {
                    if !o.local {
                        let r = find(&mut parent, i);
                        drains.entry(r).or_default().insert(o.item.clone());
                    }
                }
            }
        }
        // A fluid void (a local sink's sinkhole or exhaust pipe) takes its fluid at any temperature, under the game's
        // name: it drains whatever variant of that fluid its network carries.
        let is_void = |m: usize| self.g.is_fluid_void_recipe(ents[m].recipe.as_deref());
        for (k, (m, c)) in conn_list.iter().enumerate() {
            if !attached[k] {
                continue;
            }
            let r = find(&mut parent, n0 + k);
            let Some(f) = &c.fluid else {
                self.err(
                    ErrorType::FluidLeak,
                    c.tile,
                    format!("a pipe touches an unused fluid connection of {}", opt(&ents[*m].recipe)),
                );
                continue;
            };
            if is_void(*m) && c.flow != Flow::Output {
                continue;
            }
            if c.flow == Flow::Output {
                supplies.entry(r).or_default().insert(f.clone());
            } else {
                drains.entry(r).or_default().insert(f.clone());
            }
        }
        for (k, (m, c)) in conn_list.iter().enumerate() {
            let Some(f) = &c.fluid else { continue };
            if !attached[k] || !is_void(*m) || c.flow == Flow::Output {
                continue;
            }
            let r = find(&mut parent, n0 + k);
            let gname = game_name(f);
            let mut add: Vec<String> = supplies
                .get(&r)
                .map(|s| s.iter().filter(|x| game_name(x) == gname).cloned().collect())
                .unwrap_or_default();
            if add.is_empty() {
                add.push(f.clone());
            }
            let d = drains.entry(r).or_default();
            for a in add {
                d.insert(a);
            }
        }
        let mut roots: IndexSet<usize> = supplies.keys().copied().collect();
        roots.extend(drains.keys().copied());
        for r in roots {
            let mut all: IndexSet<String> = supplies.get(&r).cloned().unwrap_or_default();
            if let Some(d) = drains.get(&r) {
                all.extend(d.iter().cloned());
            }
            if all.len() > 1 {
                let at = pipes
                    .iter()
                    .find(|p| find(&mut parent, **p) == r)
                    .map(|p| ents[*p].tile())
                    .unwrap_or(Tile::new(0, 0));
                self.err(
                    ErrorType::FluidMix,
                    at,
                    format!("fluids {} share one pipe network", kotlin_list(sorted(&all))),
                );
            }
        }
        self.check_circuit_wires();
        // A machine working on a fluid condition is wired to a tank or pipe on the pipes that bring it that fluid (each
        // reads its own contents, which follow the fill level of its whole pipe network).
        let mut input_root: HashMap<(usize, String), usize> = HashMap::new();
        for (k, (m, c)) in conn_list.iter().enumerate() {
            if let Some(f) = &c.fluid {
                if c.flow == Flow::Input && attached[k] {
                    input_root.insert((*m, f.clone()), find(&mut parent, n0 + k));
                }
            }
        }
        let tank_roots: HashMap<usize, usize> = (0..ents.len())
            .filter(|i| ents[*i].kind == Kind::Tank || is_pipe(ents[*i].kind))
            .map(|i| (i, find(&mut parent, i)))
            .collect();
        for (m, me) in ents.iter().enumerate() {
            let Some(cond) = me.circuit.as_ref().filter(|c| c.fluid) else { continue };
            let f = &cond.signal;
            let want = input_root.get(&(m, f.clone()));
            let wired: Vec<usize> =
                self.circuit_network_of(m).into_iter().filter(|j| tank_roots.contains_key(j)).collect();
            match want {
                None => self.err(
                    ErrorType::Circuit,
                    ents[m].tile(),
                    format!("{} works on a {} condition but takes no {} from pipes", opt(&ents[m].recipe), f, f),
                ),
                Some(w) => {
                    if !wired.iter().any(|j| tank_roots[j] == *w) {
                        self.err(
                            ErrorType::Circuit,
                            ents[m].tile(),
                            format!(
                                "{} works on a {} condition but no tank or pipe on its {} pipes is wired to it",
                                opt(&ents[m].recipe),
                                f,
                                f
                            ),
                        );
                    }
                }
            }
        }
        // Per box: one with two connections (Py's soil extractor) is fed through either.
        for ks in boxes.values() {
            let k = ks.iter().copied().find(|k| attached[*k]).unwrap_or(ks[0]);
            let (m, c) = conn_list[k];
            let Some(f) = &c.fluid else { continue };
            let r = find(&mut parent, n0 + k);
            let linked = attached[k];
            let tiny = self
                .info(m)
                .and_then(|x| x.fluid_demand.as_ref())
                .and_then(|d| d.get(f))
                .is_some_and(|v| *v <= TINY_RATE);
            let supplied = if is_void(m) {
                supplies.get(&r).is_some_and(|s| s.iter().any(|x| game_name(x) == game_name(f)))
            } else {
                supplies.get(&r).is_some_and(|s| s.contains(f))
            };
            if c.flow == Flow::Input && !tiny && (!linked || !supplied) {
                self.err(ErrorType::FluidMissing, c.tile, format!("{} gets no {} here", opt(&ents[m].recipe), f));
            }
            if c.flow == Flow::Output && (!linked || !drains.get(&r).is_some_and(|d| d.contains(f))) {
                self.err(
                    ErrorType::FluidStuck,
                    c.tile,
                    format!("{} outputs {} with nowhere to go", opt(&ents[m].recipe), f),
                );
            }
        }
    }

    /// Entities on the same red or green circuit network as entity [i] (itself included).
    fn circuit_network_of(&self, i: usize) -> HashSet<usize> {
        let mut out = HashSet::new();
        for adj in &self.circuit_adj {
            let mut seen = HashSet::from([i]);
            let mut q = VecDeque::from([i]);
            while let Some(c) = q.pop_front() {
                if let Some(ns) = adj.get(&c) {
                    for n in ns {
                        if seen.insert(*n) {
                            q.push_back(*n);
                        }
                    }
                }
            }
            out.extend(seen);
        }
        out
    }

    /// Circuit wires no longer than wire reach.
    fn check_circuit_wires(&self) {
        for &(a, b, _) in &self.layout.circuit_wires {
            let ea = &self.ents[a];
            let eb = &self.ents[b];
            let d = (ea.x as f64 + ea.w as f64 / 2.0 - eb.x as f64 - eb.w as f64 / 2.0)
                .hypot(ea.y as f64 + ea.h as f64 / 2.0 - eb.y as f64 - eb.h as f64 / 2.0);
            if d > gc::CIRCUIT_WIRE_REACH + 1e-9 {
                self.err(
                    ErrorType::Circuit,
                    ea.tile(),
                    format!("a circuit wire to {} at {} is {} tiles long", eb.name, eb.tile(), fixed(d, 1)),
                );
            }
        }
    }
}

/// What [Validator::allocate_producers] works from.
struct Alloc<'b> {
    belts: &'b Belts,
    comp: &'b HashMap<usize, usize>,
    belt_out: &'b HashMap<Key, f64>,
    belt_full: &'b HashMap<Key, f64>,
    to_belt: &'b IndexMap<Key, Vec<usize>>,
    caps: &'b [f64],
    /// Machine draws: (item, items/s, consumer inserters that may serve it).
    draws: &'b [DrawRow],
    /// Output ports: (item, items/s, belt).
    outputs: &'b [OutRow],
    /// What each draw takes running flat out.
    draw_full: &'b [f64],
}

/// Demand below each belt, for splitting at splitters (memoized; a belt being worked on counts its own).
struct Walk<'e> {
    est: &'e HashMap<usize, IndexMap<String, f64>>,
    below: HashMap<usize, f64>,
    below_item: HashMap<(usize, String), f64>,
}

impl Walk<'_> {
    fn est_at(&self, i: usize) -> f64 {
        self.est.get(&i).map(|m| ksum(m.values().copied())).unwrap_or(0.0)
    }
}
