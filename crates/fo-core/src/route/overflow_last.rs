//! Port of src/main/kotlin/route/OverflowLast.kt: a block's overflow exits wait for the robot network's stock (or for
//! the machine their maker hands the item to), its provider exits stop at the stock, and provider chests get their
//! slot limit back.

use crate::data::game_constants::{self as gc, game, GameTables};
use crate::geom::{CircuitCondition, Dir, Kind, PlacedEntity, Rect, Tile};
use crate::util::jmath::hypot;
use crate::validate::OutputSpec;
use indexmap::IndexSet;
use std::collections::{HashMap, HashSet, VecDeque};

/// [entities] with their overflow exits made to wait for the stock; [OverflowLast::gated] inserters changed.
#[derive(Clone, Debug, PartialEq)]
pub struct OverflowLast {
    pub entities: Vec<PlacedEntity>,
    pub gated: i32,
    pub notes: Vec<String>,
}

/// The belts of a block and the inserters on them, for walking a chest's belt back to the machines that fill it.
struct Exits {
    ents: Vec<PlacedEntity>,
    belt_at: HashMap<Tile, usize>,
    machine_at: HashMap<Tile, usize>,
    /// Inserters by pickup and by drop tile, and those out of each machine (in entity order).
    picks: HashMap<Tile, Vec<usize>>,
    drops: HashMap<Tile, Vec<usize>>,
    out_of: HashMap<usize, Vec<usize>>,
    /// Pickup and drop tiles of each entity (its own tile for anything but an inserter; positions never change here).
    pickup: Vec<Tile>,
    drop: Vec<Tile>,
    g: std::sync::Arc<GameTables>,
}

impl Exits {
    fn new(ents: Vec<PlacedEntity>) -> Exits {
        let g = game();
        let mut belt_at = HashMap::new();
        let mut machine_at = HashMap::new();
        for (i, e) in ents.iter().enumerate() {
            if e.kind.belt_family() {
                for t in e.rect().iter_tiles() {
                    belt_at.insert(t, i);
                }
            }
            if e.kind == Kind::Machine {
                for t in e.rect().iter_tiles() {
                    machine_at.insert(t, i);
                }
            }
        }
        let inserters: Vec<usize> = (0..ents.len()).filter(|&i| ents[i].kind == Kind::Inserter).collect();
        let is_ins = |e: &PlacedEntity| e.kind == Kind::Inserter;
        let pickup: Vec<Tile> = ents.iter().map(|e| if is_ins(e) { e.pickup_tile_in(&g) } else { e.tile() }).collect();
        let drop: Vec<Tile> = ents.iter().map(|e| if is_ins(e) { e.drop_tile_in(&g) } else { e.tile() }).collect();
        let mut picks: HashMap<Tile, Vec<usize>> = HashMap::new();
        let mut drops: HashMap<Tile, Vec<usize>> = HashMap::new();
        let mut out_of: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in &inserters {
            picks.entry(pickup[i]).or_default().push(i);
            drops.entry(drop[i]).or_default().push(i);
        }
        for &i in &inserters {
            if let Some(&m) = machine_at.get(&pickup[i]) {
                out_of.entry(m).or_default().push(i);
            }
        }
        Exits { ents, belt_at, machine_at, picks, drops, out_of, pickup, drop, g }
    }

    /// The belt tiles that run onto the belt at [t]; none past a splitter.
    fn upstream(&self, t: Tile) -> Option<Vec<Tile>> {
        let b = &self.ents[self.belt_at[&t]];
        if b.kind == Kind::Splitter {
            return None;
        }
        if b.kind == Kind::UgOut {
            // (As far back as this underground reaches: Py's express one spans 33 tiles.)
            let gap = self.g.tier_of_entity(&b.name).map(|x| x.max_underground_gap).unwrap_or(12);
            for k in 1..=gap + 1 {
                let u = t.step(b.dir.opposite(), k);
                let Some(&ui) = self.belt_at.get(&u) else { continue };
                let ub = &self.ents[ui];
                if ub.name == b.name && ub.dir == b.dir {
                    return Some(if ub.kind == Kind::UgIn { vec![u] } else { Vec::new() });
                }
            }
            return Some(Vec::new());
        }
        let mut out = Vec::new();
        for d in Dir::ALL {
            let u = t + d.opposite();
            let Some(&ui) = self.belt_at.get(&u) else { continue };
            let ub = &self.ents[ui];
            if ub.kind == Kind::Splitter {
                return None;
            }
            if ub.dir == d && ub.kind != Kind::UgIn {
                out.push(u);
            }
        }
        Some(out)
    }

