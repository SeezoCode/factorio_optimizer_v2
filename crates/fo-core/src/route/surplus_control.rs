//! Port of src/main/kotlin/route/SurplusControl.kt: crackers work only on what other machines leave of their oil (a
//! red wire from a pipe of that oil, read against a fill level).

use crate::config::RunConfiguration;
use crate::data::game_constants as gc;
use crate::geom::{CircuitCondition, Kind, PlacedEntity, Rect, Tile};
use crate::plan::ProductionPlan;
use crate::util::jmath::hypot;
use crate::util::ksum;
use indexmap::IndexSet;
use std::collections::HashSet;

/// Entities with conditions set, the red wires between them, and what could not be done.
#[derive(Clone, Debug, PartialEq)]
pub struct SurplusControl {
    pub entities: Vec<PlacedEntity>,
    pub circuit_wires: Vec<(usize, usize, i32)>,
    pub notes: Vec<String>,
}

fn centre(e: &PlacedEntity) -> (f64, f64) {
    (e.x as f64 + e.w as f64 / 2.0, e.y as f64 + e.h as f64 / 2.0)
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    hypot(a.0 - b.0, a.1 - b.1)
}

/// The crackers a tree from a pipe reaches, and its edges (0 the pipe, 1.. the crackers in order).
type Tree = (Vec<usize>, Vec<(usize, usize)>);

/// Shortest tree from the pipe at [from] over [crackers], each edge within reach: the crackers it reaches and its
/// edges.
fn tree(ents: &[PlacedEntity], from: (f64, f64), crackers: &[usize]) -> Tree {
    let reach = gc::CIRCUIT_WIRE_REACH;
    let pts: Vec<(f64, f64)> = std::iter::once(from).chain(crackers.iter().map(|&i| centre(&ents[i]))).collect();
    let mut in_tree = vec![false; pts.len()];
    in_tree[0] = true;
    let mut edges: Vec<(usize, usize)> = Vec::new();
    loop {
        let mut best: Option<(usize, usize, f64)> = None;
        for a in 0..pts.len() {
            if !in_tree[a] {
                continue;
            }
            for b in 0..pts.len() {
                if in_tree[b] {
                    continue;
                }
                let d = dist(pts[a], pts[b]);
                if d <= reach + 1e-9 && best.is_none_or(|x| d < x.2) {
                    best = Some((a, b, d));
                }
            }
        }
        let Some((a, b, _)) = best else { break };
        in_tree[b] = true;
        edges.push((a, b));
    }
    let reached = crackers.iter().enumerate().filter(|&(i, _)| in_tree[i + 1]).map(|(_, &c)| c).collect();
    (reached, edges)
}

