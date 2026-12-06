//! The sushi loop's gates (config SushiConfig): each machine's inserter onto the loop works only while the whole loop
//! holds fewer than a few of its item.

use crate::data::game_constants::{self as gc, game};
use crate::geom::{CircuitCondition, Kind, PlacedEntity, Tile};
use crate::plan::ProductionPlan;
use crate::route::loop_gates::{belt_chains, LoopGates};
use crate::util::jmath::hypot;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

/// How many of an item a sushi loop may hold: what its users take in two laps, at least 2. An item put on waits at
/// most a lap for its user, so the users never wait on the gate; the loop holds a few of each item and stays mostly
/// empty.
pub fn sushi_cap(rate: f64, lap_seconds: f64) -> i32 {
    ((2.0 * rate * lap_seconds - 1e-9).ceil() as i32).max(2)
}

/// Gates each sushi loop's makers: an inserter putting item X on the loop gets the condition X < cap ([sushi_cap]),
/// and a green wire to one belt of the loop that reads what the whole loop holds. Wires go hop by hop within reach,
/// through the loop's own belts and inserters and plain belts nearby that have no condition, read nothing and are on
/// no circuit network yet. Without the gates nothing stops one item from filling the loop: a maker runs on while its
/// users are full, and once the loop is full no other maker can put anything on (a mixed belt that ends at its last
/// user jams the same way).
///
/// Loops are found from the entities alone (the same after a stitch or a resume): the belt chains of the plan's sushi
/// nets. A maker's item is the one sushi item of its recipe (plan::build gives a machine at most one). A maker with
/// a condition already, or out of wire reach, stays ungated (a note, and the validator's DEADLOCK error).
pub fn add_sushi_gates(
    entities: &[PlacedEntity],
    circuit_wires: &[(usize, usize, i32)],
    plan: &ProductionPlan,
) -> LoopGates {
    let mut ents: Vec<PlacedEntity> = entities.to_vec();
    let mut wires: Vec<(usize, usize, i32)> = circuit_wires.to_vec();
    let mut notes: Vec<String> = Vec::new();
    if plan.sushi.is_empty() {
        return LoopGates { entities: ents, circuit_wires: wires, notes };
    }
    let g = game();
    let belt_names: HashSet<&String> = plan.sushi.values().collect();
    let sushi_nets: HashSet<i32> = plan.nets.iter().filter(|n| belt_names.contains(&n.item)).map(|n| n.id).collect();
    let mut item_of: HashMap<&str, &str> = HashMap::new();
    let mut rate: HashMap<&str, f64> = HashMap::new();
    for m in &plan.machines {
        for (p, r) in &m.products {
            if plan.sushi.contains_key(p) {
                item_of.insert(m.recipe.as_str(), p.as_str());
                *rate.entry(p.as_str()).or_default() += r;
            }
        }
    }
    let mut at: HashMap<Tile, usize> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        for t in e.rect().iter_tiles() {
            at.insert(t, i);
        }
    }
    let (mut uf, gaps) = belt_chains(&ents, &at);
    let mut loops: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, e) in ents.iter().enumerate() {
        if e.kind.belt_family() && e.net.is_some_and(|n| sushi_nets.contains(&n)) {
            loops.entry(uf.find(i)).or_default().push(i);
        }
    }
    let mut wired: HashSet<usize> = wires.iter().flat_map(|&(a, b, _)| [a, b]).collect();
    let inserters: Vec<usize> = (0..ents.len()).filter(|&i| ents[i].kind == Kind::Inserter).collect();
    let mut gated = 0;
    for belts in loops.values() {
        let members: HashSet<usize> = belts.iter().copied().collect();
        let mut gates: Vec<(usize, String)> = Vec::new();
        for &i in &inserters {
            let ins = &ents[i];
            let (Some(&p), Some(&d)) = (at.get(&ins.pickup_tile_in(&g)), at.get(&ins.drop_tile_in(&g))) else {
                continue;
            };
            if !members.contains(&d) || ents[p].kind != Kind::Machine {
                continue;
            }
            let Some(&item) = ents[p].recipe.as_deref().and_then(|r| item_of.get(r)) else { continue };
            if ins.circuit.is_some() || wired.contains(&i) {
                notes.push(format!(
                    "{} at {}: its inserter onto the sushi loop at {} has a condition or wire already; left ungated",
                    ents[p].recipe.as_deref().unwrap_or("null"),
                    ents[p].tile(),
                    ins.tile()
                ));
                continue;
            }
            gates.push((i, item.to_string()));
        }
        let readers: Vec<usize> = belts
            .iter()
            .copied()
            .filter(|&b| ents[b].kind == Kind::Belt && !wired.contains(&b) && ents[b].circuit.is_none())
            .collect();
        if gates.is_empty() || readers.is_empty() {
            continue;
        }
        // A lap: the loop's tiles (those under its undergrounds too) at its slowest belt's speed (8 items a tile).
        let tiles = belts.len() as i32 + belts.iter().filter_map(|b| gaps.get(b)).sum::<i32>();
        let speed = belts
            .iter()
            .filter_map(|&b| g.tier_of_entity(&ents[b].name).map(|t| t.throughput / 8.0))
            .fold(f64::MAX, f64::min);
        let lap = if speed < f64::MAX && speed > 0.0 { tiles as f64 / speed } else { 0.0 };
        // Relays: the loop's belts, and inserters and plain belts within reach of it, free of any circuit.
        let near: HashSet<Tile> = belts
            .iter()
            .flat_map(|&b| {
                let t = ents[b].tile();
                let r = gc::CIRCUIT_WIRE_REACH as i32;
                (-r..=r).flat_map(move |dx| (-r..=r).map(move |dy| Tile::new(t.x + dx, t.y + dy)))
            })
            .collect();
        // Readers: a belt in entire-belt mode reads the whole loop, so a loop takes as many as its gates need, each on
        // a network of its own (one reader a network: two would count the loop twice). A long loop is mostly
        // undergrounds between machines, which take no wire, and its belts on the surface lie further apart than a
        // wire reaches (Py science 1's loop: 59 belts and 43 underground pairs, one reader reached 1 gate of 12).
        // Each round the free loop belt nearest the first gate left reads for every gate its wires reach.
        let item_of_gate: HashMap<usize, String> = gates.iter().cloned().collect();
        let mut left: Vec<usize> = gates.iter().map(|g| g.0).collect();
        while let Some(&first) = left.first() {
            let reader = readers
                .iter()
                .copied()
                .filter(|&b| !wired.contains(&b) && !ents[b].read_belt)
                .min_by(|&a, &b| dist(&ents, first, a).total_cmp(&dist(&ents, first, b)));
            let tree = match reader {
                Some(reader) => {
                    let left_set: HashSet<usize> = left.iter().copied().collect();
                    let mut nodes: Vec<usize> = (0..ents.len())
                        .filter(|&k| {
                            let e = &ents[k];
                            left_set.contains(&k)
                                || k == reader
                                || ((e.kind == Kind::Inserter || e.kind == Kind::Belt)
                                    && e.circuit.is_none()
                                    && !e.read_belt
                                    && !wired.contains(&k)
                                    && near.contains(&e.tile()))
                        })
                        .collect();
                    nodes.sort_unstable();
                    Some((reader, connect(&ents, &nodes, reader, &left)))
                }
                None => None,
            };
            let Some((reader, tree)) = tree.filter(|(_, t)| !t.reached.is_empty()) else {
                // (No free loop belt reaches this gate: the next one.)
                notes.push(format!(
                    "the inserter at {} putting {} on the sushi loop is out of wire reach of it; left ungated",
                    ents[first].tile(),
                    item_of_gate[&first]
                ));
                left.remove(0);
                continue;
            };
            for &(a, b) in &tree.edges {
                if !wires.iter().any(|&(x, y, c)| c == gc::WIRE_GREEN && ((x == a && y == b) || (x == b && y == a))) {
                    wires.push((a.min(b), a.max(b), gc::WIRE_GREEN));
                }
                wired.insert(a);
                wired.insert(b);
            }
            wired.insert(reader);
            ents[reader].read_belt = true;
            for &i in &tree.reached {
                let item = &item_of_gate[&i];
                let cap = sushi_cap(rate.get(item.as_str()).copied().unwrap_or(0.0), lap);
                ents[i].circuit = Some(CircuitCondition::new(item.clone(), "<", cap, false));
                gated += 1;
            }
            left.retain(|i| !tree.reached.contains(i));
        }
        // (Room to spare: the loop holds 8 items a tile.)
        let held: i32 = gates
            .iter()
            .map(|(_, item)| item.as_str())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .map(|item| sushi_cap(rate.get(item).copied().unwrap_or(0.0), lap))
            .sum();
        if held * 2 > tiles * 8 {
            notes.push(format!(
                "the sushi loop of {} tiles may hold {} items, over half of what fits on it: makers may wait for room",
                tiles, held
            ));
        }
    }
    if gated > 0 {
        notes.push(format!(
            "{} inserter(s) put their item on the sushi loop only while it holds fewer than a lap's worth of it",
            gated
        ));
    }
    LoopGates { entities: ents, circuit_wires: wires, notes }
}

