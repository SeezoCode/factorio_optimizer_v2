//! Direct-insertion clusters (port of src/main/kotlin/place/Clusters.kt): groups of machines players build, placed
//! and moved whole by the annealer.

use crate::geom::Rect;
use crate::plan::{MachineInstance, ProductionPlan, Role};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::HashMap;

/// A direct-insertion cluster: machines at fixed offsets from the cluster's top-left (machines facing north), one tile
/// apart where an inserter hands items straight from a producer to a consumer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Cluster {
    pub members: Vec<usize>,
    pub dx: Vec<i32>,
    pub dy: Vec<i32>,
    pub kind: String,
}

/// No fluids and square: orientation and fit are fixed.
fn plain(m: &MachineInstance) -> bool {
    m.fluid_demand.is_empty() && m.fluid_in.is_empty() && m.fluid_out.is_empty() && m.w == m.h
}

/// What [m] makes of [item] at full speed (machine counts are rounded up: a machine whose output is taken runs
/// faster).
fn output(m: &MachineInstance, item: &str) -> f64 {
    m.products.get(item).copied().unwrap_or(0.0) * if m.crafts > 1e-12 { 1.0f64.max(m.max_crafts / m.crafts) } else { 1.0 }
}

fn demand(m: &MachineInstance, item: &str) -> f64 {
    m.demand.get(item).copied().unwrap_or(0.0)
}

