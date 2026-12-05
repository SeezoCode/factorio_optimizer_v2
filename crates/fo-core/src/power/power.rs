//! Port of src/main/kotlin/power/Power.kt: electric poles over everything that needs power (a greedy set cover, or a
//! fixed lattice), wired in a minimum spanning tree with bridge poles between parts wires cannot reach.

use crate::data::game_constants::{game, PoleSpec};
use crate::geom::{Dir, Kind, PlacedEntity, Rect, Tile};
use crate::util::jmath::hypot;
use crate::util::jmin;
use crate::util::jqueue::JavaPriorityQueue;
use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq)]
pub struct PowerResult {
    pub ok: bool,
    pub poles: Vec<PlacedEntity>,
    /// Copper wires as indices into [poles].
    pub wires: Vec<(usize, usize)>,
    /// Entities no candidate pole could cover.
    pub uncovered: Vec<PlacedEntity>,
    pub disconnected: bool,
}

/// Does a pole standing at [pole] (top-left) supply [r]? Overlap must be strict: touching edges do not count.
pub fn supplies(spec: &PoleSpec, pole: Tile, r: &Rect) -> bool {
    let cx = pole.x as f64 + spec.size as f64 / 2.0;
    let cy = pole.y as f64 + spec.size as f64 / 2.0;
    let s = spec.supply_half;
    (r.x as f64) < cx + s && ((r.x + r.w) as f64) > cx - s && (r.y as f64) < cy + s && ((r.y + r.h) as f64) > cy - s
}

fn center(spec: &PoleSpec, t: Tile) -> (f64, f64) {
    (t.x as f64 + spec.size as f64 / 2.0, t.y as f64 + spec.size as f64 / 2.0)
}

/// Whether a pole of [spec] fits at [t] (top-left) among [occupied] tiles.
fn fits(spec: &PoleSpec, occupied: &HashSet<Tile>, t: Tile) -> bool {
    (0..spec.size).all(|dy| (0..spec.size).all(|dx| !occupied.contains(&Tile::new(t.x + dx, t.y + dy))))
}

/// The first element of [items] with the smallest [key] (Kotlin's `minByOrNull` over a Double key).
fn min_by_first<T: Copy>(items: impl IntoIterator<Item = T>, key: impl Fn(T) -> f64) -> Option<T> {
    let mut best: Option<(T, f64)> = None;
    for x in items {
        let v = key(x);
        match best {
            Some((_, b)) if b.total_cmp(&v).is_le() => {}
            _ => best = Some((x, v)),
        }
    }
    best.map(|(x, _)| x)
}

fn pole_entity(pole_name: &str, spec: &PoleSpec, t: Tile) -> PlacedEntity {
    PlacedEntity { w: spec.size, h: spec.size, ..PlacedEntity::new(pole_name, Kind::Pole, t.x, t.y, Dir::N) }
}