/// Cracking only what is left over. A chemical plant cracking heavy (light) oil works whenever it has oil and room
/// for its product, and machine counts are rounded up, so crackers run faster than the plan needs: they take oil the
/// lubricant (or whatever else uses it) needs, petroleum gas fills up, and the refineries stop. So each group of
/// crackers ([crate::config::FluidConfig::surplus_only]: recipe -> the fluid it cracks) whose fluid other machines
/// also use (or that leaves the layout) gets a red wire from one pipe of that fluid to every cracker, which works only
/// while the pipe is more than [crate::config::FluidConfig::surplus_level] full: what the other machines do not take.
/// A wired pipe reads its own share of the fluid, which follows the fill level of its whole pipe network (measured in
/// game: 50 in a line of 10 pipes or of 40 half full), so the threshold does not depend on how long the pipes are, and
/// nothing has to be built (a storage tank, which reads the same, needs a free 3 x 3 spot a packed block may not
/// have).
///
/// [groups] are areas whose crackers share one network of each fluid (blocks of a factory; the whole box for one
/// block). The pipe is one of the fluid's pipes (or pipe-to-ground ends) in the area, else in the corridors around it
/// within wire reach, as near the crackers as wire reach needs; wires run from it from cracker to cracker along a
/// shortest tree, each within reach. Crackers no pipe can reach keep working unconditionally (reported in the notes).
/// ([_w] and [_h] are unused, as in the Kotlin version.)
pub fn add_surplus_control(
    entities: &[PlacedEntity],
    plan: &ProductionPlan,
    config: &RunConfiguration,
    _w: i32,
    _h: i32,
    groups: &[Rect],
) -> SurplusControl {
    let control = &config.fluids.surplus_only;
    if control.is_empty() || config.fluids.mode != "pipes" {
        return SurplusControl { entities: entities.to_vec(), circuit_wires: Vec::new(), notes: Vec::new() };
    }
    let controls = |recipe: Option<&str>, f: &str| recipe.and_then(|r| control.get(r)).is_some_and(|c| c == f);
    // Fluids worth controlling: used by something other than its crackers, or leaving the layout.
    let fluids: Vec<&String> = control
        .values()
        .collect::<IndexSet<&String>>()
        .into_iter()
        .filter(|&f| {
            plan.machines
                .iter()
                .any(|m| m.fluid_demand.get(f).copied().unwrap_or(0.0) > 1e-9 && !controls(Some(&m.recipe), f))
                || plan.outputs.get(f).copied().unwrap_or(0.0) > 1e-9
        })
        .collect();
    if fluids.is_empty() {
        return SurplusControl { entities: entities.to_vec(), circuit_wires: Vec::new(), notes: Vec::new() };
    }
    let mut ents: Vec<PlacedEntity> = entities.to_vec();
    let mut wires: Vec<(usize, usize, i32)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let level = (gc::PIPE_CAPACITY * config.fluids.surplus_level) as i32;
    let reach = gc::CIRCUIT_WIRE_REACH;

    for f in fluids {
        for area in groups {
            let grown = Rect::new(area.x - 2, area.y - 2, area.w + 4, area.h + 4);
            let mut left: Vec<usize> = (0..ents.len())
                .filter(|&i| {
                    let e = &ents[i];
                    e.kind == Kind::Machine
                        && e.circuit.is_none()
                        && controls(e.recipe.as_deref(), f)
                        && area.contains(Tile::new(e.x + e.w / 2, e.y + e.h / 2))
                })
                .collect();
            if left.is_empty() {
                continue;
            }
            let pipes_in = |ents: &[PlacedEntity], r: Rect| -> Vec<usize> {
                (0..ents.len())
                    .filter(|&i| {
                        let e = &ents[i];
                        (e.kind == Kind::Pipe || e.kind == Kind::PipeUg)
                            && e.fluid.as_deref() == Some(f.as_str())
                            && r.contains(e.tile())
                    })
                    .collect()
            };
            let near = pipes_in(&ents, grown);
            // The corridors around the area, within wire reach. (Lazy in the Kotlin version, and always needed: the
            // loop below runs at least once. Pipes do not move, so it is the same either way.)
            let r = reach as i32 + 3;
            let near_set: HashSet<usize> = near.iter().copied().collect();
            let far: Vec<usize> = pipes_in(&ents, Rect::new(area.x - r, area.y - r, area.w + 2 * r, area.h + 2 * r))
                .into_iter()
                .filter(|p| !near_set.contains(p))
                .collect();
            // (Kotlin's `tries++ < 4`: at most four rounds.)
            let mut tries = 0;
            while !left.is_empty() && {
                let t = tries;
                tries += 1;
                t < 4
            } {
                // The pipe reaching the most crackers, then nearest to them.
                let mut best: Option<(usize, Tree)> = None;
                let mut best_score = f64::MAX;
                let cx = ksum(left.iter().map(|&i| centre(&ents[i]).0)) / left.len() as f64;
                let cy = ksum(left.iter().map(|&i| centre(&ents[i]).1)) / left.len() as f64;
                for cands in [&near, &far] {
                    if best.is_some() {
                        break;
                    }
                    for &p in cands {
                        let pc = centre(&ents[p]);
                        let t = tree(&ents, pc, &left);
                        if t.0.is_empty() {
                            continue;
                        }
                        let score = -1000.0 * t.0.len() as f64 + dist(pc, (cx, cy));
                        if score < best_score {
                            best_score = score;
                            best = Some((p, t));
                        }
                    }
                }
                let Some((pipe, (reached, edges))) = best else { break };
                for &i in &reached {
                    ents[i].circuit = Some(CircuitCondition::new(f.as_str(), ">", level, true));
                }
                let node: Vec<usize> = std::iter::once(pipe).chain(left.iter().copied()).collect();
                for (a, b) in edges {
                    wires.push((node[a], node[b], gc::WIRE_RED));
                }
                let reached: HashSet<usize> = reached.into_iter().collect();
                left.retain(|i| !reached.contains(i));
            }
            if !left.is_empty() {
                notes.push(format!(
                    "{} {}-cracking machine(s) near ({},{}) have no {} pipe in wire reach and crack unconditionally",
                    left.len(),
                    f,
                    area.x,
                    area.y,
                    f
                ));
            }
        }
    }
    SurplusControl { entities: ents, circuit_wires: wires, notes }
}
