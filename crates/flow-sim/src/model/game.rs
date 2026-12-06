//! Rules of the game the check's build depends on, measured on Factorio 2.1 (tools/flow-sim's probes, 2026-12-06):
//! the order a search of the surface lists entities in, the order Lua's `pairs` walks a table in, how far a circuit
//! wire reaches between two entities, and which entities a pole powers.

use super::check::Builder;
use super::protos::rotate_box;
use indexmap::IndexMap;
use std::hash::Hash;

/// A table key as Factorio's Lua orders it.
pub trait LuaKey: Hash + Eq + Clone {
    /// The key where it is a positive integer of at most 1024 (the game walks those first, in order).
    fn small(&self) -> Option<u64>;
}

impl LuaKey for u64 {
    fn small(&self) -> Option<u64> {
        (1..=1024).contains(self).then_some(*self)
    }
}

impl LuaKey for String {
    fn small(&self) -> Option<u64> {
        None
    }
}

/// A Lua table as the check fills it, walked in the game's `pairs` order: positive integer keys up to 1024 first,
/// in ascending order, then every other key in the order it was first set. (Measured: keys 517, 23, 1001, 64 come
/// back as 23, 64, 517, 1001; keys 2070, 774, 2763 as 774, 2070, 2763; string keys in the order they were set.)
#[derive(Clone, Debug)]
pub struct LuaMap<K: LuaKey, V> {
    m: IndexMap<K, V>,
}

impl<K: LuaKey, V> Default for LuaMap<K, V> {
    fn default() -> Self {
        LuaMap { m: IndexMap::new() }
    }
}

impl<K: LuaKey, V> LuaMap<K, V> {
    pub fn get(&self, k: &K) -> Option<&V> {
        self.m.get(k)
    }

    pub fn contains(&self, k: &K) -> bool {
        self.m.contains_key(k)
    }

    pub fn insert(&mut self, k: K, v: V) {
        self.m.insert(k, v);
    }

    pub fn is_empty(&self) -> bool {
        self.m.is_empty()
    }

    pub fn len(&self) -> usize {
        self.m.len()
    }

    /// The value at [k], set to the default first where there is none (`t[k] = t[k] or {}`).
    pub fn at(&mut self, k: K) -> &mut V
    where
        V: Default,
    {
        self.m.entry(k).or_default()
    }

    /// The entries in `pairs` order.
    pub fn pairs(&self) -> Vec<(&K, &V)> {
        let mut small: Vec<(u64, &K, &V)> = vec![];
        let mut rest: Vec<(&K, &V)> = vec![];
        for (k, v) in &self.m {
            match k.small() {
                Some(n) => small.push((n, k, v)),
                None => rest.push((k, v)),
            }
        }
        small.sort_by_key(|x| x.0);
        small.into_iter().map(|(_, k, v)| (k, v)).chain(rest).collect()
    }

    pub fn keys(&self) -> Vec<K> {
        self.pairs().into_iter().map(|(k, _)| k.clone()).collect()
    }
}

/// A set as a Lua table of `true`s.
pub type LuaSet<K> = LuaMap<K, ()>;

impl<K: LuaKey> LuaMap<K, ()> {
    pub fn add(&mut self, k: K) {
        self.m.entry(k).or_insert(());
    }
}

/// The game's spatial order (what find_entities_filtered returns, and so the export's entity order): chunks column
/// by column, inside a chunk cells of 2x2 tiles column by column, inside a cell the newest entity first; an entity
/// counts at the top-left tile its collision box touches. (Measured on four layouts of 100 to 2,300 entities: every
/// entity in the game's place.)
pub fn order_key(bbox: &[f64; 4], id: u64) -> (i64, i64, i64, i64, std::cmp::Reverse<u64>) {
    let x = bbox[0].floor() as i64;
    let y = bbox[1].floor() as i64;
    (x.div_euclid(32), y.div_euclid(32), x.div_euclid(2), y.div_euclid(2), std::cmp::Reverse(id))
}

fn gap(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let dx = (a[0] - b[2]).max(b[0] - a[2]).max(0.0);
    let dy = (a[1] - b[3]).max(b[1] - a[3]).max(0.0);
    (dx * dx + dy * dy).sqrt()
}