/// P1: after routing, cover every machine and inserter with poles placed greedily on free tiles (most
/// newly covered entities first, ties to the candidate nearest an existing pole), then wire them with a
/// minimum spanning tree, adding bridge poles along the line between components when wires cannot reach.
pub fn place_poles(
    entities: &[PlacedEntity],
    candidates: &[Tile],
    pole_name: &str,
    fixed_poles: &[Tile],
) -> PowerResult {
    let spec = game().pole(pole_name).clone();
    let mut occupied: HashSet<Tile> = HashSet::new();
    for e in entities {
        occupied.extend(e.rect().iter_tiles());
    }
    let mut distinct = HashSet::new();
    let cands: Vec<Tile> =
        candidates.iter().copied().filter(|t| fits(&spec, &occupied, *t)).filter(|t| distinct.insert(*t)).collect();
    let needs: Vec<&PlacedEntity> = entities
        .iter()
        .filter(|e| matches!(e.kind, Kind::Machine | Kind::Inserter | Kind::Beacon | Kind::Roboport))
        .collect();

    let mut poles: Vec<Tile> = Vec::new();
    for t in fixed_poles {
        poles.push(*t);
        mark_occupied(*t, &spec, &mut occupied);
    }
    // A whole factory (millions of candidate tiles): the same greedy, kept up incrementally (see placePolesLarge). Py
    // utility science's 1452 x 1517 factory spent over an hour here.
    if cands.len() > LARGE_POLE_SEARCH {
        return place_poles_large(&spec, pole_name, &needs, &cands, poles, &mut occupied);
    }
    let mut covered: Vec<bool> = needs.iter().map(|e| poles.iter().any(|p| supplies(&spec, *p, &e.rect()))).collect();
    let cover_lists: Vec<Vec<usize>> =
        cands.iter().map(|c| (0..needs.len()).filter(|&i| supplies(&spec, *c, &needs[i].rect())).collect()).collect();

    while covered.iter().any(|c| !c) {
        let mut best: Option<usize> = None;
        let mut best_gain = 0;
        let mut best_dist = f64::MAX;
        for (ci, &c) in cands.iter().enumerate() {
            if !fits(&spec, &occupied, c) {
                continue;
            }
            let gain = cover_lists[ci].iter().filter(|&&i| !covered[i]).count();
            if gain == 0 || gain < best_gain {
                continue;
            }
            let (cx, cy) = center(&spec, c);
            let d = poles
                .iter()
                .map(|p| {
                    let (px, py) = center(&spec, *p);
                    hypot(cx - px, cy - py)
                })
                .reduce(jmin)
                .unwrap_or(0.0);
            if gain > best_gain || d < best_dist {
                best = Some(ci);
                best_gain = gain;
                best_dist = d;
            }
        }
        let Some(b) = best else { break };
        poles.push(cands[b]);
        mark_occupied(cands[b], &spec, &mut occupied);
        for &i in &cover_lists[b] {
            covered[i] = true;
        }
    }
    let uncovered: Vec<PlacedEntity> = (0..needs.len()).filter(|&i| !covered[i]).map(|i| needs[i].clone()).collect();

    // Connect: add bridge poles until one component, then take the MST.
    let mut guard = 0;
    loop {
        let g0 = guard;
        guard += 1;
        if g0 >= 200 {
            break;
        }
        let comps = components(&poles, &spec);
        if comps.iter().max().copied().unwrap_or(0) == 0 {
            break;
        }
        // Nearest pair of poles in different components.
        let (mut bi, mut bj, mut bd) = (usize::MAX, usize::MAX, f64::MAX);
        for i in 0..poles.len() {
            for j in 0..poles.len() {
                if comps[i] == comps[j] || j <= i {
                    continue;
                }
                let (ax, ay) = center(&spec, poles[i]);
                let (bx, by) = center(&spec, poles[j]);
                let d = hypot(ax - bx, ay - by);
                if d < bd {
                    bd = d;
                    bi = i;
                    bj = j;
                }
            }
        }
        let free: Vec<Tile> = cands.iter().copied().filter(|t| fits(&spec, &occupied, *t)).collect();
        let Some(bridge) = bridge_pole(poles[bi], poles[bj], &spec, &free) else { break };
        poles.push(bridge);
        mark_occupied(bridge, &spec, &mut occupied);
    }
    let disconnected = components(&poles, &spec).iter().max().copied().unwrap_or(0) > 0;
    let wires = mst(&poles, &spec);
    let placed: Vec<PlacedEntity> = poles.iter().map(|t| pole_entity(pole_name, &spec, *t)).collect();
    PowerResult { ok: uncovered.is_empty() && !disconnected, poles: placed, wires, uncovered, disconnected }
}

/// Candidate counts above which [place_poles] runs [place_poles_large].
pub const LARGE_POLE_SEARCH: usize = 150_000;

fn key(cx: i32, cy: i32) -> i64 {
    ((cx as i64) << 32) | (cy as i64 & 0xffff_ffff)
}

/// Poles found through a grid of cells one wire reach wide (the large path's `poles`, `grid` and `addPole`).
struct PoleGrid<'s> {
    spec: &'s PoleSpec,
    reach_cell: i32,
    poles: Vec<Tile>,
    grid: HashMap<i64, Vec<usize>>,
}

