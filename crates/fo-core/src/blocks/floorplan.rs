//! Port of src/main/kotlin/blocks/Floorplan.kt: floorplanning blocks by simulated annealing over sequence pairs.

use crate::blocks::rotate::turned;
use crate::geom::{Dir, Rect, Tile};
use crate::util::random::SplittableRandom;
use crate::util::{jround, ksum};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A set of directions (the factory edges a block touches or must touch), iterated N, E, S, W. (The Kotlin version
/// used `HashSet<Dir>`, whose order follows the enum constants' identity hashes: callers only ask what is in it.)
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DirSet(u8);

impl DirSet {
    pub const ALL: DirSet = DirSet(0b1111);
    pub fn new() -> Self {
        DirSet(0)
    }
    pub fn of(ds: &[Dir]) -> Self {
        ds.iter().copied().collect()
    }
    pub fn insert(&mut self, d: Dir) {
        self.0 |= 1 << d.ordinal();
    }
    pub fn contains(&self, d: Dir) -> bool {
        self.0 & (1 << d.ordinal()) != 0
    }
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }
    pub fn len(&self) -> usize {
        self.0.count_ones() as usize
    }
    pub fn iter(&self) -> impl Iterator<Item = Dir> + '_ {
        [Dir::N, Dir::E, Dir::S, Dir::W].into_iter().filter(|d| self.contains(*d))
    }
    pub fn union(&self, o: DirSet) -> DirSet {
        DirSet(self.0 | o.0)
    }
}

impl FromIterator<Dir> for DirSet {
    fn from_iter<I: IntoIterator<Item = Dir>>(it: I) -> Self {
        let mut s = DirSet::new();
        for d in it {
            s.insert(d);
        }
        s
    }
}

impl Serialize for DirSet {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(|d| d.name()))
    }
}

impl<'de> Deserialize<'de> for DirSet {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let names: Vec<String> = Vec::deserialize(d)?;
        names
            .iter()
            .map(|n| Dir::try_from_name(n).ok_or_else(|| serde::de::Error::custom(format!("not a direction: {}", n))))
            .collect()
    }
}

/// One way a block can be built: its box, where its ports are (pin id -> tile relative to the box's corner), and how
/// many clockwise quarter turns [rot] it is from the block as searched (its padding and edges turn with it).
#[derive(Clone, Debug, PartialEq)]
pub struct FpShape {
    pub w: i32,
    pub h: i32,
    pub pins: HashMap<i32, Tile>,
    pub rot: i32,
}

impl FpShape {
    pub fn new(w: i32, h: i32) -> Self {
        FpShape { w, h, pins: HashMap::new(), rot: 0 }
    }
}

/// A rectangle to place: its shapes to choose from, the free tiles it keeps on each side for corridors ([pad],
/// indexed by [Dir::ordinal]), and the factory edges it must touch (ports that leave the factory straight out of the
/// block, a reserved area's corner). Padding and edges are given for the block as searched; a turned shape turns them.
#[derive(Clone, Debug)]
pub struct FpBlock {
    pub shapes: Vec<FpShape>,
    pub pad: [i32; 4],
    pub touch: DirSet,
}

impl FpBlock {
    pub fn new(shapes: Vec<FpShape>, pad: [i32; 4], touch: DirSet) -> Self {
        assert!(!shapes.is_empty(), "a floorplan block needs a shape");
        FpBlock { shapes, pad, touch }
    }
}

/// What connects blocks: pins (block, pin id; a pin id the shape does not list is the block's centre), and the
/// factory edges the net must reach (raw inputs and products; empty for a net between blocks). Its length is the
/// half-perimeter of its pins plus the distance from them to the nearest of those edges.
#[derive(Clone, Debug)]
pub struct FpNet {
    pub pins: Vec<(usize, i32)>,
    pub edges: DirSet,
    pub weight: f64,
}

impl FpNet {
    pub fn new(pins: Vec<(usize, i32)>, edges: DirSet) -> Self {
        FpNet { pins, edges, weight: 1.0 }
    }
}

#[derive(Clone, Debug)]
pub struct FpParams {
    /// Target width / height of the factory.
    pub aspect: f64,
    /// How much a factory off that aspect costs: area x weight x (ratio - 1)^2.
    pub aspect_weight: f64,
    /// Price of one tile of net length, in tiles of area.
    pub wire_weight: f64,
    pub seed: i64,
    pub restarts: usize,
    pub moves_per_block: i32,
}

