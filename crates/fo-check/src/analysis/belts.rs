//! Port of tools/factorio-verify/starve.py Factory: the belts, machines and inserters of a check's dump (a report
//! written with --dump: dump_belts, dump_inserters), as tiles, and which belt feeds which.
//!
//! A belt runs onto the belt in front of it (each tile of a splitter onto the tile in front of that tile), unless that
//! one faces it head-on, is an underground exit facing the same way (its back is closed) or an underground entrance
//! from the side. An underground entrance runs onto the first matching exit within its reach.

use super::{list, num, s, GameData};
use indexmap::IndexSet;
use serde_json::Value;
use std::collections::HashMap;

/// A tile: whole coordinates (the floor of a position).
pub type Tile = (i64, i64);

/// The tile a position is on.
pub fn tile(x: f64, y: f64) -> Tile {
    (x.floor() as i64, y.floor() as i64)
}

/// A step in direction [d] (Factorio 2's 16 directions: north 0, east 4, south 8, west 12).
fn step(d: i64) -> Option<Tile> {
    match d {
        0 => Some((0, -1)),
        4 => Some((1, 0)),
        8 => Some((0, 1)),
        12 => Some((-1, 0)),
        _ => None,
    }
}

/// A belt piece of the dump: a belt, an underground belt or a splitter.
#[derive(Clone, Debug)]
pub struct Belt<'a> {
    pub v: &'a Value,
    pub name: &'a str,
    pub dir: i64,
    /// An underground belt's end: "input" or "output".
    pub ug: Option<&'a str>,
    /// The tiles it covers (two for a splitter).
    pub tiles: Vec<Tile>,
}

impl Belt<'_> {
    /// Items of [item] on its lanes.
    pub fn holds(&self, item: &str) -> f64 {
        crate::py::fsum(list(self.v.get("lanes")).iter().map(|l| num(l.get(item))))
    }
}

/// The factory as a grid: belts by tile, machines by tile, inserters by the tiles they pick up from and drop on, and
/// each belt's belts downstream and upstream.
pub struct Factory<'a> {
    pub belts: Vec<Belt<'a>>,
    /// The belt on each tile (a later one on the same tile wins, as in the script's dict).
    pub cell: HashMap<Tile, usize>,
    pub machines: &'a [Value],
    /// Each machine's side in tiles.
    pub sizes: Vec<i64>,
    /// The machine on each tile.
    pub mach: HashMap<Tile, usize>,
    pub inserters: &'a [Value],
    /// Inserters by the tile they pick up from, and by the tile they drop on.
    pub pick: HashMap<Tile, Vec<usize>>,
    pub drop: HashMap<Tile, Vec<usize>>,
    pub next: Vec<Vec<usize>>,
    pub prev: Vec<Vec<usize>>,
}