impl PoleGrid<'_> {
    fn cell_of(&self, t: Tile) -> (i32, i32) {
        (t.x.div_euclid(self.reach_cell), t.y.div_euclid(self.reach_cell))
    }

    fn add(&mut self, t: Tile) {
        self.poles.push(t);
        let (cx, cy) = self.cell_of(t);
        self.grid.entry(key(cx, cy)).or_default().push(self.poles.len() - 1);
    }

    /// Distance from [t] to the nearest pole (rings of grid cells until one is found), or 0 with none.
    fn nearest(&self, t: Tile) -> f64 {
        if self.poles.is_empty() {
            return 0.0;
        }
        let (cx, cy) = self.cell_of(t);
        let (tx, ty) = center(self.spec, t);
        let mut best = f64::MAX;
        let mut r: i32 = 0;
        while r < 4096 {
            for dy in -r..=r {
                for dx in -r..=r {
                    if dx.abs().max(dy.abs()) != r {
                        continue;
                    }
                    if let Some(l) = self.grid.get(&key(cx + dx, cy + dy)) {
                        for &i in l {
                            let (px, py) = center(self.spec, self.poles[i]);
                            best = jmin(best, hypot(tx - px, ty - py));
                        }
                    }
                }
            }
            // Anything in a farther ring is at least r cells away.
            if best < f64::MAX && best <= r as f64 * self.reach_cell as f64 {
                break;
            }
            r += 1;
        }
        best
    }

    /// Components under wire reach, through the grid (wire reach fits one cell).
    fn comps(&self) -> Vec<i32> {
        let mut comp = vec![-1; self.poles.len()];
        let mut c = 0;
        for s0 in 0..self.poles.len() {
            if comp[s0] >= 0 {
                continue;
            }
            let mut stack = vec![s0];
            comp[s0] = c;
            while let Some(i) = stack.pop() {
                let (cx, cy) = self.cell_of(self.poles[i]);
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if let Some(l) = self.grid.get(&key(cx + dx, cy + dy)) {
                            for &j in l {
                                if comp[j] < 0 && reach(self.spec, self.poles[i], self.poles[j]) {
                                    comp[j] = c;
                                    stack.push(j);
                                }
                            }
                        }
                    }
                }
            }
            c += 1;
        }
        comp
    }
}

