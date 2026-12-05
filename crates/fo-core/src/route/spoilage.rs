//! Port of src/main/kotlin/route/Spoilage.kt (Gleba spoilage, spoilage.mode "drain"). Items that spoil on a belt ride
//! on to its end as what they spoil into, so every dead end of a belt that may carry such an item gets a drain: a
//! filter inserter taking it into a chest. A machine whose ingredients, fuel or products spoil hands the spoilage out
//! with its products (see the path finder's output inserters and direct insertion), so the belts its products go on
//! carry it too.

use crate::config::RunConfiguration;
use crate::data::game_constants::{game, spoil_result, spoils};
use crate::geom::{Dir, Kind, Layout, PlacedEntity, Tile};
use crate::plan::MachineInstance;
use crate::validate::{spoilage_ends, ValidationSpec};
use indexmap::IndexSet;
use std::collections::{HashMap, HashSet, VecDeque};

/// Whether anything going into or out of [m] spoils (its fuel counts: a biochamber's nutrients).
pub fn spoil_prone(m: &MachineInstance) -> bool {
    m.demand.keys().any(|k| spoils(k)) || m.item_products().keys().any(|k| spoils(k))
}

/// What spoils into what around [m]: the spoil results of its ingredients and products.
pub fn spoil_results(m: &MachineInstance) -> IndexSet<String> {
    m.demand.keys().chain(m.item_products().keys()).filter_map(|k| spoil_result(k)).map(String::from).collect()
}

/// Drains placed, and the dead ends left without one.
#[derive(Clone, Debug, PartialEq)]
pub struct DrainResult {
    pub ok: bool,
    pub drains: Vec<PlacedEntity>,
    pub stuck: Vec<Tile>,
}

/// A tile of a belt run on from a dead end, and the way the belt heads onto it.
type St = (Tile, Dir);

/// What the drains so far take, and how to find room for the next.
struct Room<'a> {
    by_tile: HashMap<Tile, &'a PlacedEntity>,
    blocked: &'a IndexSet<Tile>,
    taken: HashSet<Tile>,
    w: i32,
    h: i32,
    inserter: String,
    chest: &'a str,
}

impl Room<'_> {
    fn free(&self, t: Tile) -> bool {
        (0..self.w).contains(&t.x)
            && (0..self.h).contains(&t.y)
            && !self.by_tile.contains_key(&t)
            && !self.blocked.contains(&t)
            && !self.taken.contains(&t)
    }

    /// Nothing belt-like pushes into [t] (a belt we lay there must not be fed by another).
    fn quiet(&self, t: Tile, from: Tile) -> bool {
        !Dir::ALL.into_iter().any(|d| {
            let u = t + d;
            u != from && self.by_tile.get(&u).is_some_and(|e| e.kind.belt_family() && e.output_tile() == Some(t))
        })
    }

    /// A drain picking from the belt on [b] that arrived heading [h]: the inserter and its chest; or none.
    fn drain_at(
        &self,
        b: Tile,
        h: Dir,
        item: Option<&str>,
        blacklist: Option<&Vec<String>>,
    ) -> Option<Vec<PlacedEntity>> {
        for d in Dir::ALL.into_iter().filter(|&d| d != h.opposite()) {
            let ins = b + d;
            let chest = ins + d;
            if self.free(ins) && self.free(chest) {
                return Some(vec![
                    PlacedEntity {
                        item: item.map(String::from),
                        blacklist: blacklist.cloned(),
                        ..PlacedEntity::new(&self.inserter, Kind::Inserter, ins.x, ins.y, d.opposite())
                    },
                    PlacedEntity::new(self.chest, Kind::Chest, chest.x, chest.y, Dir::N),
                ]);
            }
        }
        None
    }
}

/// [st] and the tiles before it back to where the run started, latest first (Kotlin's `generateSequence` over prev).
fn path_back(st: St, prev: &HashMap<St, Option<St>>) -> Vec<St> {
    let mut path = vec![st];
    while let Some(Some(p)) = prev.get(path.last().expect("a tile")) {
        path.push(*p);
    }
    path
}

