//! A factory's corridors routed on several threads (docs/STITCH_REWRITE.md, step 3). Port of ParallelRoute.kt.
//!
//! The belt links are split into up to `threads` groups by where their global routes run (the factory halved along its
//! longer side until there are enough), and each group is routed on its own thread as if the others were not there:
//! they keep to their own corridors, so most never meet. Then the belts of different groups that do meet (on one tile,
//! one pointing into the other, an underground between another's pair on its axis), the links that did not route, and
//! every pipe are routed together around the belts that stay as they were. Routing everything in one go took 10 to 18
//! minutes on Py production science, on one core. Without global routes, or with few belt links, it is one go.

use crate::geom::{Dir, Kind, PlacedEntity, Tile};
use crate::plan::ProductionPlan;
use crate::route::{route, RouteProblem, RouteResult, RouteStats};
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

/// Fewer belt links than this are routed in one go: groups would only add a second pass.
pub const PARALLEL_MIN_LINKS: usize = 24;

/// Each routing thread's stack: the router's searches go deep on a factory's corridors.
const STACK: usize = 256 << 20;

/// When a routing stops: at [hard], negotiating at [negotiation], and once past [soft] when it no longer converges.
#[derive(Clone, Copy)]
struct Deadlines {
    hard: Instant,
    soft: Instant,
    negotiation: Instant,
}

impl Deadlines {
    /// From [now] with [span] to go: all of it, a third of it, two thirds of it.
    fn over(now: Instant, span: Duration) -> Deadlines {
        Deadlines { hard: now + span, soft: now + span / 3, negotiation: now + span * 2 / 3 }
    }
}