    /// The belts that end at a chest's port [port] and nowhere else: none where they pass a splitter, run long, or
    /// anything but the chest's own inserter takes from them (a user).
    fn chain_to(&self, port: Tile) -> Option<IndexSet<Tile>> {
        if !self.belt_at.contains_key(&port) {
            return None;
        }
        let mut chain: IndexSet<Tile> = IndexSet::new();
        chain.insert(port);
        let mut queue: VecDeque<Tile> = VecDeque::from([port]);
        while let Some(t) = queue.pop_front() {
            let ups = self.upstream(t)?;
            for u in ups {
                if chain.insert(u) {
                    queue.push_back(u);
                }
            }
            if chain.len() > 200 {
                return None;
            }
        }
        // (The chest's own inserter takes from the port's tile; anything taking from elsewhere on these belts is a
        // user.)
        if self.picks.get(&port).map_or(0, |v| v.len()) > 1
            || chain.iter().any(|t| *t != port && self.picks.contains_key(t))
        {
            return None;
        }
        Some(chain)
    }

    /// Whether inserter [i] may carry [item]: its filter is that item, or it has none and does not refuse it.
    fn carries(&self, i: usize, item: &str) -> bool {
        let e = &self.ents[i];
        match (&e.item, &e.whitelist) {
            (Some(it), _) => it == item,
            (None, Some(wl)) => wl.iter().any(|x| x == item),
            (None, None) => e.blacklist.as_ref().is_none_or(|b| !b.iter().any(|x| x == item)),
        }
    }

    /// The inserters that put a machine's output onto [chain].
    fn makers_onto(&self, chain: &IndexSet<Tile>) -> Vec<usize> {
        chain
            .iter()
            .flat_map(|t| self.drops.get(t).into_iter().flatten().copied())
            .filter(|&i| self.machine_at.contains_key(&self.pickup[i]))
            .collect()
    }
}

/// A machine's way out to a block's overflow chest works only once the logistic network holds more than [level] of
/// the item (blocks.overflow_after_stacks): its inserter onto that belt gets a logistic condition.
///
/// A block built for robots gives a maker two output inserters, one toward the provider chest its users are served
/// from and one toward the block's overflow chest (blocks.local_sinks), and they share whatever is made from the first
/// item on. Py logistic science, 60 game-hours from empty: of fourteen reduced tin, planned to overflow one in 60
/// hours, nine lay on the three belts before the overflow chest and the molten tin machine got five. The belts before
/// the 196 such exits of that factory hold 6,200 items; warm-started, it made 3 science packs in seven hours as built
/// and 22 with the overflow exits shut until their machine had stood full.
///
/// Only an exit that is nothing else: its belts, walked up from the port of a local item sink in [outputs], feed no
/// other inserter and pass no splitter; the inserters onto them come out of machines that have another output
/// inserter for the same item (a by-product whose only way out is its overflow chest must leave at once: Py's quartz
/// crusher and its stone); and the item is one a provider chest holds somewhere ([stocked]), or the condition would
/// never hold.
pub fn add_overflow_last(
    entities: &[PlacedEntity],
    outputs: &[OutputSpec],
    stocked: &IndexSet<String>,
    level: impl Fn(&str) -> i32,
) -> OverflowLast {
    let sinks: Vec<&OutputSpec> = outputs
        .iter()
        .filter(|o| o.local && !o.bot && !o.fluid && o.sink.is_none() && stocked.contains(&o.item))
        .collect();
    if sinks.is_empty() {
        return OverflowLast { entities: entities.to_vec(), gated: 0, notes: Vec::new() };
    }
    let mut x = Exits::new(entities.to_vec());
    let mut gated = 0;
    for o in sinks {
        let Some(chain) = x.chain_to(o.tile) else { continue };
        for i in x.makers_onto(&chain) {
            let m = x.machine_at[&x.pickup[i]];
            // (Another way out for this item: a by-product that leaves through its overflow chest alone must not
            // wait.)
            let others = x
                .out_of
                .get(&m)
                .is_some_and(|js| js.iter().any(|&j| j != i && !chain.contains(&x.drop[j]) && x.carries(j, &o.item)));
            let e = &x.ents[i];
            if !others || !x.carries(i, &o.item) || e.circuit.is_some() || e.logistic.is_some() {
                continue;
            }
            x.ents[i].logistic = Some(CircuitCondition::new(o.item.clone(), ">", level(&o.item), false));
            gated += 1;
        }
    }
    let notes = if gated > 0 {
        vec![format!(
            "{} inserter(s) toward overflow chests work only once the robot network's stock of their item is filled",
            gated
        )]
    } else {
        Vec::new()
    };
    OverflowLast { entities: x.ents, gated, notes }
}

