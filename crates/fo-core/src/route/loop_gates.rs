//! Port of src/main/kotlin/route/LoopGates.kt: a catalyst's machine takes from its own return loop first (its other
//! supply of the item gated on what the loop's belt holds).

use crate::data::game_constants::{self as gc, game};
use crate::geom::{CircuitCondition, Kind, PlacedEntity, Rect, Tile};
use crate::validate::belt_accepts;
use crate::util::jmath::hypot;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Entities with gates set (same indices as given), the circuit wires (given ones first), and what could not be done.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopGates {
    pub entities: Vec<PlacedEntity>,
    pub circuit_wires: Vec<(usize, usize, i32)>,
    pub notes: Vec<String>,
}

/// Union-find over entity indices (path halving; a union links the first root to the second).
pub(crate) struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    pub(crate) fn find(&mut self, x: usize) -> usize {
        let mut a = x;
        while self.parent[a] != a {
            self.parent[a] = self.parent[self.parent[a]];
            a = self.parent[a];
        }
        a
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        if ra != rb {
            self.parent[ra] = rb;
        }
    }
}

/// Per belt chain: which machines put onto it and take from it (by the inserters' nets), and anything else touching
/// it.
#[derive(Default)]
struct Chain {
    puts: HashMap<i32, HashSet<usize>>,
    takes: HashMap<i32, HashSet<usize>>,
    other: bool,
}

/// Belt chains: a union-find over belt-family entities joined to what they feed (undergrounds paired as the validator
/// pairs them), and the tiles each paired underground entrance spans below ground.
pub(crate) fn belt_chains(ents: &[PlacedEntity], at: &HashMap<Tile, usize>) -> (UnionFind, HashMap<usize, i32>) {
    let g = game();
    let mut uf = UnionFind { parent: (0..ents.len()).collect() };
    let mut gaps: HashMap<usize, i32> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        if !e.kind.belt_family() {
            continue;
        }
        match e.kind {
            Kind::UgIn => {
                let Some(gap) = g.tier_of_entity(&e.name).map(|t| t.max_underground_gap) else { continue };
                for j in 1..=gap + 1 {
                    let Some(&k) = at.get(&e.tile().step(e.dir, j)) else { continue };
                    let o = &ents[k];
                    if o.name != e.name || o.dir.axis() != e.dir.axis() {
                        continue;
                    }
                    if o.kind == Kind::UgOut && o.dir == e.dir {
                        uf.union(i, k);
                        gaps.insert(i, j - 1);
                    }
                    break;
                }
            }
            // (What takes items from what as the validator sees it: a belt running into a splitter's side or an
            // underground exit's back feeds neither. Joining those too would make one chain of a loop and a supply
            // belt ending beside its splitter: the loop would go unseen and its machine ungated.)
            Kind::Splitter => {
                for t in e.rect().iter_tiles() {
                    if let Some(&k) = at.get(&(t + e.dir)) {
                        if k != i && belt_accepts(&ents[k], e.dir) {
                            uf.union(i, k);
                        }
                    }
                }
            }
            _ => {
                if let Some(&k) = e.output_tile().and_then(|t| at.get(&t)) {
                    if belt_accepts(&ents[k], e.dir) {
                        uf.union(i, k);
                    }
                }
            }
        }
    }
    (uf, gaps)
}

