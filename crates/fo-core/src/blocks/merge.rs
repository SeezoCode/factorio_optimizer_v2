//! Port of mergeBlocks, neighbourPairs and FpState.without (src/main/kotlin/blocks/Factory.kt): two neighbouring
//! blocks made one, for the merge phase.

use crate::blocks::floorplan::FpState;
use crate::blocks::split::{BlockGeometry, Link, Split};
use crate::geom::Rect;
use indexmap::IndexMap;
use std::collections::HashMap;

/// [s] with block [gone] removed (indices above it, reserved areas included, move down; shapes back to the first).
pub fn state_without(s: &FpState, gone: usize) -> FpState {
    let fix = |a: &[usize]| a.iter().filter(|&&i| i != gone).map(|&i| if i > gone { i - 1 } else { i }).collect();
    FpState { plus: fix(&s.plus), minus: fix(&s.minus), shape: vec![0; s.shape.len().saturating_sub(1)] }
}

/// Pairs of blocks whose boxes face each other across at most [gap] tiles along a good share of a side.
pub fn neighbour_pairs(boxes: &[Rect], gap: i32) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for a in 0..boxes.len() {
        for b in a + 1..boxes.len() {
            let (p, q) = (&boxes[a], &boxes[b]);
            let ox = p.x2().min(q.x2()) - p.x.max(q.x) + 1;
            let oy = p.y2().min(q.y2()) - p.y.max(q.y) + 1;
            let gx = (q.x - p.x2() - 1).max(p.x - q.x2() - 1);
            let gy = (q.y - p.y2() - 1).max(p.y - q.y2() - 1);
            if ((0..=gap).contains(&gx) && oy >= p.h.min(q.h) / 3) || ((0..=gap).contains(&gy) && ox >= p.w.min(q.w) / 3) {
                out.push((a, b));
            }
        }
    }
    out
}

/// [split] with blocks [a] and [b] made one block in the lower index's place: links between them disappear (their
/// items now flow inside the block), the merged block's other links keep their sides, and its links into one fluid's
/// pipe tree become one (a block has one port per fluid).
pub fn merge_blocks(split: &Split, a: usize, b: usize) -> Split {
    let keep = a.min(b) as i32;
    let gone = a.max(b) as i32;
    let idx = |i: i32| {
        if i < 0 {
            i
        } else if i == gone {
            keep
        } else if i > gone {
            i - 1
        } else {
            i
        }
    };
    let blocks: Vec<Vec<usize>> = (0..split.blocks.len())
        .filter(|&i| i as i32 != gone)
        .map(|i| {
            if i as i32 == keep {
                let mut m: Vec<usize> = split.blocks[a].iter().chain(split.blocks[b].iter()).copied().collect();
                m.sort();
                m
            } else {
                split.blocks[i].clone()
            }
        })
        .collect();
    let remapped: Vec<Link> = split
        .links
        .iter()
        .map(|l| Link { from: idx(l.from), to: idx(l.to), ..l.clone() })
        .filter(|l| !(l.inner() && l.from == l.to))
        .collect();
    // One port per fluid on the merged block: its tree links and straight-out links of a fluid, netted.
    let (fluid_mine, rest): (Vec<Link>, Vec<Link>) =
        remapped.into_iter().partition(|l| l.fluid && (l.from == keep || l.to == keep));
    let mut links = rest;
    let mut groups: IndexMap<(String, bool), Vec<Link>> = IndexMap::new();
    for l in fluid_mine {
        groups.entry((l.item.clone(), l.through_corridor())).or_default().push(l);
    }
    for (_, ls) in groups {
        let net = ls.iter().fold(0.0, |s, l| s + if l.from == keep { l.rate } else { -l.rate });
        if net.abs() < 1e-9 {
            continue;
        }
        let l0 = &ls[0];
        let other = if l0.from == keep { l0.to } else { l0.from };
        let side = l0.side(keep);
        links.push(if net > 0.0 {
            Link { rate: net, from: keep, to: other, from_side: side, to_side: None, ..l0.clone() }
        } else {
            Link { rate: -net, from: other, to: keep, to_side: side, from_side: None, ..l0.clone() }
        });
    }
    let g = &split.geometry;
    let boxes = &g.boxes;
    let union = Rect::new(
        boxes[a].x.min(boxes[b].x),
        boxes[a].y.min(boxes[b].y),
        boxes[a].x2().max(boxes[b].x2()) - boxes[a].x.min(boxes[b].x) + 1,
        boxes[a].y2().max(boxes[b].y2()) - boxes[a].y.min(boxes[b].y) + 1,
    );
    let keep_u = keep as usize;
    let gone_u = gone as usize;
    let geometry = BlockGeometry {
        boxes: (0..boxes.len()).filter(|&i| i != gone_u).map(|i| if i == keep_u { union } else { boxes[i] }).collect(),
        w: g.w,
        h: g.h,
        touches: (0..g.touches.len())
            .filter(|&i| i != gone_u)
            .map(|i| if i == keep_u { g.touches[a].union(g.touches[b]) } else { g.touches[i] })
            .collect(),
        state: None,
    };
    // Links are renumbered; lane pairs follow (a pair broken by the merge is dropped).
    let new_id: HashMap<usize, usize> = links.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
    let renumbered: Vec<Link> = links
        .iter()
        .enumerate()
        .map(|(i, l)| Link { id: i, pair: l.pair.and_then(|p| new_id.get(&p).copied()), ..l.clone() })
        .collect();
    let fixed: Vec<Link> = renumbered
        .iter()
        .map(|l| match l.pair {
            Some(p) if renumbered[p].pair != Some(l.id) => Link { pair: None, ..l.clone() },
            _ => l.clone(),
        })
        .collect();
    Split {
        blocks,
        links: fixed,
        warnings: split.warnings.clone(),
        geometry,
        plan: split.plan.clone(),
        partition: split.partition.clone(),
        ports: split.ports,
    }
}