/// [problem]'s corridors routed in groups on up to [threads] threads (see the module comment). [say] gets one line
/// on how it went.
pub fn route_corridors(problem: &RouteProblem, threads: usize, say: &dyn Fn(&str)) -> RouteResult {
    let plan = problem.plan;
    let fluid_of: HashMap<i32, bool> = plan.nets.iter().map(|n| (n.id, n.fluid)).collect();
    let fluid = |id: &i32| fluid_of.get(id).copied().unwrap_or(false);
    let belts: Vec<i32> = plan
        .nets
        .iter()
        .filter(|n| !n.fluid && problem.net_guides.get(&n.id).is_some_and(|g| !g.is_empty()))
        .map(|n| n.id)
        .collect();
    if threads < 2 || belts.len() < PARALLEL_MIN_LINKS {
        return route(problem);
    }
    let t0 = Instant::now();
    let groups = split_by_guides(&belts, &problem.net_guides, threads);
    let group_of: HashSet<i32> = groups.iter().flatten().copied().collect();
    // Each net's fixed port tiles and the tile straight out from each (its way in): a group keeps off the other nets'
    // (pipes' among them, routed only later), or a kept belt may wall a port in.
    let port_tiles: HashMap<i32, Vec<Tile>> = plan
        .nets
        .iter()
        .map(|n| {
            let mut ts = Vec::new();
            for &t in &n.terminals {
                let Some(port) = plan.terminals.get(t as usize).and_then(|t| t.port) else { continue };
                let Some(p) = plan.ports.get(port as usize) else { continue };
                for s in &p.specs {
                    let (Some(x), Some(y)) = (s.x, s.y) else { continue };
                    ts.push(Tile::new(x, y));
                    if let Some(d) = s.dir.as_deref().and_then(Dir::try_from_name) {
                        ts.push(Tile::new(x - d.dx(), y - d.dy()));
                    }
                }
            }
            (n.id, ts)
        })
        .collect();
    let ports_of = |id: &i32| port_tiles.get(id).map(|v| v.as_slice()).unwrap_or(&[]);
    // The groups get a third of the time left: what they leave clashing is routed again afterwards anyway.
    let cap = t0 + Duration::from_secs(6 * 3600);
    let limit = problem.deadline.map_or(cap, |d| d.min(cap));
    let budget = Deadlines::over(t0, limit.saturating_duration_since(t0) / 3);

    let group_plans: Vec<ProductionPlan> = groups.iter().map(|ids| sub_plan(plan, ids)).collect();
    let group_problems: Vec<RouteProblem> = groups
        .iter()
        .zip(&group_plans)
        .map(|(ids, sp)| {
            let mine: HashSet<i32> = ids.iter().copied().collect();
            let mut obstacles = problem.obstacles.clone();
            for n in plan.nets.iter().filter(|n| !mine.contains(&n.id)) {
                obstacles.extend_from_slice(ports_of(&n.id));
            }
            sub_problem(
                problem,
                sp,
                ids,
                obstacles,
                problem.no_belt_tunnel.clone(),
                problem.no_belt_ug_ends.clone(),
                budget,
                problem.warm_history.clone(),
            )
        })
        .collect();
    let mut all: Vec<RouteResult> = std::thread::scope(|s| {
        let handles: Vec<_> = group_problems
            .iter()
            .map(|p| {
                std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn_scoped(s, move || route(p))
                    .expect("a routing thread")
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).collect()
    });
    drop(group_problems);
    let parts = all.len();

    // Each net's entities, by its id in the whole problem (in id order: which entity a tile shows first in [clashes]
    // follows it).
    let mut ents: BTreeMap<i32, Vec<PlacedEntity>> = BTreeMap::new();
    let mut failed: HashSet<i32> = HashSet::new();
    for (ids, r) in groups.iter().zip(&all) {
        for (n, es) in group_by_net(&r.entities) {
            if let Some(&id) = n.and_then(|n| ids.get(n as usize)) {
                ents.insert(id, es.into_iter().map(|mut e| {
                    e.net = Some(id);
                    e
                }).collect());
            }
        }
        failed.extend(r.failed_nets.iter().filter_map(|&n| ids.get(n as usize)));
    }
    let unfailed: Vec<PlacedEntity> =
        ents.iter().filter(|(k, _)| !failed.contains(k)).flat_map(|(_, v)| v.iter().cloned()).collect();
    let clash = clashes(&unfailed, None).0;
    let mut again: BTreeSet<i32> = plan
        .nets
        .iter()
        .map(|n| n.id)
        .filter(|id| !group_of.contains(id) || failed.contains(id) || clash.contains(id))
        .collect();
    let mut kept: Vec<i32> = belts.iter().copied().filter(|id| !again.contains(id)).collect();
    let kept_at_first = kept.len();
    // Where the groups found congestion, the second pass knows from the start (their histories added up).
    let hs: Vec<&Vec<f32>> = all.iter().map(|r| &r.raw_history).filter(|h| !h.is_empty()).collect();
    let mut warm: Option<Vec<f32>> = if !hs.is_empty() && hs.iter().all(|h| h.len() == hs[0].len()) {
        Some((0..hs[0].len()).map(|i| hs.iter().fold(0.0f64, |a, h| a + h[i] as f64) as f32).collect())
    } else {
        problem.warm_history.clone()
    };
    // Each port's source or output as last routed: the index of its routing in [all].
    let mut src_by_port: HashMap<i32, usize> = HashMap::new();
    for (i, r) in all.iter().enumerate() {
        for p in r.sources.iter().map(|s| s.port).chain(r.outputs.iter().map(|o| o.port)) {
            src_by_port.insert(p, i);
        }
    }
    let mut last: Option<usize> = None;
    let mut again_ids: Vec<i32> = Vec::new();
    let mut last_ents: Vec<PlacedEntity> = Vec::new();
    let mut kept_ents: Vec<PlacedEntity> = Vec::new();
    let mut still: BTreeSet<i32> = BTreeSet::new();
    let mut still_tiles: Vec<Tile> = Vec::new();
    let mut why: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    // Up to three passes: the clashing links routed again around the kept belts; where some still fail, the kept belts
    // near the trouble are freed and routed again with them.
    for round in 0..3u32 {
        again_ids = again.iter().copied().collect();
        kept_ents = kept.iter().flat_map(|id| ents.get(id).into_iter().flatten().cloned()).collect();
        if again_ids.is_empty() {
            last = None;
            last_ents = Vec::new();
            break;
        }
        // What the kept belts take and point into; no underground passes under their undergrounds' ends, and none
        // comes up between a pair of theirs (it would pair with them; pipes-to-ground are another kind).
        let kept_tiles: IndexSet<Tile> = kept_ents.iter().flat_map(|e| e.rect().tiles()).collect();
        let pointed: IndexSet<Tile> = kept_ents.iter().flat_map(fed_from).collect();
        let spans: IndexSet<Tile> = underground_spans(&kept_ents).into_iter().flat_map(|(_, s)| s).collect();
        let ug_ends: IndexSet<Tile> =
            kept_ents.iter().filter(|e| matches!(e.kind, Kind::UgIn | Kind::UgOut)).map(|e| e.tile()).collect();
        let now = Instant::now();
        let share = limit.saturating_duration_since(now) / (3 - round);
        let sp = sub_plan(plan, &again_ids);
        let mut obstacles = problem.obstacles.clone();
        obstacles.extend(kept_tiles.iter().chain(pointed.iter()));
        let mut no_belt_tunnel = problem.no_belt_tunnel.clone();
        no_belt_tunnel.extend(ug_ends.iter());
        let mut no_belt_ug_ends = problem.no_belt_ug_ends.clone();
        no_belt_ug_ends.extend(spans.iter());
        let r = {
            let sub = sub_problem(
                problem,
                &sp,
                &again_ids,
                obstacles,
                no_belt_tunnel,
                no_belt_ug_ends,
                Deadlines::over(now, share),
                warm.clone(),
            );
            on_big_stack(|| route(&sub))
        };
        all.push(r);
        let li = all.len() - 1;
        last = Some(li);
        let l = &all[li];
        for p in l.sources.iter().map(|s| s.port).chain(l.outputs.iter().map(|o| o.port)) {
            src_by_port.insert(p, li);
        }
        last_ents = l
            .entities
            .iter()
            .map(|e| {
                let mut e = e.clone();
                e.net = e.net.and_then(|n| again_ids.get(n as usize).copied());
                e
            })
            .collect();
        why.clear();
        let both: Vec<PlacedEntity> = kept_ents.iter().chain(&last_ents).cloned().collect();
        (still, still_tiles) = clashes(&both, Some(&mut why));
        let mut failed_here: IndexSet<i32> =
            l.failed_nets.iter().filter_map(|&n| again_ids.get(n as usize).copied()).collect();
        failed_here.extend(still.iter().copied());
        let clean_run = l.success && still.is_empty();
        notes.push(format!(
            "pass {}: {} links around {} ({} s): {}",
            round + 1,
            again_ids.len(),
            kept.len(),
            l.millis / 1000,
            if clean_run {
                "all routed".to_string()
            } else {
                format!("{} unrouted, {} conflicts, {} clashing", l.failed_nets.len(), l.conflicts.len(), still.len())
            }
        ));
        if clean_run {
            break;
        }
        if problem.deadline.is_some_and(|d| Instant::now() + Duration::from_secs(60) > d) {
            break;
        }
        // Next pass: what failed or clashed, and the kept belts near it (within 8 tiles of its trouble or its ports).
        let mut trouble: HashSet<Tile> = HashSet::new();
        let centres = l
            .conflicts
            .iter()
            .chain(&still_tiles)
            .copied()
            .chain(failed_here.iter().flat_map(|id| ports_of(id).iter().copied()));
        for c in centres {
            for dy in -8..=8 {
                for dx in -8..=8 {
                    trouble.insert(Tile::new(c.x + dx, c.y + dy));
                }
            }
        }
        let near: IndexSet<i32> = kept
            .iter()
            .copied()
            .filter(|id| ents.get(id).into_iter().flatten().any(|e| e.rect().iter_tiles().any(|t| trouble.contains(&t))))
            .collect();
        // The links this pass routed cleanly stay as routed; the trouble's are routed again.
        for (n, es) in group_by_net(&last_ents) {
            if let Some(n) = n {
                ents.insert(n, es);
            }
        }
        let conflict_nets = clashes(&last_ents, None).0;
        let clean: Vec<i32> = again_ids
            .iter()
            .copied()
            .filter(|id| !failed_here.contains(id) && !conflict_nets.contains(id) && !fluid(id))
            .collect();
        let next_again: BTreeSet<i32> = failed_here
            .iter()
            .copied()
            .chain(conflict_nets.iter().copied())
            .chain(near.iter().copied())
            .chain(again_ids.iter().copied().filter(|id| fluid(id)))
            .collect();
        if near.is_empty() && next_again == again {
            break;
        }
        let mut seen = HashSet::new();
        kept = kept.iter().copied().filter(|id| !near.contains(id)).chain(clean).filter(|id| seen.insert(*id)).collect();
        again = next_again;
        if !all[li].raw_history.is_empty() {
            warm = Some(all[li].raw_history.clone());
        }
    }
    let last_r = last.map(|i| &all[i]);
    let mut failed_all: Vec<i32> = Vec::new();
    {
        let mut seen = HashSet::new();
        let from_last = last_r.into_iter().flat_map(|l| l.failed_nets.iter().filter_map(|&n| again_ids.get(n as usize).copied()));
        for id in from_last.chain(still.iter().copied()) {
            if seen.insert(id) {
                failed_all.push(id);
            }
        }
    }
    let mut conflicts: Vec<Tile> = last_r.map(|l| l.conflicts.clone()).unwrap_or_default();
    conflicts.extend(&still_tiles);
    let ports: IndexSet<i32> = plan
        .nets
        .iter()
        .flat_map(|n| n.terminals.iter().filter_map(|&t| plan.terminals.get(t as usize).and_then(|t| t.port)))
        .collect();
    let mut sources = Vec::new();
    let mut outputs = Vec::new();
    for p in &ports {
        if let Some(&i) = src_by_port.get(p) {
            sources.extend(all[i].sources.iter().filter(|s| s.port == *p).cloned());
            outputs.extend(all[i].outputs.iter().filter(|o| o.port == *p).cloned());
        }
    }
    say(&format!(
        "corridors in {} groups side by side ({} belt links, {} s), {} kept; {}{}; {} s",
        groups.len(),
        groups.iter().map(|g| g.len().to_string()).collect::<Vec<_>>().join("/"),
        all[..parts].iter().map(|r| r.millis).max().unwrap_or(0) / 1000,
        kept_at_first,
        notes.join("; "),
        if still.is_empty() {
            String::new()
        } else {
            format!("; still clashing: {}", why.iter().take(3).cloned().collect::<Vec<_>>().join("; "))
        },
        t0.elapsed().as_millis() / 1000
    ));
    let mut log: Vec<String> = Vec::new();
    for (g, r) in all[..parts].iter().enumerate() {
        let from = r.log.len().saturating_sub(5);
        log.extend(r.log[from..].iter().map(|l| format!("group {}: {}", g + 1, l)));
    }
    if let Some(l) = last_r {
        log.extend(l.log.iter().cloned());
    }
    let mut entities = kept_ents;
    entities.extend(last_ents);
    RouteResult {
        success: last_r.is_none_or(|l| l.success) && still.is_empty(),
        entities,
        iterations: all.iter().map(|r| r.iterations).max().unwrap_or(0),
        overuse: last_r.map_or(0, |l| l.overuse) + still_tiles.len() as i32,
        history: last_r.map(|l| l.history.clone()).unwrap_or_default(),
        raw_history: last_r.map(|l| l.raw_history.clone()).unwrap_or_default(),
        failed_nets: failed_all,
        sources,
        outputs,
        conflicts,
        unreached: last_r.map(|l| l.unreached.clone()).unwrap_or_default(),
        conflict_nets: last_r
            .map(|l| {
                l.conflict_nets
                    .iter()
                    .map(|(t, ns)| (*t, ns.iter().filter_map(|&n| again_ids.get(n as usize).copied()).collect()))
                    .collect()
            })
            .unwrap_or_default(),
        di: Vec::new(),
        stats: RouteStats {
            belts: all.iter().map(|r| r.stats.belts).sum(),
            undergrounds: all.iter().map(|r| r.stats.undergrounds).sum(),
            inserters: all.iter().map(|r| r.stats.inserters).sum(),
        },
        chains: all.iter().map(|r| r.chains).sum(),
        chain_stats: all.iter().flat_map(|r| r.chain_stats.iter().cloned()).collect(),
        millis: t0.elapsed().as_millis() as i64,
        log,
    }
}

/// [f] on a thread with a stack big enough for the router.
fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(s, f)
            .expect("a routing thread")
            .join()
            .unwrap_or_else(|e| std::panic::resume_unwind(e))
    })
}

