//! Belt neighbours and lanes as the game joins them on a build: what each belt, underground, splitter and loader
//! hands to and takes from, underground pairs, and each transport line's length (straight 1, curves by their turn,
//! an underground entrance its tunnel, a splitter's halves).

use super::protos::Protos;
use super::surface::Surface;
use std::collections::BTreeMap;

pub const BELT_TYPES: [&str; 5] = ["transport-belt", "underground-belt", "splitter", "loader", "loader-1x1"];

/// Curved lane lengths (outer, inner), as the game reads them back.
const CURVE_OUTER: f64 = 1.15234375;
const CURVE_INNER: f64 = 0.4140625;
/// A splitter's lanes: four of its halves' and four of its exits'.
const SPLITTER_IN: f64 = 0.69921875;

fn dir_vec(d: u8) -> (f64, f64) {
    match d / 4 % 4 {
        0 => (0.0, -1.0),
        1 => (1.0, 0.0),
        2 => (0.0, 1.0),
        _ => (-1.0, 0.0),
    }
}

#[derive(Default, Debug, Clone)]
pub struct BeltLinks {
    pub outputs: Vec<usize>,
    pub inputs: Vec<usize>,
    pub ug_pair: Option<usize>,
    pub lanes: Vec<f64>,
}

/// Where a belt-like entity hands its items on: points just past its front (with the direction they move in).
fn exits(s: &Surface, i: usize) -> Vec<(f64, f64)> {
    let e = &s.ents[i];
    let v = dir_vec(e.dir);
    match e.kind.as_str() {
        "transport-belt" => vec![(e.pos.0 + v.0, e.pos.1 + v.1)],
        "underground-belt" if e.io.as_deref() == Some("output") => vec![(e.pos.0 + v.0, e.pos.1 + v.1)],
        "splitter" => {
            let side = (-v.1, v.0);
            [-0.5, 0.5].iter().map(|k| (e.pos.0 + side.0 * k + v.0, e.pos.1 + side.1 * k + v.1)).collect()
        }
        "loader" if e.io.as_deref() == Some("output") => vec![(e.pos.0 + v.0 * 1.5, e.pos.1 + v.1 * 1.5)],
        "loader-1x1" if e.io.as_deref() == Some("output") => vec![(e.pos.0 + v.0, e.pos.1 + v.1)],
        _ => vec![],
    }
}

/// Whether entity [t] takes items moving in direction [d] onto it: a belt or an underground's entrance from behind
/// or a side, a splitter or an input loader only from behind.
fn takes(s: &Surface, t: usize, d: u8) -> bool {
    let e = &s.ents[t];
    let back = (d + 8) % 16;
    match e.kind.as_str() {
        "transport-belt" => e.dir != back,
        "underground-belt" => e.io.as_deref() == Some("input") && e.dir != back,
        "splitter" => e.dir == d,
        "loader" | "loader-1x1" => e.io.as_deref() == Some("input") && e.dir == d,
        _ => false,
    }
}

/// Every belt-like entity's neighbours and lanes.
pub fn link(s: &Surface, protos: &Protos) -> BTreeMap<usize, BeltLinks> {
    let mut out: BTreeMap<usize, BeltLinks> = BTreeMap::new();
    let belts: Vec<usize> =
        (0..s.ents.len()).filter(|&i| s.ents[i].valid && BELT_TYPES.contains(&s.ents[i].kind.as_str())).collect();
    for &i in &belts {
        out.insert(i, BeltLinks::default());
    }
    for &i in &belts {
        let d = s.ents[i].dir;
        for p in exits(s, i) {
            let to = s.around(p).into_iter().find(|&t| t != i && BELT_TYPES.contains(&s.ents[t].kind.as_str()));
            if let Some(t) = to {
                if takes(s, t, d) {
                    out.get_mut(&i).unwrap().outputs.push(t);
                    out.get_mut(&t).unwrap().inputs.push(i);
                }
            }
        }
    }
    // Underground pairs: an entrance and the first exit of its name facing the same way within its reach (an
    // entrance or exit of the same name met first on the way ends the search).
    for &i in &belts {
        let e = &s.ents[i];
        if e.kind != "underground-belt" || e.io.as_deref() != Some("input") {
            continue;
        }
        let reach = protos.entities.get(&e.name).map(|p| p.max_underground_distance).unwrap_or(4);
        let v = dir_vec(e.dir);
        for n in 1..=reach {
            let p = (e.pos.0 + v.0 * n as f64, e.pos.1 + v.1 * n as f64);
            let hit =
                s.around(p).into_iter().find(|&t| s.ents[t].name == e.name && s.ents[t].kind == "underground-belt");
            if let Some(t) = hit {
                let o = &s.ents[t];
                if o.dir == e.dir && o.io.as_deref() == Some("output") {
                    out.get_mut(&i).unwrap().ug_pair = Some(t);
                    out.get_mut(&t).unwrap().ug_pair = Some(i);
                    break;
                }
                if (o.dir + 8) % 16 == e.dir || o.dir == e.dir {
                    break;
                }
            }
        }
    }
    // Lanes.
    for &i in &belts {
        let e = &s.ents[i];
        let lanes = match e.kind.as_str() {
            "transport-belt" => {
                let ins = &out[&i].inputs;
                let from_behind = ins.iter().any(|&f| s.ents[f].dir == e.dir);
                let sides: Vec<usize> = ins.iter().copied().filter(|&f| s.ents[f].dir != e.dir).collect();
                if !from_behind && sides.len() == 1 {
                    // (fed from one side only: a curve; turning right when its feeder moves a quarter turn left of it)
                    let fd = s.ents[sides[0]].dir;
                    if (fd + 4) % 16 == e.dir {
                        vec![CURVE_OUTER, CURVE_INNER]
                    } else {
                        vec![CURVE_INNER, CURVE_OUTER]
                    }
                } else {
                    vec![1.0, 1.0]
                }
            }
            "underground-belt" => {
                let tunnel = match (e.io.as_deref(), out[&i].ug_pair) {
                    (Some("input"), Some(t)) => {
                        let o = &s.ents[t];
                        (o.pos.0 - e.pos.0).abs() + (o.pos.1 - e.pos.1).abs()
                    }
                    _ => 1.0,
                };
                vec![0.5, 0.5, tunnel, tunnel]
            }
            "splitter" => vec![SPLITTER_IN, SPLITTER_IN, SPLITTER_IN, SPLITTER_IN, 0.5, 0.5, 0.5, 0.5],
            _ => vec![0.5, 0.5],
        };
        out.get_mut(&i).unwrap().lanes = lanes;
    }
    out
}