impl Default for FpParams {
    fn default() -> Self {
        FpParams { aspect: 1.0, aspect_weight: 0.5, wire_weight: 2.0, seed: 1, restarts: 4, moves_per_block: 3000 }
    }
}

/// A sequence pair (two orders of the blocks) and a shape per block: everything that decides a packing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FpState {
    pub plus: Vec<usize>,
    pub minus: Vec<usize>,
    pub shape: Vec<usize>,
}

/// A packing: each block's box (without its padding), the factory size, the cost, and which factory edges each block
/// touches. [violations] counts touch constraints the sequence pair cannot meet.
#[derive(Clone, Debug)]
pub struct FpPlan {
    pub state: FpState,
    pub boxes: Vec<Rect>,
    pub w: i32,
    pub h: i32,
    pub cost: f64,
    pub wire: f64,
    pub violations: i32,
    pub touches: Vec<DirSet>,
}

impl FpPlan {
    pub fn area(&self) -> i32 {
        self.w * self.h
    }
}

/// Floorplanning by simulated annealing over sequence pairs (Murata et al.): any arrangement of rectangles, not just
/// rows. Two orders of the blocks say for every pair which lies left of or above the other (before in both orders:
/// left; before in the first and after in the second: above); the packing pushes every block as far up and left as
/// those relations allow, padding included, then slides blocks that must touch the east or south edge across (a
/// block with nothing to its right can always slide right). The cost is the factory's area, a penalty for straying
/// from the target aspect, the weighted net length, and a large penalty per edge a block must but cannot touch.
pub struct Floorplanner {
    pub blocks: Vec<FpBlock>,
    pub nets: Vec<FpNet>,
    pub params: FpParams,
    k: usize,
    big_penalty: f64,
}

impl Floorplanner {
    pub fn new(blocks: Vec<FpBlock>, nets: Vec<FpNet>, params: FpParams) -> Self {
        let k = blocks.len();
        let big_penalty = 10.0
            * ksum(blocks.iter().map(|b| {
                b.shapes
                    .iter()
                    .map(|s| (s.w + b.pad[1] + b.pad[3]) as f64 * (s.h + b.pad[0] + b.pad[2]) as f64)
                    .fold(f64::NEG_INFINITY, f64::max)
            }))
            + 1000.0;
        Floorplanner { blocks, nets, params, k, big_penalty }
    }

    /// Positions in the two orders, turned padding and padded sizes, and the packed corners.
    fn layout(&self, s: &FpState, pad0: &[[i32; 4]]) -> (Vec<usize>, Vec<usize>, Vec<[i32; 4]>, Vec<i32>, Vec<i32>, Vec<i32>, Vec<i32>) {
        let k = self.k;
        let mut pp = vec![0usize; k];
        let mut pm = vec![0usize; k];
        for (i, &b) in s.plus.iter().enumerate() {
            pp[b] = i;
        }
        for (i, &b) in s.minus.iter().enumerate() {
            pm[b] = i;
        }
        // Padding on each factory side: the side of the block as searched that a turned shape puts there.
        let pad: Vec<[i32; 4]> = (0..k)
            .map(|b| {
                let r = self.blocks[b].shapes[s.shape[b]].rot;
                let mut p = [0; 4];
                for (d, v) in p.iter_mut().enumerate() {
                    *v = pad0[b][(d as i32 - r).rem_euclid(4) as usize];
                }
                p
            })
            .collect();
        let (e, wd, n, sd) = (Dir::E.ordinal(), Dir::W.ordinal(), Dir::N.ordinal(), Dir::S.ordinal());
        let bw: Vec<i32> = (0..k).map(|b| self.blocks[b].shapes[s.shape[b]].w + pad[b][e] + pad[b][wd]).collect();
        let bh: Vec<i32> = (0..k).map(|b| self.blocks[b].shapes[s.shape[b]].h + pad[b][n] + pad[b][sd]).collect();
        let mut x = vec![0; k];
        let mut y = vec![0; k];
        for i in 0..k {
            let b = s.plus[i];
            for j in 0..i {
                let a = s.plus[j];
                if pm[a] < pm[b] {
                    x[b] = x[b].max(x[a] + bw[a]);
                } else {
                    y[b] = y[b].max(y[a] + bh[a]);
                }
            }
        }
        (pp, pm, pad, bw, bh, x, y)
    }