/// [es] by net, in the order each net first appears.
fn group_by_net(es: &[PlacedEntity]) -> IndexMap<Option<i32>, Vec<PlacedEntity>> {
    let mut m: IndexMap<Option<i32>, Vec<PlacedEntity>> = IndexMap::new();
    for e in es {
        m.entry(e.net).or_default().push(e.clone());
    }
    m
}

/// [ids] in up to [k] groups of about equal size, by the middle of each one's coarse route: the set halved along the
/// longer side of where those middles lie, again and again.
pub fn split_by_guides(ids: &[i32], guides: &HashMap<i32, Vec<Tile>>, k: usize) -> Vec<Vec<i32>> {
    let mid: HashMap<i32, (f64, f64)> = ids
        .iter()
        .map(|&id| {
            let cs = guides.get(&id).map(|v| v.as_slice()).unwrap_or(&[]);
            let m = if cs.is_empty() {
                (0.0, 0.0)
            } else {
                let n = cs.len() as f64;
                (cs.iter().map(|c| c.x).sum::<i32>() as f64 / n, cs.iter().map(|c| c.y).sum::<i32>() as f64 / n)
            };
            (id, m)
        })
        .collect();
    fn halve(set: Vec<i32>, k: usize, mid: &HashMap<i32, (f64, f64)>, out: &mut Vec<Vec<i32>>) {
        if k <= 1 || set.len() < 2 {
            out.push(set);
            return;
        }
        let span = |f: fn(&(f64, f64)) -> f64| {
            let vs = set.iter().map(|id| f(&mid[id]));
            let (lo, hi) = vs.fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v), hi.max(v)));
            hi - lo
        };
        let along_x = span(|m| m.0) >= span(|m| m.1);
        let mut sorted = set.clone();
        // Stable: equally placed ones keep their order.
        sorted.sort_by(|a, b| {
            let (ma, mb) = (mid[a], mid[b]);
            let (va, vb) = if along_x { (ma.0, mb.0) } else { (ma.1, mb.1) };
            va.total_cmp(&vb)
        });
        let ka = k / 2;
        let cut = (sorted.len() * ka / k).clamp(1, sorted.len() - 1);
        let rest = sorted.split_off(cut);
        halve(sorted, ka, mid, out);
        halve(rest, k - ka, mid, out);
    }
    let mut out = Vec::new();
    halve(ids.to_vec(), k, &mid, &mut out);
    out.retain(|g| !g.is_empty());
    out
}

