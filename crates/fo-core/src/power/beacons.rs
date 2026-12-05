//! Port of src/main/kotlin/power/Beacons.kt: beacon spots kept free before placement (a lattice), the spots worth
//! keeping for a placement, and beacons placed after routing like set-cover poles.

use crate::geom::{Dir, Kind, PlacedEntity, Rect, Tile};
use crate::plan::{beacon_need, in_beacon_range, BeaconSpec, ProductionPlan};
use indexmap::{IndexMap, IndexSet};
use std::collections::HashSet;

/// Beacons placed, and the machines (top-left tiles) still short of what their planned rate needs.
#[derive(Clone, Debug, PartialEq)]
pub struct BeaconResult {
    pub beacons: Vec<PlacedEntity>,
    pub short: Vec<Tile>,
}

impl BeaconResult {
    pub fn ok(&self) -> bool {
        self.short.is_empty()
    }
}

/// Beacons each machine of [plan] needs for its planned crafts, by machine top-left tile ([placed]: id -> tile).
pub fn beacon_needs(plan: &ProductionPlan, placed: &IndexMap<usize, Tile>) -> IndexMap<Tile, i32> {
    let mut out = IndexMap::new();
    for (&id, &t) in placed {
        let m = &plan.machines[id];
        let n = beacon_need(m.crafts, &m.beacon_crafts);
        if n > 0 {
            out.insert(t, n);
        }
    }
    out
}

/// Beacon spots kept free before placement, like the pole lattice: rows of beacons across the longer side of the box,
/// every [pitch] tiles, in runs of four with a one-tile gap (so belts can also cross on the surface) and a tile off
/// every edge (ports). The default pitch leaves room for a row of machines on each side of a beacon row with an
/// inserter between, and belts between the two rows (2m + 9 for machines m tiles tall); with more than four beacons
/// per machine one machine row sits between two beacon rows (m + 7), so both reach it. Spots on [blocked] tiles go.
pub fn beacon_lattice(
    w: i32,
    h: i32,
    spec: &BeaconSpec,
    plan: &ProductionPlan,
    per_machine: i32,
    pitch: Option<i32>,
    blocked: &IndexSet<Tile>,
) -> Vec<Tile> {
    let beaconed: Vec<_> = plan.machines.iter().filter(|m| m.beacons > 0).collect();
    if beaconed.is_empty() {
        return Vec::new();
    }
    let m = beaconed.iter().map(|b| b.w.max(b.h)).max().unwrap();
    let s = spec.size;
    let p = pitch.unwrap_or(if per_machine > 4 { s + m + 4 } else { s + 2 * m + 6 });
    let horizontal = w >= h;
    let across = if horizontal { h } else { w };
    let along = if horizontal { w } else { h };
    if across < s + 2 || along < s + 2 {
        return Vec::new();
    }
    let rows = (across - 2 - s) / p + 1;
    let span = (rows - 1) * p + s;
    let off = 1 + (across - 2 - span) / 2;
    let mut out = Vec::new();
    for r in 0..rows {
        let a = off + r * p;
        let mut j = 0;
        loop {
            let b = 1 + j * s + j / 4;
            if b + s > along - 1 {
                break;
            }
            let t = if horizontal { Tile::new(b, a) } else { Tile::new(a, b) };
            if !Rect::new(t.x, t.y, s, s).iter_tiles().any(|x| blocked.contains(&x)) {
                out.push(t);
            }
            j += 1;
        }
    }
    out
}

/// The lattice [spots] worth keeping for machines placed on [rects] with [needs] (by top-left tile): greedily the spot
/// in range of the most machines still short, until none is short or no spot helps.
pub fn pick_beacon_spots(spec: &BeaconSpec, needs: &IndexMap<Tile, i32>, rects: &[Rect], spots: &[Tile]) -> Vec<Tile> {
    let ms: Vec<&Rect> = rects.iter().filter(|r| needs.get(&Tile::new(r.x, r.y)).copied().unwrap_or(0) > 0).collect();
    let mut left: Vec<i32> = ms.iter().map(|r| needs[&Tile::new(r.x, r.y)]).collect();
    let reach: Vec<Vec<usize>> = spots
        .iter()
        .map(|t| {
            (0..ms.len()).filter(|&i| in_beacon_range(spec, t.x, t.y, ms[i].x, ms[i].y, ms[i].w, ms[i].h)).collect()
        })
        .collect();
    let mut taken = vec![false; spots.len()];
    loop {
        let mut best: Option<usize> = None;
        let mut gain = 0;
        for s in 0..spots.len() {
            if !taken[s] {
                let g = reach[s].iter().filter(|&&i| left[i] > 0).count();
                if g > gain {
                    best = Some(s);
                    gain = g;
                }
            }
        }
        let Some(best) = best else { break };
        taken[best] = true;
        for &i in &reach[best] {
            left[i] -= 1;
        }
    }
    spots.iter().enumerate().filter(|(i, _)| taken[*i]).map(|(_, t)| *t).collect()
}