    pub fn pack(&self, s: &FpState, pad_override: Option<&[[i32; 4]]>) -> FpPlan {
        let k = self.k;
        let own: Vec<[i32; 4]>;
        let pad0: &[[i32; 4]] = match pad_override {
            Some(p) => p,
            None => {
                own = self.blocks.iter().map(|b| b.pad).collect();
                &own
            }
        };
        let (pp, pm, pad, bw, bh, mut x, mut y) = self.layout(s, pad0);
        let (mut w, mut h) = (0, 0);
        for b in 0..k {
            w = w.max(x[b] + bw[b]);
            h = h.max(y[b] + bh[b]);
        }
        // Touches: nothing before it on that side (by the relations, so sizes do not matter); east and south slide.
        let mut touches: Vec<DirSet> = Vec::with_capacity(k);
        let mut violations = 0;
        for b in 0..k {
            let (mut left, mut right, mut above, mut below) = (false, false, false, false);
            for a in 0..k {
                if a == b {
                    continue;
                }
                if pp[a] < pp[b] && pm[a] < pm[b] {
                    left = true;
                }
                if pp[a] > pp[b] && pm[a] > pm[b] {
                    right = true;
                }
                if pp[a] < pp[b] && pm[a] > pm[b] {
                    above = true;
                }
                if pp[a] > pp[b] && pm[a] < pm[b] {
                    below = true;
                }
            }
            let mut t = DirSet::new();
            if !left {
                t.insert(Dir::W);
            }
            if !above {
                t.insert(Dir::N);
            }
            if !right {
                t.insert(Dir::E);
            }
            if !below {
                t.insert(Dir::S);
            }
            let rot = self.blocks[b].shapes[s.shape[b]].rot;
            let need: DirSet = self.blocks[b].touch.iter().map(|d| turned(d, rot)).collect();
            if need.contains(Dir::E) && !right {
                x[b] = w - bw[b];
            }
            if need.contains(Dir::S) && !below {
                y[b] = h - bh[b];
            }
            violations += need.iter().filter(|d| !t.contains(*d)).count() as i32;
            touches.push(t);
        }
        let boxes: Vec<Rect> = (0..k)
            .map(|b| {
                let sh = &self.blocks[b].shapes[s.shape[b]];
                Rect::new(x[b] + pad[b][Dir::W.ordinal()], y[b] + pad[b][Dir::N.ordinal()], sh.w, sh.h)
            })
            .collect();
        let wire = self.wire_length(&boxes, s, w, h);
        let r = (w as f64 / 1.max(h) as f64) / self.params.aspect;
        let dev = r.max(1.0 / r) - 1.0;
        let cost = w as f64 * h as f64 * (1.0 + self.params.aspect_weight * dev * dev)
            + self.params.wire_weight * wire
            + self.big_penalty * violations as f64;
        FpPlan { state: s.clone(), boxes, w, h, cost, wire, violations, touches }
    }

    /// Blocks on a longest chain across the factory (no slack to move without the factory growing): (in x, in y). The
    /// factory gets narrower (lower) only if every such chain gets shorter.
    pub fn critical(&self, s: &FpState, pad_override: &[[i32; 4]]) -> (Vec<usize>, Vec<usize>) {
        let k = self.k;
        let (_, pm, _, bw, bh, x, y) = self.layout(s, pad_override);
        let w = (0..k).map(|b| x[b] + bw[b]).max().unwrap();
        let h = (0..k).map(|b| y[b] + bh[b]).max().unwrap();
        // Latest start without growing the factory, from the far side back.
        let mut lx: Vec<i32> = (0..k).map(|b| w - bw[b]).collect();
        let mut ly: Vec<i32> = (0..k).map(|b| h - bh[b]).collect();
        for i in (0..k).rev() {
            let a = s.plus[i];
            for j in i + 1..k {
                let b = s.plus[j];
                if pm[a] < pm[b] {
                    lx[a] = lx[a].min(lx[b] - bw[a]);
                } else {
                    ly[a] = ly[a].min(ly[b] - bh[a]);
                }
            }
        }
        ((0..k).filter(|&b| lx[b] == x[b]).collect(), (0..k).filter(|&b| ly[b] == y[b]).collect())
    }