/// A machine's way out to a robot provider chest works only while the logistic network holds at most [level] of the
/// item (blocks.provider_until_stacks), where the machine also feeds a user of that item itself, directly or by belt.
///
/// Such a maker has one output inserter toward the provider chest and one toward its neighbour, and they take turns:
/// half and half, whatever each side needs. Py logistic science, warm-started: the limestone maker's provider chest
/// held 625 limestone after eight hours and 2,400 after twenty, robots asking for none of it, while the sodium
/// alginate machine on the maker's own belt ran at 78% of its plan for want of limestone (lead plate and the
/// lead-antimony alloy at 80%, fertilizer). With the overflow exit open above the same level ([add_overflow_last]) one
/// of the two is always open, and the neighbour comes first.
///
/// Only an exit that carries that one item (the inserter's filter, or its machine's only item product, [products] of
/// a recipe), on belts that end at the provider chest alone ([outputs] with bot), where another output inserter of the
/// machine can carry the item to something that is neither a provider nor an overflow chest.
pub fn add_provider_level(
    entities: &[PlacedEntity],
    outputs: &[OutputSpec],
    level: impl Fn(&str) -> i32,
    products: impl Fn(&str) -> Vec<String>,
) -> OverflowLast {
    let ports: Vec<&OutputSpec> = outputs.iter().filter(|o| o.local && o.bot && !o.fluid).collect();
    if ports.is_empty() {
        return OverflowLast { entities: entities.to_vec(), gated: 0, notes: Vec::new() };
    }
    let mut x = Exits::new(entities.to_vec());
    let chests: HashSet<Tile> = outputs
        .iter()
        .filter(|o| o.local && !o.fluid)
        .filter_map(|o| x.chain_to(o.tile))
        .flat_map(|c| c.into_iter())
        .collect();
    let mut gated = 0;
    for o in ports {
        let Some(chain) = x.chain_to(o.tile) else { continue };
        for i in x.makers_onto(&chain) {
            if x.ents[i].circuit.is_some() || x.ents[i].logistic.is_some() {
                continue;
            }
            let m = x.machine_at[&x.pickup[i]];
            let only = match &x.ents[i].item {
                Some(it) => Some(it.clone()),
                None => x.ents[m].recipe.as_deref().and_then(|r| {
                    let ps = products(r);
                    if ps.len() == 1 {
                        ps.into_iter().next()
                    } else {
                        None
                    }
                }),
            };
            if only.as_deref() != Some(o.item.as_str()) {
                continue;
            }
            let user = x
                .out_of
                .get(&m)
                .is_some_and(|js| js.iter().any(|&j| j != i && !chests.contains(&x.drop[j]) && x.carries(j, &o.item)));
            if !user {
                continue;
            }
            x.ents[i].logistic = Some(CircuitCondition::new(o.item.clone(), "<", level(&o.item) + 1, false));
            gated += 1;
        }
    }
    let notes = if gated > 0 {
        vec![format!(
            "{} inserter(s) toward provider chests stop once the robot network's stock of their item is filled: the \
             user beside the maker comes first",
            gated
        )]
    } else {
        Vec::new()
    };
    OverflowLast { entities: x.ents, gated, notes }
}

