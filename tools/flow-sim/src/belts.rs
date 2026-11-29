//! Belts as lanes with positions. Each belt entity has two lanes (Factorio's transport lines 1 and 2, left and right
//! looking along the belt). Consecutive entity lanes are joined into paths; items lie on a path at a position (tiles
//! from its start) and move at the belt's speed, at least GAP apart (four to a lane per tile), queueing at the end.
//! A path ends where the belt does, at a splitter, at a side-load (the side lane joins its target's lane mid-tile),
//! at a belt that can be stopped by a circuit (a gate: a path of its own), or at a loader into a chest (a sink).

use crate::world::*;
use std::collections::VecDeque;

pub const GAP: f32 = 0.25;

#[derive(Clone, Debug, PartialEq)]
pub enum Exit {
    None,
    /// Into another path at this position (0 for a continuation, mid-tile for a side-load).
    Path(usize, f32),
    /// Into a splitter (splitter index, lane 0/1).
    Split(usize, usize),
    /// Into a loader that puts into a chest (loader index).
    Sink(usize),
}

#[derive(Clone, Debug)]
pub struct Path {
    pub items: VecDeque<(Sig, f32)>, // front (largest position) first
    pub len: f32,
    pub speed: f32, // tiles a tick
    pub exit: Exit,
    /// The gate belt this path is (a path of one belt), if any.
    pub gate: Option<usize>,
    pub moving: bool,
}

#[derive(Clone, Debug)]
pub struct BeltEnt {
    pub id: u64,
    pub kind: String,
    pub pos: (f64, f64),
    pub dir: u32,
    pub speed: f32,
    /// Per lane: (path, offset on the path, length).
    pub lanes: [Option<(usize, f32, f32)>; 2],
    pub enable: Option<Cond>,
    pub conn: Conn,
    pub stopped: bool,
    pub read: Option<u32>, // read mode: 0 pulse, 1 hold, 2 entire belt hold
    pub line: usize,       // group for "entire belt" reads
    pub disabled_by_script: bool,
    /// Its belt network (the check's: belts joined through their neighbours, undergrounds and splitters).
    pub net: usize,
    /// The belt feeding it (its first input), for the check's backed-up walk.
    pub up: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Splitter {
    pub id: u64,
    /// Output paths per side (0, 1) per lane.
    pub outs: [[Option<usize>; 2]; 2],
    pub toggle: [usize; 2],
    pub out_priority: Option<usize>,
    pub filter: Option<Sig>,
}

#[derive(Clone, Debug)]
pub struct Loader {
    pub id: u64,
    pub input: bool, // belt -> chest
    pub container: Option<usize>,
    /// Output loader: the paths it puts onto (per lane).
    pub out_paths: [Option<usize>; 2],
    pub disabled_by_script: bool,
    pub speed: f32,
    pub credit: f32,
    pub belt: usize,
}

#[derive(Default)]
pub struct Belts {
    pub paths: Vec<Path>,
    pub ents: Vec<BeltEnt>,
    pub splitters: Vec<Splitter>,
    pub loaders: Vec<Loader>,
    /// Paths in processing order: downstream first.
    pub order: Vec<usize>,
    /// Each path's last (belt, lane).
    pub path_last: Vec<(usize, usize)>,
    pub lines: usize,
}

pub fn dir_vec(d: u32) -> (f64, f64) {
    // Factorio 2.x: 16 directions; north 0, east 4, south 8, west 12.
    match d {
        0 => (0.0, -1.0),
        4 => (1.0, 0.0),
        8 => (0.0, 1.0),
        12 => (-1.0, 0.0),
        _ => (0.0, -1.0),
    }
}

impl Path {
    /// Whether an item can be put at `p` (no item within GAP).
    pub fn room_at(&self, p: f32) -> bool {
        if p < 0.0 || p > self.len {
            return false;
        }
        for &(_, q) in self.items.iter() {
            if (q - p).abs() < GAP - 1e-4 {
                return false;
            }
            if q < p - GAP {
                break;
            }
        }
        true
    }
    /// Room at the start (a continuation enters at 0).
    pub fn room_at_start(&self, p: f32) -> bool {
        match self.items.back() {
            None => true,
            Some(&(_, q)) => q >= p + GAP - 1e-4,
        }
    }
    pub fn insert(&mut self, s: Sig, p: f32) {
        let mut i = 0;
        while i < self.items.len() && self.items[i].1 > p {
            i += 1;
        }
        self.items.insert(i, (s, p));
        self.moving = true;
    }
}

impl Belts {
    /// Advance every path by `dt` ticks. `sink_accept(loader, item)` puts an item into a loader's chest if it can.
    pub fn step(&mut self, dt: f32, sink_accept: &mut dyn FnMut(usize, Sig) -> bool) {
        let order = self.order.clone();
        for &pi in order.iter() {
            if self.paths[pi].items.is_empty() {
                continue;
            }
            let stopped = match self.paths[pi].gate {
                Some(b) => self.ents[b].stopped,
                None => false,
            };
            let adv = if stopped { 0.0 } else { self.paths[pi].speed * dt };
            if adv == 0.0 && !self.paths[pi].moving {
                continue;
            }
            let len = self.paths[pi].len;
            let exit = self.paths[pi].exit.clone();
            let mut moved = false;
            // The front items: out of the path while they reach its end and the next takes them.
            loop {
                let front = match self.paths[pi].items.front() {
                    Some(&f) => f,
                    None => break,
                };
                let target = front.1 + adv;
                if target < len || adv == 0.0 {
                    break;
                }
                let over = (target - len).min(adv);
                let done = match &exit {
                    Exit::None => false,
                    Exit::Path(q, entry) => {
                        let q = *q;
                        let e = *entry;
                        if e <= 0.0 {
                            let p = over.min(self.paths[q].len - 1e-3);
                            let p = match self.paths[q].items.back() {
                                Some(&(_, b)) => p.min(b - GAP),
                                None => p,
                            };
                            if p >= 0.0 && self.paths[q].room_at_start(p) {
                                self.paths[q].items.push_back((front.0, p));
                                self.paths[q].moving = true;
                                true
                            } else {
                                false
                            }
                        } else if self.paths[q].room_at(e) {
                            self.paths[q].insert(front.0, e);
                            true
                        } else {
                            false
                        }
                    }
                    Exit::Split(s, lane) => {
                        let (s, lane) = (*s, *lane);
                        let sp = &self.splitters[s];
                        let mut sides: Vec<usize> = Vec::new();
                        if let Some(f) = sp.filter {
                            // The filter's side is the output priority side; others go to the other.
                            let side = sp.out_priority.unwrap_or(0);
                            sides.push(if f == front.0 { side } else { 1 - side });
                        } else if let Some(pr) = sp.out_priority {
                            sides.push(pr);
                            sides.push(1 - pr);
                        } else {
                            let t = sp.toggle[lane];
                            sides.push(t);
                            sides.push(1 - t);
                        }
                        let mut ok = false;
                        for side in sides {
                            if let Some(q) = self.splitters[s].outs[side][lane] {
                                if self.paths[q].room_at_start(0.0) {
                                    self.paths[q].items.push_back((front.0, 0.0));
                                    self.paths[q].moving = true;
                                    self.splitters[s].toggle[lane] = 1 - side;
                                    ok = true;
                                    break;
                                }
                            }
                        }
                        ok
                    }
                    Exit::Sink(l) => sink_accept(*l, front.0),
                };
                if done {
                    self.paths[pi].items.pop_front();
                    moved = true;
                } else {
                    break;
                }
            }
            // The rest: forward, no closer than GAP to the one ahead, the front at most to the end.
            let p = &mut self.paths[pi];
            let mut limit = len - 1e-3;
            for it in p.items.iter_mut() {
                let np = (it.1 + adv).min(limit);
                if np > it.1 + 1e-6 {
                    moved = true;
                }
                if np > it.1 {
                    it.1 = np;
                }
                limit = it.1 - GAP;
            }
            p.moving = moved;
        }
    }