    /// Where pin [pin] of block [b] lies in the factory (its centre if the shape does not list it).
    pub fn pin_tile(&self, boxes: &[Rect], s: &FpState, b: usize, pin: i32) -> Tile {
        let bx = &boxes[b];
        match self.blocks[b].shapes[s.shape[b]].pins.get(&pin) {
            Some(p) => Tile::new(bx.x + p.x, bx.y + p.y),
            None => Tile::new(bx.x + bx.w / 2, bx.y + bx.h / 2),
        }
    }

    fn wire_length(&self, boxes: &[Rect], s: &FpState, w: i32, h: i32) -> f64 {
        let mut total = 0.0;
        for net in &self.nets {
            if net.pins.is_empty() {
                continue;
            }
            let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
            for &(b, pin) in &net.pins {
                let t = self.pin_tile(boxes, s, b, pin);
                x0 = x0.min(t.x);
                x1 = x1.max(t.x);
                y0 = y0.min(t.y);
                y1 = y1.max(t.y);
            }
            let mut len = (x1 - x0 + y1 - y0) as f64;
            if let Some(m) = net
                .edges
                .iter()
                .map(|e| {
                    match e {
                        Dir::N => y0,
                        Dir::S => h - 1 - y1,
                        Dir::W => x0,
                        Dir::E => w - 1 - x1,
                    }
                    .max(0)
                })
                .min()
            {
                len += m as f64;
            }
            total += net.weight * len;
        }
        total
    }

    /// The best packing found from [start] (if given) and from a row, a column and random starts.
    pub fn optimise(&self, start: Option<&FpState>) -> FpPlan {
        let k = self.k;
        if k == 0 {
            return FpPlan {
                state: FpState { plus: vec![], minus: vec![], shape: vec![] },
                boxes: vec![],
                w: 0,
                h: 0,
                cost: 0.0,
                wire: 0.0,
                violations: 0,
                touches: vec![],
            };
        }
        let mut rnd = SplittableRandom::new(self.params.seed);
        let id: Vec<usize> = (0..k).collect();
        let square: Vec<usize> = (0..k)
            .map(|b| {
                let shapes = &self.blocks[b].shapes;
                // First of the most square (minBy).
                let mut best = 0;
                let mut best_v = f64::INFINITY;
                for (i, s) in shapes.iter().enumerate() {
                    let v = (s.w as f64 / s.h as f64).ln().abs();
                    if v < best_v {
                        best_v = v;
                        best = i;
                    }
                }
                best
            })
            .collect();
        let mut starts: Vec<FpState> = vec![];
        if let Some(s) = start {
            starts.push(s.clone());
        }
        starts.push(self.grid_start(&square));
        starts.push(FpState { plus: id.clone(), minus: id.clone(), shape: square.clone() }); // one row
        starts.push(FpState { plus: id.clone(), minus: id.iter().rev().copied().collect(), shape: square.clone() }); // one column
        while starts.len() < self.params.restarts + usize::from(start.is_some()) {
            let plus = shuffled(&id, &mut rnd);
            let minus = shuffled(&id, &mut rnd);
            let shape = (0..k).map(|b| rnd.next_int_bound(self.blocks[b].shapes.len() as i32) as usize).collect();
            starts.push(FpState { plus, minus, shape });
        }
        let mut best: Option<FpPlan> = None;
        for s in &starts {
            let p = self.anneal(s, &mut rnd);
            if best.as_ref().is_none_or(|b| p.cost < b.cost) {
                best = Some(p);
            }
        }
        best.unwrap()
    }

    /// Blocks in about sqrt(k) rows, in the given order (snaking keeps neighbours in order side by side).
    fn grid_start(&self, shape: &[usize]) -> FpState {
        let k = self.k as i32;
        let cols = 1.max(jround((k as f64).sqrt()));
        let rows = (k + cols - 1) / cols;
        // Rows top to bottom, columns left to right; as a sequence pair: plus by (row, col), minus by (-row, col).
        let cells: Vec<(usize, i32, i32)> = (0..k)
            .map(|i| {
                let r = i / cols;
                let c = if r % 2 == 0 { i % cols } else { cols - 1 - i % cols };
                (i as usize, r, c)
            })
            .collect();
        let mut plus = cells.clone();
        plus.sort_by_key(|c| (c.1, c.2));
        let mut minus = cells;
        minus.sort_by_key(|c| (rows - c.1, c.2));
        FpState { plus: plus.iter().map(|c| c.0).collect(), minus: minus.iter().map(|c| c.0).collect(), shape: shape.to_vec() }
    }

