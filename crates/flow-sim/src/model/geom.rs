//! Positions as the game keeps them: fixed point at 1/256 of a tile, entity positions snapped to the tile grid by
//! their size, bounding boxes turned with the entity, and the surface's search by area (collision checks, what
//! stands at a point).

use super::protos::{rotate_box, EntityProto};
use std::collections::HashMap;

/// [v] in the game's fixed point (1/256 of a tile), toward zero (the game's conversion of a prototype's vector).
pub fn fixed(v: f64) -> f64 {
    (v * 256.0).trunc() / 256.0
}

/// [v] rounded to the nearest 1/256, as a position read back from the game.
pub fn fixed_round(v: f64) -> f64 {
    (v * 256.0).round() / 256.0
}

/// Where the game puts an entity of [proto] facing [dir] asked for at [p]: the centre of its tiles (an odd width
/// on a tile's middle, an even one on a tile's edge).
pub fn snap(proto: &EntityProto, dir: u8, p: (f64, f64)) -> (f64, f64) {
    let (w, h) =
        if dir / 4 % 2 == 1 { (proto.tile_height, proto.tile_width) } else { (proto.tile_width, proto.tile_height) };
    let s = |v: f64, n: u32| if n % 2 == 1 { v.floor() + 0.5 } else { (v + 0.5).floor() };
    (s(p.0, w), s(p.1, h))
}

/// The bounding box (left, top, right, bottom) of an entity of [proto] at [p] facing [dir].
pub fn bbox(proto: &EntityProto, dir: u8, p: (f64, f64)) -> [f64; 4] {
    let b = rotate_box(proto.collision_box, dir);
    [p.0 + b[0], p.1 + b[1], p.0 + b[2], p.1 + b[3]]
}

pub fn overlaps(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

pub fn contains(b: &[f64; 4], p: (f64, f64)) -> bool {
    p.0 >= b[0] && p.0 <= b[2] && p.1 >= b[1] && p.1 <= b[3]
}

/// Entities by the tiles their boxes cover, for searches by area.
#[derive(Default, Clone)]
pub struct Grid {
    cells: HashMap<(i64, i64), Vec<usize>>,
}

fn tiles(b: &[f64; 4]) -> impl Iterator<Item = (i64, i64)> {
    let (x0, y0, x1, y1) = (b[0].floor() as i64, b[1].floor() as i64, b[2].floor() as i64, b[3].floor() as i64);
    (x0..=x1).flat_map(move |x| (y0..=y1).map(move |y| (x, y)))
}

impl Grid {
    pub fn add(&mut self, i: usize, b: &[f64; 4]) {
        for t in tiles(b) {
            self.cells.entry(t).or_default().push(i);
        }
    }

    pub fn remove(&mut self, i: usize, b: &[f64; 4]) {
        for t in tiles(b) {
            if let Some(v) = self.cells.get_mut(&t) {
                v.retain(|&x| x != i);
            }
        }
    }

    /// Every entity whose box reaches into [b] (each once, by index order).
    pub fn near(&self, b: &[f64; 4]) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for t in tiles(b) {
            if let Some(v) = self.cells.get(&t) {
                out.extend(v.iter().copied());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}