/// [entities] with every robot provider chest of [outputs] limited to [slots] slots (blocks.bot_provider_slots), where
/// it has no limit: block layouts saved before the limit was saved with them come back without it (Py logistic
/// science, built that way: 4,800 coke in one provider chest, 2,400 limestone in another while the user beside its
/// maker ran at 78%). The chest is the one the port's own inserter drops into.
pub fn with_provider_bars(entities: &[PlacedEntity], outputs: &[OutputSpec], slots: i32) -> Vec<PlacedEntity> {
    let ports: HashSet<Tile> = outputs.iter().filter(|o| o.local && o.bot && !o.fluid).map(|o| o.tile).collect();
    if ports.is_empty() {
        return entities.to_vec();
    }
    let g = game();
    let mut chest_at: HashMap<Tile, usize> = HashMap::new();
    for (i, e) in entities.iter().enumerate() {
        if e.kind == Kind::Chest {
            for t in e.rect().iter_tiles() {
                chest_at.insert(t, i);
            }
        }
    }
    let mut out = entities.to_vec();
    for e in entities {
        if e.kind != Kind::Inserter || !ports.contains(&e.pickup_tile_in(&g)) {
            continue;
        }
        let Some(&c) = chest_at.get(&e.drop_tile_in(&g)) else { continue };
        if out[c].bar.is_none() {
            out[c].bar = Some(slots);
        }
    }
    out
}

/// [entities] (same indices) with [OverflowWired::gated] overflow exits wired to their maker's users, and the circuit
/// wires (given ones first).
#[derive(Clone, Debug, PartialEq)]
pub struct OverflowWired {
    pub entities: Vec<PlacedEntity>,
    pub circuit_wires: Vec<(usize, usize, i32)>,
    pub gated: i32,
    pub notes: Vec<String>,
}

/// Each exit with its users and the crafts' worth they take.
struct Gate {
    inserter: usize,
    maker: usize,
    item: String,
    users: Vec<usize>,
    need: i32,
}

