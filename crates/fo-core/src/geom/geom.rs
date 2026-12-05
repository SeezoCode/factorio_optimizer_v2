//! Port of src/main/kotlin/geom/Geom.kt: directions, tiles, rectangles and grid index arithmetic.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Cardinal direction. [Dir::value16] is the 2.0 blueprint value (16-way defines.direction: N 0, E 4, S 8, W 12).
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub enum Dir {
    #[default]
    N,
    E,
    S,
    W,
}

impl Dir {
    /// N, E, S, W (Kotlin `Dir.entries`).
    pub const ALL: [Dir; 4] = [Dir::N, Dir::E, Dir::S, Dir::W];

    pub fn ordinal(self) -> usize {
        self as usize
    }
    pub fn from_ordinal(i: usize) -> Dir {
        Dir::ALL[i % 4]
    }
    pub fn dx(self) -> i32 {
        match self {
            Dir::E => 1,
            Dir::W => -1,
            _ => 0,
        }
    }
    pub fn dy(self) -> i32 {
        match self {
            Dir::N => -1,
            Dir::S => 1,
            _ => 0,
        }
    }
    pub fn value16(self) -> i32 {
        self as i32 * 4
    }
    pub fn opposite(self) -> Dir {
        Dir::from_ordinal(self as usize + 2)
    }
    pub fn cw(self) -> Dir {
        Dir::from_ordinal(self as usize + 1)
    }
    pub fn ccw(self) -> Dir {
        Dir::from_ordinal(self as usize + 3)
    }
    /// 0 for E/W travel, 1 for N/S travel.
    pub fn axis(self) -> i32 {
        if self.dx() != 0 {
            0
        } else {
            1
        }
    }

    pub fn from16(value: i32) -> Dir {
        Dir::ALL
            .into_iter()
            .find(|d| d.value16() == value)
            .unwrap_or_else(|| panic!("Direction {} is not cardinal", value))
    }
    /// As [Dir::from16], none for a direction that is not cardinal.
    pub fn try_from16(value: i32) -> Option<Dir> {
        Dir::ALL.into_iter().find(|d| d.value16() == value)
    }

    pub fn from_name(s: &str) -> Dir {
        Dir::try_from_name(s).unwrap_or_else(|| panic!("Unknown direction '{}'", s))
    }
    pub fn try_from_name(s: &str) -> Option<Dir> {
        match s.to_lowercase().as_str() {
            "n" | "north" => Some(Dir::N),
            "e" | "east" => Some(Dir::E),
            "s" | "south" => Some(Dir::S),
            "w" | "west" => Some(Dir::W),
            _ => None,
        }
    }

    /// Kotlin's `name` ("N", "E", "S", "W").
    pub fn name(self) -> &'static str {
        match self {
            Dir::N => "N",
            Dir::E => "E",
            Dir::S => "S",
            Dir::W => "W",
        }
    }
}

impl fmt::Display for Dir {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
pub struct Tile {
    pub x: i32,
    pub y: i32,
}

impl Tile {
    pub const fn new(x: i32, y: i32) -> Tile {
        Tile { x, y }
    }
    /// The next tile in direction [d] (Kotlin `tile + d`).
    pub fn plus(self, d: Dir) -> Tile {
        Tile::new(self.x + d.dx(), self.y + d.dy())
    }
    pub fn step(self, d: Dir, n: i32) -> Tile {
        Tile::new(self.x + d.dx() * n, self.y + d.dy() * n)
    }
    pub fn manhattan(self, o: Tile) -> i32 {
        (self.x - o.x).abs() + (self.y - o.y).abs()
    }
}

impl std::ops::Add<Dir> for Tile {
    type Output = Tile;
    fn add(self, d: Dir) -> Tile {
        self.plus(d)
    }
}

impl fmt::Display for Tile {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "({},{})", self.x, self.y)
    }
}