/// [place_poles] for a whole factory: the same greedy cover (most newly covered entities first, ties to the candidate
/// nearest a pole, among the best few), with each candidate's gain kept up as entities get covered and a heap to find
/// the best, poles found through a grid; then bridges between components, nearest pairs found through the grid too.
fn place_poles_large(
    spec: &PoleSpec,
    pole_name: &str,
    needs: &[&PlacedEntity],
    cands: &[Tile],
    fixed: Vec<Tile>,
    occupied: &mut HashSet<Tile>,
) -> PowerResult {
    let reach_cell = 1.max(spec.wire_reach.ceil() as i32);
    let mut pg = PoleGrid { spec, reach_cell, poles: Vec::new(), grid: HashMap::new() };
    for t in fixed {
        pg.add(t);
    }
    // Which candidates cover which entities, both ways, through a grid of the entities.
    let half = spec.supply_half;
    let e_cell = 16;
    let mut e_grid: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, e) in needs.iter().enumerate() {
        for gy in e.y.div_euclid(e_cell)..=(e.y + e.h - 1).div_euclid(e_cell) {
            for gx in e.x.div_euclid(e_cell)..=(e.x + e.w - 1).div_euclid(e_cell) {
                e_grid.entry(key(gx, gy)).or_default().push(i);
            }
        }
    }
    let mut covered: Vec<bool> = needs.iter().map(|e| pg.poles.iter().any(|p| supplies(spec, *p, &e.rect()))).collect();
    let mut cover_idx: Vec<Vec<usize>> = vec![Vec::new(); cands.len()];
    let mut need_cands: Vec<Vec<usize>> = vec![Vec::new(); needs.len()];
    for (ci, c) in cands.iter().enumerate() {
        let cx = c.x as f64 + spec.size as f64 / 2.0;
        let cy = c.y as f64 + spec.size as f64 / 2.0;
        let mut seen: Vec<usize> = Vec::new();
        for gy in ((cy - half).floor() as i32).div_euclid(e_cell)..=((cy + half).ceil() as i32).div_euclid(e_cell) {
            for gx in ((cx - half).floor() as i32).div_euclid(e_cell)..=((cx + half).ceil() as i32).div_euclid(e_cell) {
                if let Some(l) = e_grid.get(&key(gx, gy)) {
                    for &i in l {
                        if !seen.contains(&i) && supplies(spec, *c, &needs[i].rect()) {
                            seen.push(i);
                        }
                    }
                }
            }
        }
        seen.sort_unstable();
        // (Each entity's candidates come in candidate order whatever order the set gave them.)
        for &n in &seen {
            need_cands[n].push(ci);
        }
        cover_idx[ci] = seen;
    }
    let mut gain: Vec<i32> =
        (0..cands.len()).map(|ci| cover_idx[ci].iter().filter(|&&n| !covered[n]).count() as i32).collect();
    // Max-heap on gain, then candidate order; entries go stale as gains fall and are put back with the new gain.
    let mut heap = JavaPriorityQueue::new(|a: &i64, b: &i64| {
        (b >> 32).cmp(&(a >> 32)).then((a & 0xffff_ffff).cmp(&(b & 0xffff_ffff)))
    });
    let push = |heap: &mut JavaPriorityQueue<i64, _>, gain: &[i32], ci: usize| {
        if gain[ci] > 0 {
            heap.add(((gain[ci] as i64) << 32) | ci as i64);
        }
    };
    for ci in 0..cands.len() {
        push(&mut heap, &gain, ci);
    }
    while !heap.is_empty() {
        // The best few still valid at the top gain; the one nearest a pole is placed, the others go back.
        let mut top: Vec<usize> = Vec::new();
        let mut g: i64 = -1;
        while !heap.is_empty() && top.len() < 64 {
            let h = *heap.peek().unwrap();
            let hg = h >> 32;
            let ci = (h & 0xffff_ffff) as usize;
            if g >= 0 && hg < g {
                break;
            }
            heap.poll();
            if hg != gain[ci] as i64 {
                push(&mut heap, &gain, ci);
                continue;
            }
            if !fits(spec, occupied, cands[ci]) {
                continue;
            }
            if g < 0 {
                g = hg;
            }
            top.push(ci);
        }
        if top.is_empty() {
            break;
        }
        let mut best = top[0];
        let mut best_d = pg.nearest(cands[best]);
        for &ci in &top[1..] {
            let d = pg.nearest(cands[ci]);
            if d.total_cmp(&best_d).then(ci.cmp(&best)).is_lt() {
                best = ci;
                best_d = d;
            }
        }
        for &ci in &top {
            if ci != best {
                push(&mut heap, &gain, ci);
            }
        }
        let t = cands[best];
        pg.add(t);
        mark_occupied(t, spec, occupied);
        for &n in &cover_idx[best] {
            if !covered[n] {
                covered[n] = true;
                for &c in &need_cands[n] {
                    gain[c] -= 1;
                }
            }
        }
    }
    let uncovered: Vec<PlacedEntity> = (0..needs.len()).filter(|&i| !covered[i]).map(|i| needs[i].clone()).collect();

    // Candidates by grid cell, for bridges.
    let mut c_grid: HashMap<i64, Vec<usize>> = HashMap::new();
    for (ci, c) in cands.iter().enumerate() {
        let (cx, cy) = pg.cell_of(*c);
        c_grid.entry(key(cx, cy)).or_default().push(ci);
    }
    let mut guard = 0;
    // Pairs no bridge could join (no free candidate between them): the next nearest pair is tried instead.
    let mut blocked: HashSet<(usize, usize)> = HashSet::new();
    loop {
        let g0 = guard;
        guard += 1;
        if g0 >= 4 * pg.poles.len() + 100 {
            break;
        }
        let comp = pg.comps();
        if comp.iter().max().copied().unwrap_or(0) == 0 {
            break;
        }
        // A pole of a component other than the largest, and the nearest pole outside its component.
        let mut sizes: IndexMap<i32, usize> = IndexMap::new();
        for &c in &comp {
            *sizes.entry(c).or_insert(0) += 1;
        }
        let mut main = -1;
        let mut most = 0;
        for (&c, &n) in &sizes {
            if main < 0 || n > most {
                main = c;
                most = n;
            }
        }
        // The nearest pair of poles in different components, one of them outside the largest. (The Kotlin version
        // took the first such pole in index order and the nearest to it, its rings starting one cell out: a far
        // component was bridged from a pole on its far side, wire reach by wire reach, until free tiles ran out.)
        let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
        for &p in &pg.poles {
            let (cx, cy) = pg.cell_of(p);
            (x0, x1, y0, y1) = (x0.min(cx), x1.max(cx), y0.min(cy), y1.max(cy));
        }
        let cell = pg.reach_cell as f64;
        let (mut bi, mut bj, mut bd) = (usize::MAX, usize::MAX, f64::MAX);
        for i in 0..pg.poles.len() {
            if comp[i] == main {
                continue;
            }
            let (cx, cy) = pg.cell_of(pg.poles[i]);
            let (ax, ay) = center(spec, pg.poles[i]);
            let max_r = (cx - x0).max(x1 - cx).max(cy - y0).max(y1 - cy);
            let mut r: i32 = 0;
            // (A pole in ring r is at least r - 1 cells away.)
            while r <= max_r && ((r - 1).max(0) as f64) * cell <= bd {
                for dy in -r..=r {
                    for dx in -r..=r {
                        if dx.abs().max(dy.abs()) != r {
                            continue;
                        }
                        if let Some(l) = pg.grid.get(&key(cx + dx, cy + dy)) {
                            for &j in l {
                                if comp[j] == comp[i] || blocked.contains(&(i.min(j), i.max(j))) {
                                    continue;
                                }
                                let (bx, by) = center(spec, pg.poles[j]);
                                let d = hypot(ax - bx, ay - by);
                                if d < bd || (d == bd && (i, j) < (bi, bj)) {
                                    bd = d;
                                    bi = i;
                                    bj = j;
                                }
                            }
                        }
                    }
                }
                r += 1;
            }
        }
        if bi == usize::MAX {
            break;
        }
        // A bridge pole from either end towards the other.
        let near = |from: usize, occupied: &HashSet<Tile>| -> Vec<Tile> {
            let (gx, gy) = pg.cell_of(pg.poles[from]);
            (-1..=1)
                .flat_map(|dy| (-1..=1).map(move |dx| (dx, dy)))
                .flat_map(|(dx, dy)| c_grid.get(&key(gx + dx, gy + dy)).map(|l| l.as_slice()).unwrap_or(&[]))
                .map(|&ci| cands[ci])
                .filter(|t| reach(spec, pg.poles[from], *t) && fits(spec, occupied, *t))
                .collect()
        };
        let bridge = bridge_pole(pg.poles[bi], pg.poles[bj], spec, &near(bi, occupied))
            .or_else(|| bridge_pole(pg.poles[bj], pg.poles[bi], spec, &near(bj, occupied)));
        match bridge {
            Some(b) => {
                pg.add(b);
                mark_occupied(b, spec, occupied);
            }
            None => {
                blocked.insert((bi.min(bj), bi.max(bj)));
            }
        }
    }
    let disconnected = pg.comps().iter().max().copied().unwrap_or(0) > 0;
    let wires = mst(&pg.poles, spec);
    let placed: Vec<PlacedEntity> = pg.poles.iter().map(|t| pole_entity(pole_name, spec, *t)).collect();
    PowerResult { ok: uncovered.is_empty() && !disconnected, poles: placed, wires, uncovered, disconnected }
}