/// [plan] with the nets [ids] alone, numbered 0 on in that order.
fn sub_plan(plan: &ProductionPlan, ids: &[i32]) -> ProductionPlan {
    let by_id: HashMap<i32, &crate::plan::Net> = plan.nets.iter().map(|n| (n.id, n)).collect();
    let mut p = plan.clone();
    p.nets = ids
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let mut n = by_id[id].clone();
            n.id = i as i32;
            n
        })
        .collect();
    p
}

/// [problem] for the nets [ids] alone (the plan [sub], from [sub_plan]), with the obstacles and belt underground limits
/// given.
#[allow(clippy::too_many_arguments)]
fn sub_problem<'b>(
    problem: &RouteProblem<'b>,
    sub: &'b ProductionPlan,
    ids: &[i32],
    obstacles: Vec<Tile>,
    no_belt_tunnel: Vec<Tile>,
    no_belt_ug_ends: Vec<Tile>,
    deadlines: Deadlines,
    warm: Option<Vec<f32>>,
) -> RouteProblem<'b> {
    let guides = ids
        .iter()
        .enumerate()
        .filter_map(|(i, id)| problem.net_guides.get(id).map(|g| (i as i32, g.clone())))
        .collect();
    RouteProblem {
        plan: sub,
        config: problem.config,
        tuning: problem.tuning,
        placement: problem.placement,
        obstacles,
        tile_bias: problem.tile_bias.clone(),
        belt_bias: problem.belt_bias.clone(),
        warm_history: warm,
        endgame_seed: problem.endgame_seed,
        no_tunnel: problem.no_tunnel.clone(),
        pipe_obstacles: problem.pipe_obstacles.clone(),
        no_belt_tunnel,
        no_belt_ug_ends,
        deadline: Some(deadlines.hard),
        soft_deadline: Some(deadlines.soft),
        negotiation_deadline: Some(deadlines.negotiation),
        net_guides: guides,
        guide_cell: problem.guide_cell,
        guide_penalty: problem.guide_penalty,
        guide_bound: problem.guide_bound,
        heuristic_scale: problem.heuristic_scale,
        untimed_endgame: problem.untimed_endgame,
    }
}

