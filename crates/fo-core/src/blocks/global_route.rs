//! Port of src/main/kotlin/blocks/GlobalRoute.kt: global routing of a factory's corridor links on a coarse grid.

use crate::geom::{Dir, Rect, Tile};
use indexmap::{IndexMap, IndexSet};
use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BinaryHeap, HashMap};

/// A link for global routing: from a port tile to another port tile, or to the factory's edge on any of [edges].
#[derive(Clone, Debug)]
pub struct CoarseLink {
    pub id: i32,
    pub from: Tile,
    pub to: Option<Tile>,
    pub edges: Vec<Dir>,
}

/// What global routing found: where demand exceeds capacity (tile at each overflowing boundary's middle, and by how
/// much).
#[derive(Clone, Debug)]
pub struct GlobalRoute {
    pub overflow: Vec<(Tile, i32)>,
    pub rounds: i32,
    pub routed: usize,
    pub unreachable: Vec<i32>,
    /// Each routed link's coarse cells, start to end, by link id, and the cell size.
    pub paths: IndexMap<i32, Vec<Tile>>,
    pub cell: i32,
}

impl GlobalRoute {
    pub fn worst(&self) -> i32 {
        self.overflow.iter().map(|o| o.1).max().unwrap_or(0)
    }
}

/// Global routing of a factory's corridor links on a coarse grid (docs/STITCH_REWRITE.md, step 2): cells of [cell] x
/// [cell] tiles; a cell side's capacity is the number of tile rows across it free on both sides (each carries one
/// belt or pipe along the corridor; an underground lets another cross under it). Every link is routed cell to cell
/// with negotiated congestion (a link pays more where others already are, more each round, and more where demand has
/// exceeded capacity before) until nothing overflows or [rounds] pass. What still overflows says where the corridors
/// are too narrow, before any fine routing is spent on them.
pub fn global_route(w: i32, h: i32, blocked: &[Rect], links: &[CoarseLink], cell: i32, rounds: i32) -> GlobalRoute {
    let cw = (w + cell - 1) / cell;
    let ch = (h + cell - 1) / cell;
    let (wu, hu, cwu, chu) = (w as usize, h as usize, cw as usize, ch as usize);
    let mut free = vec![vec![true; wu]; hu];
    for r in blocked {
        for y in 0.max(r.y)..h.min(r.y + r.h) {
            for x in 0.max(r.x)..w.min(r.x + r.w) {
                free[y as usize][x as usize] = false;
            }
        }
    }
    // Ports lie on their block's edge: their tiles are open, so a link leaves its port's cell toward the corridor.
    for l in links {
        for t in std::iter::once(l.from).chain(l.to) {
            if (0..w).contains(&t.x) && (0..h).contains(&t.y) {
                free[t.y as usize][t.x as usize] = true;
            }
        }
    }
    // Capacity of the side between cell (cx, cy) and its east neighbour (horizontal moves) and its south one (vertical).
    let mut cap_e = vec![vec![0i32; cwu]; chu];
    let mut cap_s = vec![vec![0i32; cwu]; chu];
    for cy in 0..ch {
        for cx in 0..cw {
            let (x0, y0) = (cx * cell, cy * cell);
            if cx + 1 < cw {
                let (xa, xb) = ((x0 + cell - 1).min(w - 1), (x0 + cell).min(w - 1));
                cap_e[cy as usize][cx as usize] =
                    (y0..(y0 + cell).min(h)).filter(|&y| free[y as usize][xa as usize] && free[y as usize][xb as usize]).count() as i32;
            }
            if cy + 1 < ch {
                let (ya, yb) = ((y0 + cell - 1).min(h - 1), (y0 + cell).min(h - 1));
                cap_s[cy as usize][cx as usize] =
                    (x0..(x0 + cell).min(w)).filter(|&x| free[ya as usize][x as usize] && free[yb as usize][x as usize]).count() as i32;
            }
        }
    }
    // Usage and history per side.
    let mut use_e = vec![vec![0i32; cwu]; chu];
    let mut use_s = vec![vec![0i32; cwu]; chu];
    let mut hist_e = vec![vec![0f64; cwu]; chu];
    let mut hist_s = vec![vec![0f64; cwu]; chu];
    let cell_of = |t: Tile| Tile::new(t.x.clamp(0, w - 1) / cell, t.y.clamp(0, h - 1) / cell);
    let on_edge = |c: Tile, d: Dir| match d {
        Dir::N => c.y == 0,
        Dir::S => c.y == ch - 1,
        Dir::W => c.x == 0,
        Dir::E => c.x == cw - 1,
    };
    let mut paths: BTreeMap<i32, Vec<(Tile, Dir)>> = BTreeMap::new();
    let mut unreachable: Vec<i32> = vec![];
    let mut pres = 0.5;
    let mut round = 0;

    fn bump(use_e: &mut [Vec<i32>], use_s: &mut [Vec<i32>], a: Tile, d: Dir, by: i32) {
        let (x, y) = (a.x as usize, a.y as usize);
        match d {
            Dir::E => use_e[y][x] += by,
            Dir::W => use_e[y][x - 1] += by,
            Dir::S => use_s[y][x] += by,
            Dir::N => use_s[y - 1][x] += by,
        }
    }

    while round < rounds {
        round += 1;
        unreachable.clear();
        for l in links {
            if let Some(p) = paths.get(&l.id) {
                for &(a, d) in p.clone().iter() {
                    bump(&mut use_e, &mut use_s, a, d, -1);
                }
            }
            // The side between [a] and its neighbour in [d]: (use, cap, hist).
            let side = |a: Tile, d: Dir| -> Option<(i32, i32, f64)> {
                let (x, y) = (a.x as usize, a.y as usize);
                match d {
                    Dir::E => (a.x + 1 < cw).then(|| (use_e[y][x], cap_e[y][x], hist_e[y][x])),
                    Dir::W => (a.x > 0).then(|| (use_e[y][x - 1], cap_e[y][x - 1], hist_e[y][x - 1])),
                    Dir::S => (a.y + 1 < ch).then(|| (use_s[y][x], cap_s[y][x], hist_s[y][x])),
                    Dir::N => (a.y > 0).then(|| (use_s[y - 1][x], cap_s[y - 1][x], hist_s[y - 1][x])),
                }
            };
            let p = route_one(l, &cell_of, &on_edge, &side, cw, ch, pres);
            match p {
                None => {
                    unreachable.push(l.id);
                    paths.remove(&l.id);
                }
                Some(p) => {
                    for &(a, d) in &p {
                        bump(&mut use_e, &mut use_s, a, d, 1);
                    }
                    paths.insert(l.id, p);
                }
            }
        }
        let mut overflowing = false;
        for cy in 0..chu {
            for cx in 0..cwu {
                if use_e[cy][cx] > cap_e[cy][cx] {
                    hist_e[cy][cx] += (use_e[cy][cx] - cap_e[cy][cx]) as f64;
                    overflowing = true;
                }
                if use_s[cy][cx] > cap_s[cy][cx] {
                    hist_s[cy][cx] += (use_s[cy][cx] - cap_s[cy][cx]) as f64;
                    overflowing = true;
                }
            }
        }
        if !overflowing {
            break;
        }
        pres *= 1.6;
    }
    let mut overflow = vec![];
    for cy in 0..ch {
        for cx in 0..cw {
            let (x, y) = (cx as usize, cy as usize);
            if use_e[y][x] > cap_e[y][x] {
                overflow.push((Tile::new(cx * cell + cell - 1, cy * cell + cell / 2), use_e[y][x] - cap_e[y][x]));
            }
            if use_s[y][x] > cap_s[y][x] {
                overflow.push((Tile::new(cx * cell + cell / 2, cy * cell + cell - 1), use_s[y][x] - cap_s[y][x]));
            }
        }
    }
    let cells: IndexMap<i32, Vec<Tile>> = paths
        .iter()
        .map(|(id, p)| {
            let from = links.iter().find(|l| l.id == *id).unwrap().from;
            let mut seen: IndexSet<Tile> = IndexSet::new();
            seen.insert(cell_of(from));
            for &(a, d) in p {
                seen.insert(Tile::new(a.x + d.dx(), a.y + d.dy()));
            }
            (*id, seen.into_iter().collect())
        })
        .collect();
    GlobalRoute { overflow, rounds: round, routed: paths.len(), unreachable, paths: cells, cell }
}