/// A drain at every belt end where spoilage would collect, as the validator reads the layout ([spoilage_ends]: its
/// items, lane pairs and all), on free box tiles not in [blocked]: beside the last belt a filter inserter facing it
/// and a chest behind; where there is no room, the belt runs on a few tiles over free ones to where there is. One
/// spoil result there: a filter for it; several: a blacklist of the belt's own items.
pub fn place_drains(
    entities: &[PlacedEntity],
    config: &RunConfiguration,
    w: i32,
    h: i32,
    blocked: &IndexSet<Tile>,
    spec: &ValidationSpec,
) -> DrainResult {
    let ends = spoilage_ends(&Layout::new(w, h, entities.to_vec()), spec);
    if ends.is_empty() {
        return DrainResult { ok: true, drains: Vec::new(), stuck: Vec::new() };
    }
    let g = game();
    let mut by_tile: HashMap<Tile, &PlacedEntity> = HashMap::new();
    for e in entities {
        for t in e.rect().iter_tiles() {
            by_tile.insert(t, e);
        }
    }
    let inserter = config
        .inserters
        .allowed
        .iter()
        .filter(|n| g.inserter(n).filterable)
        .min_by_key(|n| g.inserter(n).tier_cost)
        .cloned()
        .unwrap_or_else(|| "fast-inserter".to_string());
    let mut room = Room { by_tile, blocked, taken: HashSet::new(), w, h, inserter, chest: &config.spoilage.chest };
    let mut drains: Vec<PlacedEntity> = Vec::new();
    let mut stuck: Vec<Tile> = Vec::new();
    for end in &ends {
        let b = &entities[end.belt];
        let item = if end.results.len() == 1 { Some(end.results[0].as_str()) } else { None };
        let blacklist: Option<Vec<String>> = if item.is_none() {
            let mut l: Vec<String> = end.items.iter().filter(|i| !end.results.contains(i)).cloned().collect();
            l.sort();
            Some(l)
        } else {
            None
        };
        if let Some(es) = room.drain_at(b.tile(), b.dir, item, blacklist.as_ref()) {
            for e in &es {
                room.taken.insert(e.tile());
            }
            drains.extend(es);
            continue;
        }
        // Run the belt on over free tiles (up to six) to where a drain fits.
        let mut prev: HashMap<St, Option<St>> = HashMap::new();
        let start = b.tile() + b.dir;
        if !room.free(start) || !room.quiet(start, b.tile()) {
            stuck.push(b.tile());
            continue;
        }
        let mut queue: VecDeque<St> = VecDeque::from([(start, b.dir)]);
        prev.insert((start, b.dir), None);
        let mut found: Option<(St, Vec<PlacedEntity>)> = None;
        while let Some(cur) = queue.pop_front() {
            let path = path_back(cur, &prev);
            if path.len() > 6 {
                continue;
            }
            let on_path: HashSet<Tile> = path.iter().map(|s| s.0).collect();
            for &t in &on_path {
                room.taken.insert(t);
            }
            // The last new belt is a dead end: it points at nothing belt-like (it would feed it, or change its shape).
            let ahead = cur.0 + cur.1;
            let dead_end = !room.by_tile.get(&ahead).is_some_and(|e| e.kind.belt_family()) && !on_path.contains(&ahead);
            let es = if dead_end { room.drain_at(cur.0, cur.1, item, blacklist.as_ref()) } else { None };
            for t in &on_path {
                room.taken.remove(t);
            }
            if let Some(es) = es {
                found = Some((cur, es));
                break;
            }
            for nh in [cur.1, cur.1.cw(), cur.1.ccw()] {
                let n: St = (cur.0 + nh, nh);
                if prev.contains_key(&n) || on_path.contains(&n.0) || !room.free(n.0) || !room.quiet(n.0, cur.0) {
                    continue;
                }
                prev.insert(n, Some(cur));
                queue.push_back(n);
            }
        }
        let Some((last, es)) = found else {
            stuck.push(b.tile());
            continue;
        };
        let mut path = path_back(last, &prev);
        path.reverse();
        // Each new belt heads to the next tile; the last ends where the drain picks from it.
        let belt = g.tier_of_entity(&b.name).map(|t| t.belt.clone()).unwrap_or_else(|| b.name.clone());
        for (i, st) in path.iter().enumerate() {
            let heading = if i + 1 < path.len() { path[i + 1].1 } else { st.1 };
            drains.push(PlacedEntity { net: b.net, ..PlacedEntity::new(&belt, Kind::Belt, st.0.x, st.0.y, heading) });
            room.taken.insert(st.0);
        }
        for e in &es {
            room.taken.insert(e.tile());
        }
        drains.extend(es);
    }
    DrainResult { ok: stuck.is_empty(), drains, stuck }
}