/// Between centres, as the validator measures a wire.
fn dist(ents: &[PlacedEntity], a: usize, b: usize) -> f64 {
    let (p, q) = (&ents[a], &ents[b]);
    hypot(
        p.x as f64 + p.w as f64 / 2.0 - q.x as f64 - q.w as f64 / 2.0,
        p.y as f64 + p.h as f64 / 2.0 - q.y as f64 - q.h as f64 / 2.0,
    )
}

struct Tree {
    edges: Vec<(usize, usize)>,
    reached: HashSet<usize>,
}

/// A wire tree from [root] to every one of [targets] it can reach, over [nodes] (entity indices, root and targets
/// among them), each hop within wire reach: grown target by target, each joined by the fewest hops to the tree so far
/// (Prim's way, nearest first).
fn connect(ents: &[PlacedEntity], nodes: &[usize], root: usize, targets: &[usize]) -> Tree {
    let reach = gc::CIRCUIT_WIRE_REACH;
    let cell = reach.ceil() as i32;
    let pos: Vec<(f64, f64)> = nodes
        .iter()
        .map(|&k| (ents[k].x as f64 + ents[k].w as f64 / 2.0, ents[k].y as f64 + ents[k].h as f64 / 2.0))
        .collect();
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (v, p) in pos.iter().enumerate() {
        grid.entry(((p.0 as i32).div_euclid(cell), (p.1 as i32).div_euclid(cell))).or_default().push(v);
    }
    let index: HashMap<usize, usize> = nodes.iter().enumerate().map(|(v, &k)| (k, v)).collect();
    let mut in_tree = vec![false; nodes.len()];
    in_tree[index[&root]] = true;
    let mut left: HashSet<usize> = targets.iter().filter_map(|t| index.get(t).copied()).collect();
    let mut edges: Vec<(usize, usize)> = Vec::new();
    let mut reached: HashSet<usize> = HashSet::new();
    // Costs in thousandths: a hop is 1000 plus its length (fewest hops first, then shortest).
    while !left.is_empty() {
        let mut best = vec![u64::MAX; nodes.len()];
        let mut from = vec![usize::MAX; nodes.len()];
        let mut heap: BinaryHeap<std::cmp::Reverse<(u64, usize)>> = BinaryHeap::new();
        for v in 0..nodes.len() {
            if in_tree[v] {
                best[v] = 0;
                heap.push(std::cmp::Reverse((0, v)));
            }
        }
        let mut hit: Option<usize> = None;
        while let Some(std::cmp::Reverse((c, u))) = heap.pop() {
            if c > best[u] {
                continue;
            }
            if left.contains(&u) {
                hit = Some(u);
                break;
            }
            let (cx, cy) = ((pos[u].0 as i32).div_euclid(cell), (pos[u].1 as i32).div_euclid(cell));
            for gx in cx - 1..=cx + 1 {
                for gy in cy - 1..=cy + 1 {
                    for &v in grid.get(&(gx, gy)).map(|x| x.as_slice()).unwrap_or(&[]) {
                        let d = hypot(pos[u].0 - pos[v].0, pos[u].1 - pos[v].1);
                        if v == u || d > reach + 1e-9 {
                            continue;
                        }
                        let nc = c + 1000 + (d * 10.0).round() as u64;
                        if nc < best[v] {
                            best[v] = nc;
                            from[v] = u;
                            heap.push(std::cmp::Reverse((nc, v)));
                        }
                    }
                }
            }
        }
        let Some(h) = hit else { break };
        let mut v = h;
        while !in_tree[v] {
            in_tree[v] = true;
            let f = from[v];
            edges.push((nodes[f], nodes[v]));
            v = f;
        }
        left.remove(&h);
        reached.insert(nodes[h]);
    }
    Tree { edges, reached }
}