fn mark_occupied(t: Tile, spec: &PoleSpec, occ: &mut HashSet<Tile>) {
    for dy in 0..spec.size {
        for dx in 0..spec.size {
            occ.insert(Tile::new(t.x + dx, t.y + dy));
        }
    }
}

fn reach(spec: &PoleSpec, a: Tile, b: Tile) -> bool {
    let (ax, ay) = center(spec, a);
    let (bx, by) = center(spec, b);
    hypot(ax - bx, ay - by) <= spec.wire_reach + 1e-9
}

/// Component label per pole under wire reach.
fn components(poles: &[Tile], spec: &PoleSpec) -> Vec<i32> {
    let mut comp = vec![-1; poles.len()];
    let mut c = 0;
    for s in 0..poles.len() {
        if comp[s] >= 0 {
            continue;
        }
        let mut stack = vec![s];
        comp[s] = c;
        while let Some(i) = stack.pop() {
            for j in 0..poles.len() {
                if comp[j] < 0 && reach(spec, poles[i], poles[j]) {
                    comp[j] = c;
                    stack.push(j);
                }
            }
        }
        c += 1;
    }
    comp
}

/// The free candidate nearest the point one wire reach from [a] towards [b].
fn bridge_pole(a: Tile, b: Tile, spec: &PoleSpec, cands: &[Tile]) -> Option<Tile> {
    let (ax, ay) = center(spec, a);
    let (bx, by) = center(spec, b);
    let d = hypot(bx - ax, by - ay);
    let step = jmin(d / 2.0, spec.wire_reach * 0.9);
    let tx = ax + (bx - ax) / d * step;
    let ty = ay + (by - ay) / d * step;
    min_by_first(cands.iter().copied().filter(|c| reach(spec, a, *c)), |c| {
        let (cx, cy) = center(spec, c);
        hypot(cx - tx, cy - ty) + 0.5 * hypot(cx - bx, cy - by)
    })
}