/// One link's cheapest path by A* over the cells (each step costing at least 1), as (cell, direction) steps from the
/// end back to the start; none if it cannot be reached.
#[allow(clippy::too_many_arguments)]
fn route_one(
    l: &CoarseLink,
    cell_of: &dyn Fn(Tile) -> Tile,
    on_edge: &dyn Fn(Tile, Dir) -> bool,
    side: &dyn Fn(Tile, Dir) -> Option<(i32, i32, f64)>,
    cw: i32,
    ch: i32,
    pres: f64,
) -> Option<Vec<(Tile, Dir)>> {
    let start = cell_of(l.from);
    let goal = l.to.map(cell_of);
    let mut dist: HashMap<Tile, f64> = HashMap::new();
    let mut prev: HashMap<Tile, (Tile, Dir)> = HashMap::new();
    // A*: cells to the goal (or the nearest edge allowed), each step costing at least 1.
    let est = |c: Tile| -> f64 {
        match goal {
            Some(g) => ((c.x - g.x).abs() + (c.y - g.y).abs()) as f64,
            None => l
                .edges
                .iter()
                .map(|d| match d {
                    Dir::N => c.y,
                    Dir::S => ch - 1 - c.y,
                    Dir::W => c.x,
                    Dir::E => cw - 1 - c.x,
                })
                .min()
                .map(|v| v as f64)
                .unwrap_or(0.0),
        }
    };
    // Min-heap on (estimate, push order): of cells with equal estimates the one pushed first comes out first.
    let mut pq: BinaryHeap<Reverse<(Cost, u32, Tile)>> = BinaryHeap::new();
    let mut pushed = 0u32;
    let mut push = |pq: &mut BinaryHeap<Reverse<(Cost, u32, Tile)>>, f: f64, c: Tile| {
        pq.push(Reverse((Cost(f), pushed, c)));
        pushed += 1;
    };
    dist.insert(start, 0.0);
    push(&mut pq, est(start), start);
    let mut end: Option<Tile> = None;
    while let Some(Reverse((Cost(f), _, c))) = pq.pop() {
        let Some(&g) = dist.get(&c) else { continue };
        if f > g + est(c) + 1e-9 {
            continue;
        }
        if goal == Some(c) || (goal.is_none() && l.edges.iter().any(|&d| on_edge(c, d))) {
            end = Some(c);
            break;
        }
        for d in [Dir::N, Dir::E, Dir::S, Dir::W] {
            let Some((used, cap, hist)) = side(c, d) else { continue };
            if cap == 0 {
                continue;
            }
            let over = 0.max(used + 1 - cap);
            let cost = (1.0 + hist) * (1.0 + pres * over as f64);
            let n = Tile::new(c.x + d.dx(), c.y + d.dy());
            let ng = g + cost;
            if ng < *dist.get(&n).unwrap_or(&f64::MAX) {
                dist.insert(n, ng);
                prev.insert(n, (c, d));
                push(&mut pq, ng + est(n), n);
            }
        }
    }
    let e = end?;
    let mut path = vec![];
    let mut c = e;
    while c != start {
        let p = prev[&c];
        path.push(p);
        c = p.0;
    }
    Some(path)
}

/// A path cost as a heap key: ordered by `f64::total_cmp`.
#[derive(Clone, Copy, Debug)]
struct Cost(f64);

impl PartialEq for Cost {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Cost {}
impl PartialOrd for Cost {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Cost {
    fn cmp(&self, o: &Self) -> Ordering {
        self.0.total_cmp(&o.0)
    }
}