/// Axis-aligned rectangle of tiles with top-left (x, y).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn x2(&self) -> i32 {
        self.x + self.w - 1
    }
    pub fn y2(&self) -> i32 {
        self.y + self.h - 1
    }
    pub fn contains(&self, t: Tile) -> bool {
        self.contains_xy(t.x, t.y)
    }
    pub fn contains_xy(&self, tx: i32, ty: i32) -> bool {
        tx >= self.x && tx <= self.x2() && ty >= self.y && ty <= self.y2()
    }
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x <= o.x2() && o.x <= self.x2() && self.y <= o.y2() && o.y <= self.y2()
    }
    /// Every tile, row by row (Kotlin `tiles()`).
    pub fn tiles(&self) -> Vec<Tile> {
        let mut v = Vec::with_capacity((self.w.max(0) * self.h.max(0)) as usize);
        for ty in self.y..=self.y2() {
            for tx in self.x..=self.x2() {
                v.push(Tile::new(tx, ty));
            }
        }
        v
    }
    /// The tiles without collecting them (same order as [Rect::tiles]).
    pub fn iter_tiles(&self) -> impl Iterator<Item = Tile> + '_ {
        let (x0, x1) = (self.x, self.x2());
        (self.y..=self.y2()).flat_map(move |ty| (x0..=x1).map(move |tx| Tile::new(tx, ty)))
    }

    /// Tiles at distance [d] outside side [side] (d = 1 is the first row outside), along the whole side.
    /// Corners are not included.
    pub fn side_tiles(&self, side: Dir, d: i32) -> Vec<Tile> {
        match side {
            Dir::N => (self.x..=self.x2())
                .map(|i| Tile::new(i, self.y - d))
                .collect(),
            Dir::S => (self.x..=self.x2())
                .map(|i| Tile::new(i, self.y2() + d))
                .collect(),
            Dir::W => (self.y..=self.y2())
                .map(|i| Tile::new(self.x - d, i))
                .collect(),
            Dir::E => (self.y..=self.y2())
                .map(|i| Tile::new(self.x2() + d, i))
                .collect(),
        }
    }

    /// The tile of this rectangle's edge row on [side] that lies next to the outside tile [outside].
    pub fn edge_tile_facing(&self, side: Dir, outside: Tile) -> Tile {
        match side {
            Dir::N => Tile::new(outside.x, self.y),
            Dir::S => Tile::new(outside.x, self.y2()),
            Dir::W => Tile::new(self.x, outside.y),
            Dir::E => Tile::new(self.x2(), outside.y),
        }
    }

    /// Middle tile at distance [d] outside [side] (for odd sizes).
    pub fn side_middle(&self, side: Dir, d: i32) -> Tile {
        match side {
            Dir::N => Tile::new(self.x + self.w / 2, self.y - d),
            Dir::S => Tile::new(self.x + self.w / 2, self.y2() + d),
            Dir::W => Tile::new(self.x - d, self.y + self.h / 2),
            Dir::E => Tile::new(self.x2() + d, self.y + self.h / 2),
        }
    }
}

/// Index arithmetic for a box of [w] x [h] tiles surrounded by a ring of [margin] tiles. Box tiles have
/// coordinates 0 until w / 0 until h; ring tiles have negative or >= w/h coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridDims {
    pub w: i32,
    pub h: i32,
    pub margin: i32,
    pub full_w: i32,
    pub full_h: i32,
    pub size: i32,
}

impl GridDims {
    pub fn new(w: i32, h: i32, margin: i32) -> GridDims {
        let full_w = w + 2 * margin;
        let full_h = h + 2 * margin;
        GridDims {
            w,
            h,
            margin,
            full_w,
            full_h,
            size: full_w * full_h,
        }
    }
    pub fn in_full(&self, x: i32, y: i32) -> bool {
        x >= -self.margin
            && y >= -self.margin
            && x < self.w + self.margin
            && y < self.h + self.margin
    }
    pub fn in_box(&self, x: i32, y: i32) -> bool {
        x >= 0 && y >= 0 && x < self.w && y < self.h
    }
    pub fn idx(&self, x: i32, y: i32) -> i32 {
        (y + self.margin) * self.full_w + (x + self.margin)
    }
    pub fn idx_t(&self, t: Tile) -> i32 {
        self.idx(t.x, t.y)
    }
    pub fn x(&self, i: i32) -> i32 {
        i % self.full_w - self.margin
    }
    pub fn y(&self, i: i32) -> i32 {
        i / self.full_w - self.margin
    }
    pub fn tile(&self, i: i32) -> Tile {
        Tile::new(self.x(i), self.y(i))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions() {
        assert_eq!(Dir::N.opposite(), Dir::S);
        assert_eq!(Dir::W.cw(), Dir::N);
        assert_eq!(Dir::N.ccw(), Dir::W);
        assert_eq!(Dir::from16(12), Dir::W);
        assert_eq!(Dir::E.axis(), 0);
        assert_eq!(Dir::S.axis(), 1);
        assert_eq!(Tile::new(1, 1) + Dir::N, Tile::new(1, 0));
    }

    #[test]
    fn rects_and_grids() {
        let r = Rect::new(2, 3, 3, 2);
        assert_eq!(r.tiles(), r.iter_tiles().collect::<Vec<_>>());
        assert_eq!(
            r.side_tiles(Dir::E, 1),
            vec![Tile::new(5, 3), Tile::new(5, 4)]
        );
        let g = GridDims::new(10, 5, 2);
        let i = g.idx(-2, 6);
        assert_eq!(g.tile(i), Tile::new(-2, 6));
    }
}