/// Prim's minimum spanning tree over poles within wire reach.
fn mst(poles: &[Tile], spec: &PoleSpec) -> Vec<(usize, usize)> {
    if poles.len() < 2 {
        return Vec::new();
    }
    let n = poles.len();
    let mut in_tree = vec![false; n];
    let mut best = vec![f64::MAX; n];
    let mut from: Vec<Option<usize>> = vec![None; n];
    let mut edges = Vec::new();
    // Run Prim from every unreached pole so disconnected parts still get their own trees.
    for root in 0..n {
        if in_tree[root] {
            continue;
        }
        best[root] = 0.0;
        loop {
            let mut u: Option<usize> = None;
            for i in 0..n {
                if !in_tree[i] && best[i] < f64::MAX && u.is_none_or(|u| best[i] < best[u]) {
                    u = Some(i);
                }
            }
            let Some(u) = u else { break };
            in_tree[u] = true;
            if let Some(f) = from[u] {
                edges.push((f, u));
            }
            for v in 0..n {
                if in_tree[v] || !reach(spec, poles[u], poles[v]) {
                    continue;
                }
                let (ux, uy) = center(spec, poles[u]);
                let (vx, vy) = center(spec, poles[v]);
                let d = hypot(ux - vx, uy - vy);
                if d < best[v] {
                    best[v] = d;
                    from[v] = Some(u);
                }
            }
        }
    }
    edges
}

/// P2: pole positions on a fixed lattice, reserved as obstacles before placement. Medium poles every 7
/// tiles (7x7 supply), substations every 18; the lattice is offset so supply areas tile the box.
pub fn pole_lattice(w: i32, h: i32, pole_name: &str) -> Vec<Tile> {
    let g = game();
    let spec = g.pole(pole_name);
    let pitch = ((2.0 * spec.supply_half) as i32).min(spec.wire_reach as i32);
    let off = (pitch - spec.size) / 2;
    let mut out: Vec<Tile> = Vec::new();
    let mut y = off;
    while y < h + pitch / 2 {
        let mut x = off;
        while x < w + pitch / 2 {
            out.push(Tile::new(x.min(w - spec.size), y.min(h - spec.size)));
            x += pitch;
        }
        y += pitch;
    }
    let mut seen = HashSet::new();
    out.retain(|t| seen.insert(*t));
    out
}

/// Free candidate tiles for poles: the box, plus a 1-tile ring around it when allowed, plus [extra] tiles.
pub fn pole_candidates(w: i32, h: i32, ring: bool, extra: &[Tile]) -> Vec<Tile> {
    let r = if ring { 1 } else { 0 };
    let mut out = Vec::new();
    for y in -r..h + r {
        for x in -r..w + r {
            out.push(Tile::new(x, y));
        }
    }
    out.extend_from_slice(extra);
    out
}