/// A machine's way out to a block's overflow chest, for an item no provider chest holds ([stocked]): it works only
/// once the machine it hands that item to holds a craft's worth of it. [add_overflow_last] makes such an exit wait for
/// the robot network's stock; an item that goes from its maker straight into the machine beside it is in no network,
/// and the two inserters share what is made. Py logistic science, the factory built with the stock rule, warm: yotoi
/// leaves made to plan, 65 of 170 on the belt to their overflow chest, bedding at 65% of its plan and the caged
/// cottonguts behind it at 63%; 36 such exits in that factory.
///
/// The overflow inserter gets a condition, item >= the crafts' worth of its users ([amount] of a user's recipe;
/// several users' added up), and a red wire to each of them; they put what they hold on it, without the craft in hand.
/// Below a craft's worth everything goes to the user; above it the two share, and the user's inserter still fills it.
/// Wires go hop by hop within reach through inserters and belts around the maker that have no condition and no wire
/// yet.
///
/// Only an exit that is nothing else (as [add_overflow_last]), with no condition and no wire yet, on a machine with
/// another output inserter that can carry the item into a machine using it; a user with a condition or a wire of its
/// own is left alone, and so is an exit out of wire reach (a note).
pub fn add_overflow_after_user(
    entities: &[PlacedEntity],
    circuit_wires: &[(usize, usize, i32)],
    outputs: &[OutputSpec],
    stocked: &IndexSet<String>,
    amount: impl Fn(&str, &str) -> Option<i32>,
) -> OverflowWired {
    let sinks: Vec<&OutputSpec> = outputs
        .iter()
        .filter(|o| o.local && !o.bot && !o.fluid && o.sink.is_none() && !stocked.contains(&o.item))
        .collect();
    if sinks.is_empty() {
        return OverflowWired {
            entities: entities.to_vec(),
            circuit_wires: circuit_wires.to_vec(),
            gated: 0,
            notes: Vec::new(),
        };
    }
    let mut x = Exits::new(entities.to_vec());
    let mut wires: Vec<(usize, usize, i32)> = circuit_wires.to_vec();
    let mut wired: HashSet<usize> = HashSet::new();
    for &(a, b, _) in &wires {
        wired.insert(a);
        wired.insert(b);
    }
    let mut notes: Vec<String> = Vec::new();
    // (Between centres, as the validator measures a wire. The game measures between the entities' boxes and reaches a
    // little farther from a big machine: a 6x6 one wires to an inserter 11.5 tiles from its centre, not 12.5.)
    let reach = gc::CIRCUIT_WIRE_REACH;
    let gap = |ents: &[PlacedEntity], a: usize, b: usize| {
        let (p, q) = (&ents[a], &ents[b]);
        hypot(
            p.x as f64 + p.w as f64 / 2.0 - q.x as f64 - q.w as f64 / 2.0,
            p.y as f64 + p.h as f64 / 2.0 - q.y as f64 - q.h as f64 / 2.0,
        )
    };
    let mut gates: Vec<Gate> = Vec::new();
    for o in sinks {
        let Some(chain) = x.chain_to(o.tile) else { continue };
        for i in x.makers_onto(&chain) {
            let e = &x.ents[i];
            if !x.carries(i, &o.item) || e.circuit.is_some() || e.logistic.is_some() || wired.contains(&i) {
                continue;
            }
            let m = x.machine_at[&x.pickup[i]];
            let mut users: Vec<usize> = Vec::new();
            for &j in x.out_of.get(&m).map(|v| v.as_slice()).unwrap_or(&[]) {
                if j == i || !x.carries(j, &o.item) {
                    continue;
                }
                if let Some(&u) = x.machine_at.get(&x.drop[j]) {
                    if !users.contains(&u) {
                        users.push(u);
                    }
                }
            }
            users.retain(|&u| u != m && x.ents[u].recipe.as_deref().and_then(|r| amount(r, &o.item)).is_some());
            if users.is_empty() || users.iter().any(|&u| x.ents[u].circuit.is_some() || wired.contains(&u)) {
                continue;
            }
            let need = users
                .iter()
                .map(|&u| amount(x.ents[u].recipe.as_deref().expect("a recipe"), &o.item).expect("an amount"))
                .sum();
            gates.push(Gate { inserter: i, maker: m, item: o.item.clone(), users, need });
        }
    }
    // (Never a relay: an exit that gets a condition, or a user that reads onto the wire; their networks would join.)
    let reserved: HashSet<usize> = gates.iter().flat_map(|g| g.users.iter().copied().chain([g.inserter])).collect();
    let mut gated = 0;
    for g in &gates {
        let machine = x.ents[g.maker].clone();
        let around = Rect::new(machine.x - 12, machine.y - 12, machine.w + 24, machine.h + 24);
        let relays: Vec<usize> = (0..x.ents.len())
            .filter(|&k| {
                let e = &x.ents[k];
                (e.kind == Kind::Inserter || e.kind == Kind::Belt)
                    && !reserved.contains(&k)
                    && e.circuit.is_none()
                    && !e.read_belt
                    && !wired.contains(&k)
                    && around.contains(e.tile())
            })
            .collect();
        // The wire path of fewest hops from the exit to each user, each hop within reach (Dijkstra over the relays).
        let nodes: Vec<usize> =
            std::iter::once(g.inserter).chain(relays.iter().copied()).chain(g.users.iter().copied()).collect();
        let mut best = vec![f64::MAX; nodes.len()];
        let mut from = vec![-1i64; nodes.len()];
        best[0] = 0.0;
        let mut done = vec![false; nodes.len()];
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
                // (A user: the wire ends there.)
                continue;
            }
            for v in 0..nodes.len() {
                if !done[v] {
                    let d = gap(&x.ents, nodes[u], nodes[v]);
                    if d <= reach + 1e-9 && best[u] + 1.0 + d * 1e-3 < best[v] {
                        best[v] = best[u] + 1.0 + d * 1e-3;
                        from[v] = u as i64;
                    }
                }
            }
        }
        let ends = relays.len() + 1..nodes.len();
        if ends.clone().any(|k| best[k] == f64::MAX) {
            notes.push(format!(
                "{} at {}: the overflow inserter at {} is out of wire reach of the machine using its {}; left open",
                machine.recipe.as_deref().unwrap_or("null"),
                machine.tile(),
                x.ents[g.inserter].tile(),
                g.item
            ));
            continue;
        }
        for end in ends {
            let mut v = end;
            while from[v] >= 0 {
                let f = from[v] as usize;
                let (a, b) = (nodes[f], nodes[v]);
                if !wires.iter().any(|&(p, q, c)| c == gc::WIRE_RED && ((p == a && q == b) || (p == b && q == a))) {
                    wires.push((a.min(b), a.max(b), gc::WIRE_RED));
                }
                wired.insert(a);
                wired.insert(b);
                v = f;
            }
        }
        x.ents[g.inserter].circuit = Some(CircuitCondition::new(g.item.clone(), ">", g.need - 1, false));
        for &u in &g.users {
            x.ents[u].read_contents = true;
        }
        gated += 1;
    }
    if gated > 0 {
        notes.push(format!(
            "{} inserter(s) toward overflow chests work only once the machine beside their maker holds a craft's worth \
             of their item",
            gated
        ));
    }
    OverflowWired { entities: x.ents, circuit_wires: wires, gated, notes }
}