impl Builder<'_> {
    /// The valid entities that [keep] accepts, in the game's spatial order.
    pub fn game_order(&self, keep: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut v: Vec<usize> = (0..self.s.ents.len()).filter(|&i| self.s.ents[i].valid && keep(i)).collect();
        v.sort_by_key(|&i| order_key(&self.s.ents[i].bbox, self.s.ents[i].id));
        v
    }

    fn selection(&self, i: usize) -> [f64; 4] {
        let e = &self.s.ents[i];
        let b = self.protos.entities.get(&e.name).map(|p| rotate_box(p.selection_box, e.dir)).unwrap_or([0.0; 4]);
        [e.pos.0 + b[0], e.pos.1 + b[1], e.pos.0 + b[2], e.pos.1 + b[3]]
    }

    fn reach(&self, i: usize) -> f64 {
        self.protos.entities.get(&self.s.ents[i].name).map(|p| p.circuit_distance).unwrap_or(0.0)
    }

    /// LuaWireConnector::can_wire_reach between circuit connectors of [a] and [b]: within the smaller of their
    /// reaches, from centre to centre between two poles, else between their selection boxes. (Measured on 700 pairs
    /// of poles, combinators, inserters, belts, chests and machines: all as the game has them.)
    pub fn can_wire_reach(&self, a: usize, b: usize) -> bool {
        let r = self.reach(a).min(self.reach(b));
        let (ea, eb) = (&self.s.ents[a], &self.s.ents[b]);
        let d = if ea.kind == "electric-pole" && eb.kind == "electric-pole" {
            ((ea.pos.0 - eb.pos.0).powi(2) + (ea.pos.1 - eb.pos.1).powi(2)).sqrt()
        } else {
            gap(&self.selection(a), &self.selection(b))
        };
        d <= r + 1e-9
    }

    /// The poles of a network with a power source (the energy interfaces the check adds), each with its supply area.
    pub fn powered_areas(&self) -> Vec<[f64; 4]> {
        let mut seen = vec![false; self.s.ents.len()];
        let mut todo: Vec<usize> = self.hubs.iter().copied().filter(|&h| self.s.ents[h].valid).collect();
        for &h in &todo {
            seen[h] = true;
        }
        let mut out = vec![];
        while let Some(p) = todo.pop() {
            let e = &self.s.ents[p];
            let d = self.protos.entities.get(&e.name).map(|q| q.supply_area).unwrap_or(0.0);
            out.push([e.pos.0 - d, e.pos.1 - d, e.pos.0 + d, e.pos.1 + d]);
            for &q in &e.copper {
                if !seen[q] && self.s.ents[q].valid {
                    seen[q] = true;
                    todo.push(q);
                }
            }
        }
        out
    }

    /// LuaEntity::is_connected_to_electric_network right after the build: its collision box reaches into a powered
    /// pole's supply area. (Measured: a combinator a tile outside a medium pole's 7x7 area is not connected, one
    /// overlapping it is; one under a pole of a network with no source is not.)
    pub fn powered(&self, i: usize, areas: &[[f64; 4]]) -> bool {
        let b = &self.s.ents[i].bbox;
        areas.iter().any(|a| super::geom::overlaps(a, b))
    }

    /// LuaSurface::find_non_colliding_position(name, centre, radius, precision): the first position, in the game's
    /// search order, where the entity's collision box (at that very position, not snapped to the grid) meets nothing
    /// it collides with. Measured: the centre itself when free; else rings at distance d = precision, 2 precision, ...
    /// up to the radius, each walked as (-d,-d), (-d,+d), (+d,-d), then for i from -d+precision to d-precision:
    /// (i,-d), (i,+d), (-d,i), (+d,i), and last (+d,+d). Positions are the game's fixed point (1/256 of a tile).
    pub fn find_non_colliding_position(
        &self,
        name: &str,
        centre: (f64, f64),
        radius: f64,
        precision: f64,
    ) -> Option<(f64, f64)> {
        let p = self.protos.entities.get(name)?;
        let fix = |v: f64| (v * 256.0).round() / 256.0;
        let c = (fix(centre.0), fix(centre.1));
        let free = |o: (f64, f64)| {
            let at = (c.0 + o.0, c.1 + o.1);
            self.s.can_place(self.protos, p, at, 0).then_some(at)
        };
        if let Some(at) = free((0.0, 0.0)) {
            return Some(at);
        }
        let mut k = 1;
        loop {
            let d = k as f64 * precision;
            if d > radius + 1e-9 {
                return None;
            }
            let mut ring = vec![(-d, -d), (-d, d), (d, -d)];
            for j in 1..2 * k {
                let i = -d + j as f64 * precision;
                ring.extend([(i, -d), (i, d), (-d, i), (d, i)]);
            }
            ring.push((d, d));
            if let Some(at) = ring.into_iter().find_map(free) {
                return Some(at);
            }
            k += 1;
        }
    }
}
