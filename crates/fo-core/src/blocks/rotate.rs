//! Port of src/main/kotlin/blocks/Rotate.kt: block layouts turned by quarter turns.

use crate::geom::{Dir, Kind, Layout, PlacedEntity, Tile};
use crate::place::{PlacedMachine, Placement};
use crate::search::TrialResult;
use crate::validate::{OutputSpec, SourceSpec};

/// [d] turned clockwise [r] quarter turns.
pub fn turned(d: Dir, r: i32) -> Dir {
    Dir::from_ordinal((d.ordinal() + r.rem_euclid(4) as usize) % 4)
}

/// Tile [t] of a [w] x [h] box after turning the box clockwise [r] quarter turns (the box becomes h x w if r is odd).
pub fn turn_tile(t: Tile, w: i32, h: i32, r: i32) -> Tile {
    match r.rem_euclid(4) {
        0 => t,
        1 => Tile::new(h - 1 - t.y, t.x),
        2 => Tile::new(w - 1 - t.x, h - 1 - t.y),
        _ => Tile::new(t.y, w - 1 - t.x),
    }
}

/// A finished block layout turned clockwise [r] quarter turns: every entity's footprint, direction (travel, pickup
/// side, open side, fluid input side) and every port tile turn with the box. Turning keeps handedness, so belt lanes,
/// inserter drop lanes and machine mirroring stay as they were; the factory is validated as a whole anyway.
///
/// (As in the Kotlin version, a turned layout keeps no circuit wires, ground tiles, summary or heat ports: the factory
/// gates its belts again as a whole.)
pub fn turn_layout(t: &TrialResult, r: i32) -> TrialResult {
    let q = r.rem_euclid(4);
    if q == 0 {
        return t.clone();
    }
    let (w, h) = (t.w, t.h);
    let (nw, nh) = if q % 2 == 1 { (h, w) } else { (w, h) };
    let rect = |x: i32, y: i32, ew: i32, eh: i32| -> (Tile, (i32, i32)) {
        // The turned rectangle's top-left is the turned corner that ends up smallest in both coordinates.
        let a = turn_tile(Tile::new(x, y), w, h, q);
        let b = turn_tile(Tile::new(x + ew - 1, y + eh - 1), w, h, q);
        (Tile::new(a.x.min(b.x), a.y.min(b.y)), if q % 2 == 1 { (eh, ew) } else { (ew, eh) })
    };
    let layout = t.layout.as_ref().expect("a layout to turn");
    let ents: Vec<PlacedEntity> = layout
        .entities
        .iter()
        .map(|e| {
            let (p, s) = rect(e.x, e.y, e.w, e.h);
            // A copy, so that every other field turns with it (a requester's request, a chest's bar, a belt read by a
            // gate).
            PlacedEntity { x: p.x, y: p.y, dir: turned(e.dir, q), w: s.0, h: s.1, ..e.clone() }
        })
        .collect();
    let machines: Vec<PlacedMachine> = t
        .placement
        .as_ref()
        .expect("a placement to turn")
        .machines
        .iter()
        .map(|pm| {
            let size = layout
                .entities
                .iter()
                .find(|e| e.kind == Kind::Machine && e.x == pm.x && e.y == pm.y)
                .map(|e| (e.w, e.h))
                .unwrap_or((3, 3));
            let (p, _) = rect(pm.x, pm.y, size.0, size.1);
            PlacedMachine { x: p.x, y: p.y, rot: turned(pm.rot, q), ..*pm }
        })
        .collect();
    TrialResult {
        success: true,
        w: nw,
        h: nh,
        seed: t.seed,
        layout: Some(Layout {
            w: nw,
            h: nh,
            entities: ents,
            wires: layout.wires.clone(),
            label: layout.label.clone(),
            tiles: vec![],
            circuit_wires: vec![],
        }),
        placement: Some(Placement { w: nw, h: nh, machines }),
        errors: t.errors.clone(),
        route: None,
        score: t.score,
        stage: t.stage.clone(),
        anneal_t0: t.anneal_t0,
        millis: t.millis,
        notes: t.notes.clone(),
        sources: t.sources.iter().map(|s| SourceSpec { tile: turn_tile(s.tile, w, h, q), ..s.clone() }).collect(),
        // (A local fluid sink's valve tile turns with its port: left where it was, the valve went unplaced, or, with
        // another pipe on that tile by chance, the factory was stitched valid and could not be written.)
        outputs: t
            .outputs
            .iter()
            .map(|o| OutputSpec { tile: turn_tile(o.tile, w, h, q), sink: o.sink.map(|s| turn_tile(s, w, h, q)), ..o.clone() })
            .collect(),
        summary: None,
        heat_ports: vec![],
    }
}