/// Clusters players build, from the plan: a consumer of one item made inside the block sits on either side of its
/// producer (`sandwich`: consumer, producer, consumer in a row); a consumer of two such items sits beside both
/// producers stacked one over the other (`stack`: one consumer left, one right, each touching both producers). A
/// producer joins only when it makes all its consumers there need at full speed; machines with fluids, or of
/// different sizes, are left out. A consumer that needs two producers' output sits between them (`duo`: cable,
/// circuit, cable). Consumers of items from the bottom of the chain go first. With [cells], clusters then pair up
/// into cells around a row of machines further up ([cells]); [long_handed] puts that row three tiles away.
pub fn di_clusters(plan: &ProductionPlan, long_handed: bool, cells: bool, duos_only: bool) -> Vec<Cluster> {
    let ms = &plan.machines;
    let mut producers_of: HashMap<&str, Vec<usize>> = HashMap::new();
    for t in &plan.terminals {
        if t.role == Role::Producer && !t.fluid {
            if let Some(m) = t.machine {
                producers_of.entry(t.item.as_str()).or_default().push(m as usize);
            }
        }
    }
    let empty: Vec<usize> = vec![];
    let prods = |item: &str| producers_of.get(item).unwrap_or(&empty);
    let mut used = vec![false; ms.len()];
    let free = |used: &[bool], item: &str, size: i32| {
        prods(item).iter().copied().find(|&p| !used[p] && plain(&ms[p]) && ms[p].w == size)
    };
    // Consumers of the same recipe as [c], free and fitting, to pair with it.
    let mates = |used: &[bool], c: usize| -> Vec<usize> {
        (0..ms.len()).filter(|&m| m != c && !used[m] && ms[m].recipe == ms[c].recipe && plain(&ms[m])).collect()
    };
    let internal = |item: &str| !prods(item).is_empty();
    // Made by machines fed only from outside the block (gears, pipes, cable): the bottom of the chain.
    let leaf = |item: &str| prods(item).iter().all(|&p| !ms[p].demand.keys().any(|i| internal(i)));
    // Bottom up: consumers of leaf items first, so the many small, fast intermediates go machine to machine and the
    // products further up (which need belts to their own consumers anyway) are not taken as producers early.
    let mut consumers: Vec<(usize, Vec<&str>)> = (0..ms.len())
        .filter(|&c| plain(&ms[c]))
        .map(|c| {
            let mut items: Vec<&str> =
                ms[c].demand.keys().map(|i| i.as_str()).filter(|i| prods(i).iter().any(|&p| p != c)).collect();
            items.sort_by_key(|i| Reverse(leaf(i)));
            (c, items)
        })
        .filter(|(_, items)| !items.is_empty())
        .collect();
    consumers.sort_by_key(|(_, items)| (Reverse(items.iter().filter(|i| leaf(i)).count()), Reverse(items.len())));
    let mut out: Vec<Cluster> = vec![];
    for (c, items) in &consumers {
        let c = *c;
        if used[c] {
            continue;
        }
        let s = ms[c].w;
        if items.len() >= 2 {
            if duos_only {
                continue;
            }
            // Stack: producers of the first two items one over the other, consumers left and right, overlapping both.
            let (a, b) = (items[0], items[1]);
            let Some(pa) = free(&used, a, s) else { continue };
            used[pa] = true;
            let Some(pb) = free(&used, b, s) else {
                used[pa] = false;
                continue;
            };
            used[pb] = true;
            let need = |m: usize| (demand(&ms[m], a), demand(&ms[m], b));
            if output(&ms[pa], a) + 1e-9 < need(c).0 || output(&ms[pb], b) + 1e-9 < need(c).1 {
                used[pa] = false;
                used[pb] = false;
                continue;
            }
            used[c] = true;
            let c2 = mates(&used, c).into_iter().find(|&m| {
                let ((da, db), (ca, cb)) = (need(m), need(c));
                output(&ms[pa], a) + 1e-9 >= ca + da && output(&ms[pb], b) + 1e-9 >= cb + db
            });
            let px = s + 1;
            let mut members = vec![c, pa, pb];
            let mut dx = vec![0, px, px];
            let mut dy = vec![s - 1, 0, s + 1];
            if let Some(c2) = c2 {
                members.push(c2);
                dx.push(px + s + 1);
                dy.push(s - 1);
                used[c2] = true;
            }
            out.push(Cluster { members, dx, dy, kind: "stack".into() });
        } else {
            // Sandwich: the producer between two consumers of its item.
            let item = items[0];
            let Some(p) = free(&used, item, s) else { continue };
            if output(&ms[p], item) + 1e-9 < demand(&ms[c], item) {
                // Duo: a consumer that needs two producers sits between them (cable, circuit, cable).
                used[p] = true;
                let p2 = free(&used, item, s);
                match p2 {
                    Some(p2) if output(&ms[p], item) + output(&ms[p2], item) + 1e-9 >= demand(&ms[c], item) => {
                        used[p2] = true;
                        used[c] = true;
                        out.push(Cluster {
                            members: vec![p, c, p2],
                            dx: vec![0, s + 1, 2 * (s + 1)],
                            dy: vec![0; 3],
                            kind: "duo".into(),
                        });
                    }
                    _ => used[p] = false,
                }
                continue;
            }
            if duos_only {
                continue;
            }
            used[p] = true;
            used[c] = true;
            let c2 = mates(&used, c)
                .into_iter()
                .find(|&m| output(&ms[p], item) + 1e-9 >= demand(&ms[c], item) + demand(&ms[m], item));
            let mut members = vec![c, p];
            let mut dx = vec![0, s + 1];
            if let Some(c2) = c2 {
                used[c2] = true;
                members.push(c2);
                dx.push(2 * (s + 1));
            }
            let n = members.len();
            out.push(Cluster { members, dx, dy: vec![0; n], kind: "sandwich".into() });
        }
    }
    if cells && !duos_only {
        make_cells(plan, out, &mut used, if long_handed { 3 } else { 1 })
    } else {
        out
    }
}