impl<'a> Factory<'a> {
    pub fn new(report: &'a Value, data: &GameData) -> Factory<'a> {
        let belts: Vec<Belt> = list(report.get("dump_belts"))
            .iter()
            .map(|b| {
                let name = s(b.get("n"));
                let dir = num(b.get("d")) as i64;
                let (x, y) = (num(b.get("x")), num(b.get("y")));
                let tiles = if name.ends_with("splitter") {
                    if dir == 0 || dir == 8 {
                        vec![tile(x - 0.5, y), tile(x + 0.5, y)]
                    } else {
                        vec![tile(x, y - 0.5), tile(x, y + 0.5)]
                    }
                } else {
                    vec![tile(x, y)]
                };
                Belt { v: b, name, dir, ug: b.get("t").and_then(Value::as_str), tiles }
            })
            .collect();
        let mut cell = HashMap::new();
        for (i, b) in belts.iter().enumerate() {
            for t in &b.tiles {
                cell.insert(*t, i);
            }
        }
        let machines = list(report.get("machines"));
        let sizes: Vec<i64> = machines.iter().map(|m| data.size_of(s(m.get("name")))).collect();
        let mut mach = HashMap::new();
        for (i, m) in machines.iter().enumerate() {
            for t in machine_tiles(m, sizes[i]) {
                mach.insert(t, i);
            }
        }
        let inserters = list(report.get("dump_inserters"));
        let mut pick: HashMap<Tile, Vec<usize>> = HashMap::new();
        let mut drop: HashMap<Tile, Vec<usize>> = HashMap::new();
        for (k, i) in inserters.iter().enumerate() {
            pick.entry(tile(num(i.get("px")), num(i.get("py")))).or_default().push(k);
            drop.entry(tile(num(i.get("dx")), num(i.get("dy")))).or_default().push(k);
        }
        let mut f = Factory { belts, cell, machines, sizes, mach, inserters, pick, drop, next: vec![], prev: vec![] };
        f.next = (0..f.belts.len()).map(|b| f.downstream(b, data)).collect();
        f.prev = vec![vec![]; f.belts.len()];
        for b in 0..f.belts.len() {
            for &c in &f.next[b] {
                if !f.prev[c].contains(&b) {
                    f.prev[c].push(b);
                }
            }
        }
        f
    }

    /// The belts [b] runs onto.
    fn downstream(&self, b: usize, data: &GameData) -> Vec<usize> {
        let belt = &self.belts[b];
        let Some((dx, dy)) = step(belt.dir) else { return vec![] };
        if belt.name.ends_with("underground-belt") && belt.ug == Some("input") {
            let reach = data.underground_reach(belt.name);
            let (x, y) = belt.tiles[0];
            for k in 1..reach + 2 {
                if let Some(&c) = self.cell.get(&(x + dx * k, y + dy * k)) {
                    let cb = &self.belts[c];
                    if cb.name == belt.name && cb.dir == belt.dir {
                        return if cb.ug == Some("output") { vec![c] } else { vec![] };
                    }
                }
            }
            return vec![];
        }
        let mut out = vec![];
        for &(x, y) in &belt.tiles {
            let Some(&c) = self.cell.get(&(x + dx, y + dy)) else { continue };
            if c == b {
                continue;
            }
            let cb = &self.belts[c];
            let ug = cb.name.ends_with("underground-belt");
            if ug && cb.ug == Some("output") && cb.dir == belt.dir {
                continue; // its back is closed
            }
            if ug && cb.ug == Some("input") && cb.dir != belt.dir && (cb.dir - belt.dir).abs() != 8 {
                continue;
            }
            if (cb.dir - belt.dir).rem_euclid(16) == 8 {
                continue; // head-on
            }
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    /// Every belt reachable from [start] (itself included), upstream or downstream, in the order a depth-first walk
    /// finds them.
    pub fn reach(&self, start: usize, up: bool) -> Vec<usize> {
        let mut seen: IndexSet<usize> = IndexSet::new();
        let mut stack = vec![start];
        while let Some(b) = stack.pop() {
            if !seen.insert(b) {
                continue;
            }
            stack.extend(if up { &self.prev[b] } else { &self.next[b] });
        }
        seen.into_iter().collect()
    }

    /// The machine on the tile of position ([x], [y]).
    pub fn machine_at(&self, x: f64, y: f64) -> Option<usize> {
        self.mach.get(&tile(x, y)).copied()
    }

    /// The belt on the tile of position ([x], [y]).
    pub fn belt_at(&self, x: f64, y: f64) -> Option<usize> {
        self.cell.get(&tile(x, y)).copied()
    }

    /// The tiles machine [m] covers.
    pub fn tiles_of(&self, m: usize) -> Vec<Tile> {
        machine_tiles(&self.machines[m], self.sizes[m])
    }

    /// Where inserter [i] picks up, and where it drops.
    pub fn pickup(&self, i: usize) -> (f64, f64) {
        (num(self.inserters[i].get("px")), num(self.inserters[i].get("py")))
    }

    pub fn dropoff(&self, i: usize) -> (f64, f64) {
        (num(self.inserters[i].get("dx")), num(self.inserters[i].get("dy")))
    }
}

/// The tiles of a machine of side [size] centred on its position (column by column).
pub fn machine_tiles(m: &Value, size: i64) -> Vec<Tile> {
    let (x, y) = (num(m.get("x")), num(m.get("y")));
    let half = size as f64 / 2.0;
    let mut out = vec![];
    for dx in 0..size {
        for dy in 0..size {
            out.push(tile(x - half + dx as f64 + 0.5, y - half + dy as f64 + 0.5));
        }
    }
    out
}