/// A machine's own return loop first. A machine that gives back some of what it takes (Py's catalysts) has its own
/// loop (see the path finder's chains): a belt from its output of the item to its own input, which only it puts onto
/// and takes from. When it also takes that item from another belt, nothing makes it use its returns first: with its
/// input kept full from there, its returns pile up on the loop, then in its output, and once the output holds a couple
/// of crafts' worth the game stops it. It was the only one emptying the loop, so it never starts again (Py production
/// science's ulric corral, with 2 bedding in its output).
///
/// So each other inserter bringing that item into the machine gets a condition, item < 1, and a green wire to the
/// loop's belt, which reads what the whole belt holds: it works only while the loop is empty. The machine takes more
/// than it gives back, so the loop empties every craft or two and never fills.
///
/// Loops are found from the entities alone (the same after a stitch or a resume): a belt chain carrying one net's item
/// that only inserters out of one machine put onto and only inserters into that machine take from. [item_of_net] gives
/// a net's item (none: leave it, a mixed belt). A gated inserter out of wire reach of the loop is wired through the
/// machine's other inserters (no condition, on no circuit network yet); one still out of reach stays ungated (a note,
/// and the validator's DEADLOCK error). Setting a gate again is harmless: existing wires are not doubled.
pub fn add_loop_gates(
    entities: &[PlacedEntity],
    circuit_wires: &[(usize, usize, i32)],
    item_of_net: impl Fn(i32) -> Option<String>,
) -> LoopGates {
    let g = game();
    let mut ents: Vec<PlacedEntity> = entities.to_vec();
    let mut wires: Vec<(usize, usize, i32)> = circuit_wires.to_vec();
    let mut notes: Vec<String> = Vec::new();
    let mut at: HashMap<Tile, usize> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        for t in e.rect().iter_tiles() {
            at.insert(t, i);
        }
    }

    // Belt chains (union-find over belt-family successors, undergrounds paired as the validator pairs them).
    let (mut uf, _) = belt_chains(&ents, &at);

    // Per belt chain: which machines put onto it and take from it (by the inserters' nets), and anything else touching
    // it. By the chain's root entity, the order they are gone through below.
    let mut chains: BTreeMap<usize, Chain> = BTreeMap::new();
    let inserters: Vec<usize> = (0..ents.len()).filter(|&i| ents[i].kind == Kind::Inserter).collect();
    for &i in &inserters {
        let ins = &ents[i];
        let p = at.get(&ins.pickup_tile_in(&g)).copied();
        let d = at.get(&ins.drop_tile_in(&g)).copied();
        let n = ins.net;
        if let Some(d) = d.filter(|&d| ents[d].kind.belt_family()) {
            let c = chains.entry(uf.find(d)).or_default();
            match (p, n) {
                (Some(p), Some(n)) if ents[p].kind == Kind::Machine => {
                    c.puts.entry(n).or_default().insert(p);
                }
                _ => c.other = true,
            }
        }
        if let Some(p) = p.filter(|&p| ents[p].kind.belt_family()) {
            let c = chains.entry(uf.find(p)).or_default();
            match (d, n) {
                (Some(d), Some(n)) if ents[d].kind == Kind::Machine => {
                    c.takes.entry(n).or_default().insert(d);
                }
                _ => c.other = true,
            }
        }
    }
    // Loaders (test copies' ports) beside a chain make it no loop.
    for (i, e) in ents.iter().enumerate() {
        if e.kind != Kind::LoaderIn && e.kind != Kind::LoaderOut {
            continue;
        }
        for t in e.rect().iter_tiles() {
            for d in crate::geom::Dir::ALL {
                let Some(&k) = at.get(&(t + d)) else { continue };
                if k != i && ents[k].kind.belt_family() {
                    chains.entry(uf.find(k)).or_default().other = true;
                }
            }
        }
    }

    // Loops: (machine, net) -> the belt-family entities of its loops; gated below in that key order.
    let mut loops: BTreeMap<(usize, i32), Vec<usize>> = BTreeMap::new();
    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, e) in ents.iter().enumerate() {
        if e.kind.belt_family() {
            let r = uf.find(i);
            members.entry(r).or_default().push(i);
        }
    }
    for (root, c) in chains.iter() {
        if c.other || c.puts.len() != 1 || c.takes.len() != 1 {
            continue;
        }
        let (&n, makers) = c.puts.iter().next().expect("one net");
        let Some(users) = c.takes.get(&n) else { continue };
        if makers.len() != 1 || users != makers {
            continue;
        }
        // Only the loop's own item on its belts (no second item on the other lane).
        let Some(belts) = members.get(root) else { continue };
        if belts.iter().any(|&b| ents[b].net.is_some() && ents[b].net != Some(n)) {
            continue;
        }
        let maker = *makers.iter().next().expect("one maker");
        loops.entry((maker, n)).or_default().extend(belts.iter().copied());
    }
    let loops: Vec<((usize, i32), Vec<usize>)> = loops.iter().map(|(k, v)| (*k, v.clone())).collect();

    let reach = gc::CIRCUIT_WIRE_REACH;
    let centre = |e: &PlacedEntity| (e.x as f64 + e.w as f64 / 2.0, e.y as f64 + e.h as f64 / 2.0);
    let dist = |ents: &[PlacedEntity], a: usize, b: usize| {
        let (ax, ay) = centre(&ents[a]);
        let (bx, by) = centre(&ents[b]);
        hypot(ax - bx, ay - by)
    };
    let mut wired: HashSet<usize> = HashSet::new();
    for &(a, b, _) in &wires {
        wired.insert(a);
        wired.insert(b);
    }
    let has_wire = |wires: &[(usize, usize, i32)], a: usize, b: usize| {
        wires.iter().any(|&(x, y, c)| c == gc::WIRE_GREEN && ((x == a && y == b) || (x == b && y == a)))
    };
    let mut gated = 0;
    // Per loop, the machine's other inserters of its item (by net), not taking from its loop.
    let mut supplies: Vec<Vec<usize>> = Vec::with_capacity(loops.len());
    for ((m, n), loop_belts) in &loops {
        let loop_roots: HashSet<usize> = loop_belts.iter().map(|&b| uf.find(b)).collect();
        let mut supply = Vec::new();
        for &i in &inserters {
            let ins = &ents[i];
            if ins.net != Some(*n) || at.get(&ins.drop_tile_in(&g)) != Some(m) {
                continue;
            }
            let Some(&p) = at.get(&ins.pickup_tile_in(&g)) else { continue };
            if !loop_roots.contains(&uf.find(p)) {
                supply.push(i);
            }
        }
        supplies.push(supply);
    }
    // (Never a relay: what another gate reads or works by, or its network would join this one's.)
    let reserved: HashSet<usize> =
        supplies.iter().flatten().copied().chain(loops.iter().flat_map(|(_, b)| b.iter().copied())).collect();
    for (((m, n), loop_belts), supply) in loops.iter().zip(&supplies) {
        let Some(item) = item_of_net(*n) else { continue };
        if supply.is_empty() {
            continue;
        }
        let machine = ents[*m].clone();
        // Relays: inserters and plain belts around the machine with no condition, reading nothing, on no circuit
        // network yet (a wire to them changes nothing they do). Py's 12 x 12 particle accelerators have inserters 13
        // tiles apart, beyond wire reach.
        let around = Rect::new(machine.x - 12, machine.y - 12, machine.w + 24, machine.h + 24);
        let relays: Vec<usize> = (0..ents.len())
            .filter(|&i| {
                let e = &ents[i];
                (e.kind == Kind::Inserter || e.kind == Kind::Belt)
                    && !reserved.contains(&i)
                    && e.circuit.is_none()
                    && !e.read_belt
                    && !wired.contains(&i)
                    && around.contains(e.tile())
            })
            .collect();
        let belts: Vec<usize> = loop_belts.iter().copied().filter(|&b| ents[b].kind == Kind::Belt).collect();
        let readers = if belts.is_empty() { loop_belts.clone() } else { belts };
        for &g0 in supply {
            // Shortest wire path from g0 to a loop belt, hop by hop within reach (Dijkstra over relays).
            let nodes: Vec<usize> =
                std::iter::once(g0).chain(relays.iter().copied()).chain(readers.iter().copied()).collect();
            let mut best = vec![f64::MAX; nodes.len()];
            let mut from = vec![-1i64; nodes.len()];
            best[0] = 0.0;
            let mut done = vec![false; nodes.len()];
            let mut hit: Option<usize> = None;
            loop {
                let mut u: Option<usize> = None;
                for k in 0..nodes.len() {
                    if !done[k] && best[k] < f64::MAX && u.is_none_or(|u| best[k] < best[u]) {
                        u = Some(k);
                    }
                }
                let Some(u) = u else { break };
                done[u] = true;
                if u > relays.len() {
                    hit = Some(u);
                    break;
                }
                for v in 0..nodes.len() {
                    if !done[v] {
                        let d = dist(&ents, nodes[u], nodes[v]);
                        if d <= reach + 1e-9 && best[u] + d < best[v] {
                            best[v] = best[u] + d;
                            from[v] = u as i64;
                        }
                    }
                }
            }
            let Some(hit) = hit else {
                notes.push(format!(
                    "{} at {}: the inserter at {} bringing {} is out of wire reach of its return loop; left ungated",
                    machine.recipe.as_deref().unwrap_or("null"),
                    machine.tile(),
                    ents[g0].tile(),
                    item
                ));
                continue;
            };
            let mut v = hit;
            while from[v] >= 0 {
                let f = from[v] as usize;
                let (a, b) = (nodes[f], nodes[v]);
                if !has_wire(&wires, a, b) {
                    wires.push((a.min(b), a.max(b), gc::WIRE_GREEN));
                }
                wired.insert(a);
                wired.insert(b);
                v = f;
            }
            ents[g0].circuit = Some(CircuitCondition::new(item.clone(), "<", 1, false));
            ents[nodes[hit]].read_belt = true;
            gated += 1;
        }
    }
    if gated > 0 {
        notes.push(format!("{} inserter(s) bring a catalyst only while its machine's own return loop is empty", gated));
    }
    LoopGates { entities: ents, circuit_wires: wires, notes }
}