/// Cells, a level up: two machines of a recipe further up the chain between two clusters whose outer machines make
/// two of its ingredients, each right below an outer machine of the upper cluster and right above one of the lower
/// (chemical science between the engine and the advanced circuit clusters: engines from above, circuits from below,
/// only sulfur and the packs on belts). Both cluster shapes keep their outer machines at the same two columns, so any
/// two line up. An outer machine must make all the machine beside it needs; members must not overlap. With
/// long-handed inserters the row stands three tiles from each cluster ([gap]): a long inserter hands items across,
/// and the two tiles beside it carry belts through the cell to the machines inside it. Half cells take one row
/// machine between two clusters with one consumer each (what is left over).
fn make_cells(plan: &ProductionPlan, clusters: Vec<Cluster>, used: &mut [bool], gap: i32) -> Vec<Cluster> {
    let ms = &plan.machines;
    let mut pool = clusters;
    let mut out: Vec<Cluster> = vec![];
    // The outer machines of a cluster, where a row machine can stand below or above: both ends of a cluster with a
    // consumer on each side (same recipe, same row), or the one consumer of a cluster that has only one.
    let slots = |c: &Cluster| -> Option<Vec<usize>> {
        if !(c.kind == "stack" || c.kind == "sandwich") || c.members.len() < 2 {
            return None;
        }
        let (a, b) = (0, c.members.len() - 1);
        if c.members.len() >= 3 && ms[c.members[a]].recipe == ms[c.members[b]].recipe && c.dy[a] == c.dy[b] && c.dx[b] != 0 {
            return Some(vec![a, b]);
        }
        if c.dx[a] == 0 {
            Some(vec![a])
        } else {
            None
        }
    };
    let mut changed = true;
    while changed {
        changed = false;
        let mut tops: indexmap::IndexMap<&str, Vec<usize>> = indexmap::IndexMap::new();
        for m in 0..ms.len() {
            if !used[m] && plain(&ms[m]) {
                tops.entry(ms[m].recipe.as_str()).or_default().push(m);
            }
        }
        // Full cells (two row machines) first, then half cells for what is left.
        'search: for want in [2usize, 1] {
            for row in tops.values() {
                if row.iter().filter(|&&m| !used[m]).count() < want {
                    continue;
                }
                let s = ms[row[0]].w;
                for ia in 0..pool.len() {
                    for ib in 0..pool.len() {
                        if ia == ib {
                            continue;
                        }
                        let (a, b) = (&pool[ia], &pool[ib]);
                        let Some(sa) = slots(a).filter(|v| v.len() == want) else { continue };
                        let Some(sb) = slots(b).filter(|v| v.len() == want) else { continue };
                        if (0..sa.len()).any(|k| a.dx[sa[k]] != b.dx[sb[k]])
                            || sa.iter().any(|&k| ms[a.members[k]].w != s)
                            || sb.iter().any(|&k| ms[b.members[k]].w != s)
                        {
                            continue;
                        }
                        let item_a = ms[a.members[sa[0]]].product.as_str();
                        let item_b = ms[b.members[sb[0]]].product.as_str();
                        if item_a == item_b {
                            continue;
                        }
                        let r: Vec<usize> = row.iter().copied().filter(|&m| !used[m]).take(want).collect();
                        // Each outer machine feeds the row machine beside it on its own.
                        if r.iter().any(|&m| demand(&ms[m], item_a) <= 0.0 || demand(&ms[m], item_b) <= 0.0) {
                            continue;
                        }
                        if sa.iter().any(|&k| output(&ms[a.members[k]], item_a) + 1e-9 < ms[r[0]].demand[item_a]) {
                            continue;
                        }
                        if sb.iter().any(|&k| output(&ms[b.members[k]], item_b) + 1e-9 < ms[r[0]].demand[item_b]) {
                            continue;
                        }
                        // Upper cluster as it is; the row [gap] tiles below its outer machines; the lower cluster
                        // [gap] below the row.
                        let row_y = a.dy[sa[0]] + s + gap;
                        let b_y = row_y + s + gap - b.dy[sb[0]];
                        let (mut members, mut dx, mut dy) = (vec![], vec![], vec![]);
                        for k in 0..a.members.len() {
                            members.push(a.members[k]);
                            dx.push(a.dx[k]);
                            dy.push(a.dy[k]);
                        }
                        for (k, &slot) in sa.iter().enumerate() {
                            members.push(r[k]);
                            dx.push(a.dx[slot]);
                            dy.push(row_y);
                        }
                        for k in 0..b.members.len() {
                            members.push(b.members[k]);
                            dx.push(b.dx[k]);
                            dy.push(b_y + b.dy[k]);
                        }
                        let y0 = *dy.iter().min().unwrap();
                        let rects: Vec<Rect> = (0..members.len())
                            .map(|k| Rect::new(dx[k], dy[k] - y0, ms[members[k]].w, ms[members[k]].h))
                            .collect();
                        if (0..rects.len()).any(|i| (i + 1..rects.len()).any(|j| rects[i].overlaps(&rects[j]))) {
                            continue;
                        }
                        let kind = if want == 2 { "cell" } else { "half cell" };
                        pool.remove(ia.max(ib));
                        pool.remove(ia.min(ib));
                        for &m in &r {
                            used[m] = true;
                        }
                        out.push(Cluster { members, dx, dy: dy.iter().map(|y| y - y0).collect(), kind: kind.into() });
                        changed = true;
                        break 'search;
                    }
                }
            }
        }
    }
    out.extend(pool);
    out
}