    /// Items of a belt entity's lane range: (path, from, to).
    pub fn lane_range(&self, b: usize, lane: usize) -> Option<(usize, f32, f32)> {
        self.ents[b].lanes[lane].map(|(p, o, l)| (p, o, o + l))
    }

    /// Count of each item on a belt entity (both lanes).
    pub fn count_on(&self, b: usize, out: &mut Inv) {
        for lane in 0..2 {
            if let Some((p, a, z)) = self.lane_range(b, lane) {
                for &(s, q) in self.paths[p].items.iter() {
                    if q >= a && q < z {
                        inv_add(out, s, 1);
                    }
                }
            }
        }
    }

    /// Take up to `n` items matching `want` from a belt entity's lanes; returns (item, count).
    pub fn take(&mut self, b: usize, n: i64, want: &dyn Fn(Sig) -> bool) -> Option<(Sig, i64)> {
        let mut got: Option<(Sig, i64)> = None;
        for lane in 0..2 {
            if let Some((p, a, z)) = self.lane_range(b, lane) {
                let path = &mut self.paths[p];
                let mut i = 0;
                while i < path.items.len() {
                    let (s, q) = path.items[i];
                    if q >= a && q < z && want(s) && got.map(|g| g.0 == s).unwrap_or(true) {
                        if got.map(|g| g.1).unwrap_or(0) >= n {
                            break;
                        }
                        path.items.remove(i);
                        path.moving = true;
                        got = Some((s, got.map(|g| g.1).unwrap_or(0) + 1));
                        continue;
                    }
                    i += 1;
                }
            }
        }
        got
    }

    /// Put an item onto a belt entity's lane at mid-tile, if there is room.
    pub fn put(&mut self, b: usize, lane: usize, s: Sig) -> bool {
        if let Some((p, a, z)) = self.lane_range(b, lane) {
            let mid = a + (z - a) * 0.5;
            let path = &mut self.paths[p];
            for d in [0.0f32, 0.12, -0.12, 0.24, -0.24] {
                let q = mid + d;
                if q >= a && q < z && path.room_at(q) {
                    path.insert(s, q);
                    return true;
                }
            }
        }
        false
    }
}