/// The tiles [e] puts its items onto: in front of a belt, an underground's exit, or both halves of a splitter.
fn fed_from(e: &PlacedEntity) -> Vec<Tile> {
    match e.kind {
        Kind::Splitter => e.rect().tiles().into_iter().map(|t| t + e.dir).collect(),
        _ => e.output_tile().into_iter().collect(),
    }
}

/// Each underground belt pair among [es] (by net): its entrance and the tiles it passes under.
fn underground_spans(es: &[PlacedEntity]) -> Vec<(&PlacedEntity, Vec<Tile>)> {
    let mut at: HashMap<Tile, &PlacedEntity> = HashMap::new();
    for e in es.iter().filter(|e| e.kind == Kind::UgOut) {
        at.insert(e.tile(), e);
    }
    es.iter()
        .filter(|e| e.kind == Kind::UgIn)
        .filter_map(|e| {
            (1..=12)
                .find(|&i| at.get(&e.tile().step(e.dir, i)).is_some_and(|o| o.net == e.net && o.dir == e.dir))
                .map(|j| (e, (1..j).map(|i| e.tile().step(e.dir, i)).collect()))
        })
        .collect()
}

fn net_name(n: Option<i32>) -> String {
    n.map_or("null".to_string(), |n| n.to_string())
}

