//! Port of src/main/kotlin/power/Roboports.kt: roboports over the chests robots serve, joined into one network.

use crate::data::game_constants::game;
use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use indexmap::{IndexMap, IndexSet};
use std::collections::{HashMap, HashSet, VecDeque};

/// Roboports placed, and what could not be done.
#[derive(Clone, Debug, PartialEq)]
pub struct Roboports {
    pub roboports: Vec<PlacedEntity>,
    pub notes: Vec<String>,
}

/// Roboports over the chests robots serve (blocks.bot_links: provider and requester chests at the ports of small links
/// between blocks), one logistic network. First each chest gets a roboport whose logistic area reaches it, on a free
/// 4 x 4 spot covering as many chests still uncovered as it can; then the networks join: two roboports are one network
/// when their logistic areas meet (centres at most twice the radius apart on both axes), and roboports go on free spots
/// along the way from one network to the nearest other until they meet. [taken0]: tiles to keep free besides the
/// entities'. A chest no spot reaches, or a network nothing joins, is a note (in game its robots would not get there).
pub fn place_roboports(
    entities: &[PlacedEntity],
    chests: &[Tile],
    w: i32,
    h: i32,
    taken0: &IndexSet<Tile>,
) -> Roboports {
    if chests.is_empty() {
        return Roboports { roboports: Vec::new(), notes: Vec::new() };
    }
    let g = game();
    let size = g.roboport.size;
    let r = g.roboport.logistic_radius;
    let mut notes: Vec<String> = Vec::new();
    let mut taken: HashSet<Tile> = taken0.iter().copied().collect();
    for e in entities {
        taken.extend(e.rect().iter_tiles());
    }
    let fits = |taken: &HashSet<Tile>, x: i32, y: i32| {
        x >= 0
            && y >= 0
            && x + size <= w
            && y + size <= h
            && (0..size).all(|dx| (0..size).all(|dy| !taken.contains(&Tile::new(x + dx, y + dy))))
    };
    // (Positions are top-left corners; a roboport's centre is 2 tiles in.)
    let covers = |p: Tile, t: Tile| {
        (t.x as f64 + 0.5 - (p.x as f64 + size as f64 / 2.0)).abs() <= r as f64
            && (t.y as f64 + 0.5 - (p.y as f64 + size as f64 / 2.0)).abs() <= r as f64
    };
    let linked = |a: Tile, b: Tile| (a.x - b.x).abs() <= 2 * r && (a.y - b.y).abs() <= 2 * r;
    // The free spot nearest [c] (top-left), at most [reach] away on both axes, that [ok] accepts.
    let near = |taken: &HashSet<Tile>, c: Tile, reach: i32, ok: &dyn Fn(Tile) -> bool| -> Option<Tile> {
        for d in 0..=reach {
            for dy in -d..=d {
                for dx in -d..=d {
                    if dx.abs().max(dy.abs()) != d {
                        continue;
                    }
                    let p = Tile::new(c.x + dx, c.y + dy);
                    if fits(taken, p.x, p.y) && ok(p) {
                        return Some(p);
                    }
                }
            }
        }
        None
    };
    let mut placed: Vec<Tile> = Vec::new();
    let place = |placed: &mut Vec<Tile>, taken: &mut HashSet<Tile>, p: Tile| {
        placed.push(p);
        for dy in 0..size {
            for dx in 0..size {
                taken.insert(Tile::new(p.x + dx, p.y + dy));
            }
        }
    };

    // 1. Cover every chest.
    let mut left: Vec<Tile> = chests.iter().copied().filter(|c| !placed.iter().any(|p| covers(*p, *c))).collect();
    while let Some(&c) = left.first() {
        let mut best: Option<Tile> = None;
        let mut most = 0;
        let span = r - size;
        for dy in (-span..=span).step_by(3) {
            for dx in (-span..=span).step_by(3) {
                let p = Tile::new(c.x + dx - size / 2, c.y + dy - size / 2);
                if !covers(p, c) || !fits(&taken, p.x, p.y) {
                    continue;
                }
                let n = left.iter().filter(|t| covers(p, **t)).count();
                if n > most {
                    best = Some(p);
                    most = n;
                }
            }
        }
        let spot = best.or_else(|| near(&taken, Tile::new(c.x - size / 2, c.y - size / 2), span, &|p| covers(p, c)));
        let Some(spot) = spot else {
            notes.push(format!("no room for a roboport within reach of the chest at {}", c));
            left.remove(0);
            continue;
        };
        place(&mut placed, &mut taken, spot);
        left.retain(|t| !covers(spot, *t));
    }

    // 2. One network. Candidate spots: one free 4 x 4 spot per 8 x 8 cell where one fits. From the largest network, the
    // shortest chain of candidates (each within reach of the last) to any other network gets roboports; again until
    // none is apart, or nothing reaches the rest (a network of its own, a note).
    let cell = 8;
    let mut cands: Vec<Tile> = Vec::new();
    for cy in (0..h).step_by(cell as usize) {
        for cx in (0..w).step_by(cell as usize) {
            let found = (cy..(cy + cell).min(h))
                .flat_map(|y| (cx..(cx + cell).min(w)).map(move |x| (x, y)))
                .find(|&(x, y)| fits(&taken, x, y));
            if let Some((x, y)) = found {
                cands.push(Tile::new(x, y));
            }
        }
    }
    let components = |placed: &[Tile]| -> Vec<Vec<Tile>> {
        let mut parent: Vec<usize> = (0..placed.len()).collect();
        fn find(parent: &mut [usize], x: usize) -> usize {
            let mut a = x;
            while parent[a] != a {
                parent[a] = parent[parent[a]];
                a = parent[a];
            }
            a
        }
        for i in 0..placed.len() {
            for j in i + 1..placed.len() {
                if linked(placed[i], placed[j]) {
                    let fi = find(&mut parent, i);
                    let fj = find(&mut parent, j);
                    parent[fi] = fj;
                }
            }
        }
        let mut groups: IndexMap<usize, Vec<Tile>> = IndexMap::new();
        for (i, &t) in placed.iter().enumerate() {
            let root = find(&mut parent, i);
            groups.entry(root).or_default().push(t);
        }
        groups.into_values().collect()
    };
    let mut apart: HashSet<Tile> = HashSet::new();
    let mut rounds = 0;
    loop {
        let r0 = rounds;
        rounds += 1;
        if r0 >= 200 {
            break;
        }
        let comps = components(&placed);
        // The first largest network.
        let mut main_i: Option<usize> = None;
        for (i, c) in comps.iter().enumerate() {
            if main_i.is_none_or(|m| comps[m].len() < c.len()) {
                main_i = Some(i);
            }
        }
        let Some(main_i) = main_i else { break };
        let main = &comps[main_i];
        let goal: IndexSet<Tile> = comps
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != main_i)
            .flat_map(|(_, c)| c.iter().copied())
            .filter(|t| !apart.contains(t))
            .collect();
        if goal.is_empty() {
            break;
        }
        // BFS over main's roboports, the candidates and the goal roboports, through cells of 2r.
        let mut nodes: Vec<Tile> = main.clone();
        nodes.extend(cands.iter().copied().filter(|c| fits(&taken, c.x, c.y)));
        nodes.extend(goal.iter().copied());
        let mut bucket: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (k, t) in nodes.iter().enumerate() {
            bucket.entry((t.x / (2 * r), t.y / (2 * r))).or_default().push(k);
        }
        let mut from: Vec<i64> = vec![-2; nodes.len()];
        let mut queue: VecDeque<usize> = VecDeque::new();
        for (i, f) in from.iter_mut().enumerate().take(main.len()) {
            *f = -1;
            queue.push_back(i);
        }
        let mut hit: Option<usize> = None;
        while hit.is_none() {
            let Some(u) = queue.pop_front() else { break };
            let bx = nodes[u].x / (2 * r);
            let by = nodes[u].y / (2 * r);
            // (The first goal found is the one taken. The Kotlin version's break ended only the cell, so a goal in a
            // later cell, as near, replaced it.)
            'scan: for ddy in -1..=1 {
                for ddx in -1..=1 {
                    for &v in bucket.get(&(bx + ddx, by + ddy)).map(|l| l.as_slice()).unwrap_or(&[]) {
                        if from[v] != -2 || !linked(nodes[u], nodes[v]) {
                            continue;
                        }
                        from[v] = u as i64;
                        if goal.contains(&nodes[v]) {
                            hit = Some(v);
                            break 'scan;
                        }
                        queue.push_back(v);
                    }
                }
            }
        }
        let Some(hit) = hit else {
            for (i, comp) in comps.iter().enumerate() {
                if i == main_i || !comp.iter().any(|t| goal.contains(t)) {
                    continue;
                }
                notes.push(format!(
                    "roboports at {} ({}) could not be joined to the rest: no free spots in between (a network of their own)",
                    comp[0],
                    comp.len()
                ));
                apart.extend(comp.iter().copied());
            }
            continue;
        };
        let mut v = from[hit];
        while v >= 0 && !main.contains(&nodes[v as usize]) {
            let t = nodes[v as usize];
            if fits(&taken, t.x, t.y) {
                place(&mut placed, &mut taken, t);
            }
            v = from[v as usize];
        }
    }
    let name = g.roboport.name;
    Roboports {
        roboports: placed.iter().map(|t| PlacedEntity::new(name, Kind::Roboport, t.x, t.y, Dir::N)).collect(),
        notes,
    }
}