/// After routing, like set-cover poles: starting from the free [lattice] spots, beacons go on free tiles in the box
/// (none on [keep_free]) where they bring the most machines short of their [needs] closer to them, until none is
/// short or no spot helps; then beacons every machine in range can do without are taken out, lattice spots first.
pub fn place_beacons(
    entities: &[PlacedEntity],
    spec: &BeaconSpec,
    needs: &IndexMap<Tile, i32>,
    lattice: &[Tile],
    w: i32,
    h: i32,
    keep_free: &IndexSet<Tile>,
) -> BeaconResult {
    let machines: Vec<&PlacedEntity> =
        entities.iter().filter(|e| e.kind == Kind::Machine && needs.get(&e.tile()).copied().unwrap_or(0) > 0).collect();
    if machines.is_empty() {
        return BeaconResult { beacons: Vec::new(), short: Vec::new() };
    }
    let need: Vec<i32> = machines.iter().map(|m| needs[&m.tile()]).collect();
    let mut have = vec![0; machines.len()];
    let mut occupied: HashSet<Tile> = HashSet::new();
    for e in entities {
        occupied.extend(e.rect().iter_tiles());
    }
    occupied.extend(keep_free.iter().copied());
    let s = spec.size;
    let free = |occupied: &HashSet<Tile>, t: Tile| {
        t.x >= 0
            && t.y >= 0
            && t.x + s <= w
            && t.y + s <= h
            && !Rect::new(t.x, t.y, s, s).iter_tiles().any(|x| occupied.contains(&x))
    };
    let in_range = |t: Tile| -> Vec<usize> {
        (0..machines.len())
            .filter(|&i| {
                let e = machines[i];
                in_beacon_range(spec, t.x, t.y, e.x, e.y, e.w, e.h)
            })
            .collect()
    };
    let mut beacons: Vec<Tile> = Vec::new();
    let mut reach: Vec<Vec<usize>> = Vec::new();
    let mut from_lattice: Vec<bool> = Vec::new();
    let mut add = |occupied: &mut HashSet<Tile>, have: &mut Vec<i32>, t: Tile, lat: bool| {
        occupied.extend(Rect::new(t.x, t.y, s, s).iter_tiles());
        let r = in_range(t);
        for &i in &r {
            have[i] += 1;
        }
        beacons.push(t);
        reach.push(r);
        from_lattice.push(lat);
    };
    // Each spot checked as it is added, so spots that overlap never both get a beacon (the lattice's do not; the
    // Kotlin version checked them all first).
    for &t in lattice {
        if free(&occupied, t) {
            add(&mut occupied, &mut have, t, true);
        }
    }

    // Greedy cover of the shortfall.
    let short = |have: &[i32]| (0..machines.len()).any(|i| have[i] < need[i]);
    if short(&have) {
        let mut cands: Vec<(Tile, Vec<usize>)> = Vec::new();
        for y in 0..=h - s {
            for x in 0..=w - s {
                let t = Tile::new(x, y);
                if !free(&occupied, t) {
                    continue;
                }
                let r = in_range(t);
                if r.iter().any(|&i| have[i] < need[i]) {
                    cands.push((t, r));
                }
            }
        }
        while short(&have) {
            let mut best: Option<usize> = None;
            let mut best_gain = 0;
            for (ci, c) in cands.iter().enumerate() {
                if !free(&occupied, c.0) {
                    continue;
                }
                let gain = c.1.iter().filter(|&&i| have[i] < need[i]).count();
                if gain > best_gain {
                    best = Some(ci);
                    best_gain = gain;
                }
            }
            let Some(b) = best else { break };
            add(&mut occupied, &mut have, cands[b].0, false);
        }
    }

    // Take out what nobody needs: lattice spots first, then the beacons reaching fewest machines.
    let mut order: Vec<usize> = (0..beacons.len()).collect();
    order.sort_by_key(|&b| (!from_lattice[b], reach[b].len()));
    let mut keep = vec![true; beacons.len()];
    for b in order {
        if reach[b].iter().all(|&i| have[i] > need[i]) {
            keep[b] = false;
            for &i in &reach[b] {
                have[i] -= 1;
            }
        }
    }
    let placed: Vec<PlacedEntity> = (0..beacons.len())
        .filter(|&b| keep[b])
        .map(|b| PlacedEntity {
            w: s,
            h: s,
            modules: Some(spec.modules.clone()),
            ..PlacedEntity::new(spec.name.clone(), Kind::Beacon, beacons[b].x, beacons[b].y, Dir::N)
        })
        .collect();
    let short: Vec<Tile> = (0..machines.len()).filter(|&i| have[i] < need[i]).map(|i| machines[i].tile()).collect();
    BeaconResult { beacons: placed, short }
}