/// Nets among [es] that meet another net, and where: two on one tile, one putting its items onto the other's belt, or
/// an underground of one between another's pair on its axis (it would pair with them). [why] gets up to ten of them
/// in words. The nets in id order, the tiles in the order found.
pub fn clashes(es: &[PlacedEntity], mut why: Option<&mut Vec<String>>) -> (BTreeSet<i32>, Vec<Tile>) {
    let mut nets: BTreeSet<i32> = BTreeSet::new();
    let mut tiles: IndexSet<Tile> = IndexSet::new();
    let mut on: HashMap<Tile, &PlacedEntity> = HashMap::new();
    let mut meet = |a: &PlacedEntity, b: &PlacedEntity, t: Tile, how: &str| {
        if a.net == b.net {
            return;
        }
        if let Some(n) = a.net {
            nets.insert(n);
        }
        if let Some(n) = b.net {
            nets.insert(n);
        }
        tiles.insert(t);
        if let Some(w) = why.as_deref_mut() {
            if w.len() < 10 {
                w.push(format!(
                    "{} at {}: {} {} of {}, {} {} of {}",
                    how,
                    t,
                    a.kind.name(),
                    a.dir,
                    net_name(a.net),
                    b.kind.name(),
                    b.dir,
                    net_name(b.net)
                ));
            }
        }
    };
    for e in es {
        for t in e.rect().iter_tiles() {
            match on.get(&t) {
                Some(&o) => meet(o, e, t, "one tile"),
                None => {
                    on.insert(t, e);
                }
            }
        }
    }
    for e in es.iter().filter(|e| e.kind.belt_family()) {
        for t in fed_from(e) {
            if let Some(&b) = on.get(&t) {
                if b.kind.belt_family() {
                    meet(e, b, t, "feeds");
                }
            }
        }
    }
    // An underground of the same direction and tier between a pair's two ends takes the place of one of them.
    for (e, span) in underground_spans(es) {
        for t in span {
            if let Some(&b) = on.get(&t) {
                if matches!(b.kind, Kind::UgIn | Kind::UgOut) && b.dir == e.dir && b.name == e.name {
                    meet(e, b, t, "under");
                }
            }
        }
    }
    (nets, tiles.into_iter().collect())
}