    fn neighbour(&self, s: &FpState, rnd: &mut SplittableRandom) -> FpState {
        let k = self.k;
        let mut n = s.clone();
        fn swap(a: &mut [usize], k: usize, rnd: &mut SplittableRandom) {
            if k < 2 {
                return;
            }
            let i = rnd.next_int_bound(k as i32) as usize;
            let mut j = rnd.next_int_bound(k as i32 - 1) as usize;
            if j >= i {
                j += 1;
            }
            a.swap(i, j);
        }
        fn shift(a: &mut [usize], k: usize, rnd: &mut SplittableRandom) {
            if k < 2 {
                return;
            }
            let i = rnd.next_int_bound(k as i32) as usize;
            let j = rnd.next_int_bound(k as i32) as usize;
            let v = a[i];
            if i < j {
                a.copy_within(i + 1..j + 1, i);
            } else {
                a.copy_within(j..i, j + 1);
            }
            a[j] = v;
        }
        match rnd.next_int_bound(9) {
            0 | 1 => swap(&mut n.plus, k, rnd),
            2 | 3 => swap(&mut n.minus, k, rnd),
            4 => {
                // Swap two blocks in both orders: they trade places.
                if k >= 2 {
                    let a = rnd.next_int_bound(k as i32) as usize;
                    let mut b = rnd.next_int_bound(k as i32 - 1) as usize;
                    if b >= a {
                        b += 1;
                    }
                    let ia = n.plus.iter().position(|&x| x == a).unwrap();
                    let ib = n.plus.iter().position(|&x| x == b).unwrap();
                    n.plus[ia] = b;
                    n.plus[ib] = a;
                    let ja = n.minus.iter().position(|&x| x == a).unwrap();
                    let jb = n.minus.iter().position(|&x| x == b).unwrap();
                    n.minus[ja] = b;
                    n.minus[jb] = a;
                }
            }
            5 => shift(&mut n.plus, k, rnd),
            6 => shift(&mut n.minus, k, rnd),
            _ => {
                let b = rnd.next_int_bound(k as i32) as usize;
                let m = self.blocks[b].shapes.len();
                if m > 1 {
                    let mut c = rnd.next_int_bound(m as i32 - 1) as usize;
                    if c >= n.shape[b] {
                        c += 1;
                    }
                    n.shape[b] = c;
                } else {
                    swap(&mut n.plus, k, rnd);
                }
            }
        }
        n
    }

    fn anneal(&self, start: &FpState, rnd: &mut SplittableRandom) -> FpPlan {
        let mut cur = self.pack(start, None);
        let mut best = cur.clone();
        if self.k < 2 && self.blocks.iter().all(|b| b.shapes.len() < 2) {
            return cur;
        }
        let (mut up, mut ups) = (0.0, 0);
        for _ in 0..100 {
            let d = self.pack(&self.neighbour(&cur.state, rnd), None).cost - cur.cost;
            if d > 0.0 && d < self.big_penalty {
                up += d;
                ups += 1;
            }
        }
        let t0 = if ups > 0 { up / ups as f64 } else { 1.0 };
        let steps = self.params.moves_per_block * self.k as i32;
        let alpha = ((1e-3f64).ln() / steps as f64).exp();
        let mut t = t0;
        for _ in 0..steps {
            let nxt = self.pack(&self.neighbour(&cur.state, rnd), None);
            let d = nxt.cost - cur.cost;
            if d <= 0.0 || rnd.next_double() < (-d / t).exp() {
                cur = nxt;
                if cur.cost < best.cost {
                    best = cur.clone();
                }
            }
            t *= alpha;
        }
        best
    }
}

fn shuffled(a: &[usize], rnd: &mut SplittableRandom) -> Vec<usize> {
    let mut r = a.to_vec();
    for i in (1..r.len()).rev() {
        let j = rnd.next_int_bound(i as i32 + 1) as usize;
        r.swap(i, j);
    }
    r
}

/// Shapes of about [area] tiles at aspects (width / height) 1:2.5 to 2.5:1, for a block not built yet.
pub fn soft_shapes(area: f64) -> Vec<FpShape> {
    [0.4, 0.5, 0.67, 1.0, 1.5, 2.0, 2.5]
        .iter()
        .map(|a| {
            let w = 3.max(jround((area * a).sqrt()));
            FpShape::new(w, 3.max(jround(area / w as f64)))
        })
        .collect()
}
