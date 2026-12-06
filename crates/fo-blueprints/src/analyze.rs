//! Port of tools/blueprints/analyze.py analyze, supported_rates (with simplex_max), fmt and ascii_map: the metrics
//! and layout patterns of one blueprint, for comparing community designs with the optimizer's.
//!
//! What it measures (every machine assumed to run flat out; nothing is simulated):
//! - footprint: the bounding box of all entities (w x h) and the share of its tiles that entities cover;
//! - components: machines by recipe, beacons, belts, undergrounds, splitters, inserters, poles, pipes, other;
//! - throughput: each machine's crafts/s from its crafting speed, its modules and the beacons in reach (2.0 rules:
//!   speed x max(0.2, 1 + sum of effects), each beacon's modules x its distribution effectivity / sqrt(beacons in
//!   reach)), turned into the full-speed rate of every product. "Supported" scales the products down to what the
//!   machines upstream inside the design can feed, so a design with too few gear assemblers shows less than its
//!   science assemblers could make;
//! - per unit: area, machines, beacons, belt tiles, inserters and poles per item/s of the products;
//! - patterns: direct insertion (machine to machine), long-handed reach over a belt, belts served from both sides,
//!   belts that must carry two or more items (a machine with one input belt but several belt-fed ingredients),
//!   outputs dropped together on one belt, splitter-free designs, beacon sharing, chest buffers.

use crate::fmt::{fixed, g, rate, round_str};
use crate::gamedata::{BpData, Effects, Kind};
use crate::grid::{turn, Ent, Grid, DIRS};
use crate::input::version_str;
use fo_core::data::Recipe;
use fo_core::plan::solver::{Options as LpOptions, Program, Status};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What to measure: analyze.py's options.
#[derive(Clone, Debug, Default)]
pub struct AnalyzeOptions {
    /// The products, comma separated (default: what is made and not used inside).
    pub product: Option<String>,
    /// The recipe of furnaces that have none (blueprints leave a furnace's recipe out; the optimizer's record it in
    /// the furnace's tags, which are read first).
    pub furnace_recipe: Option<String>,
    /// Research productivity added to every recipe that allows productivity.
    pub research_prod: f64,
}

/// Layout patterns, counted (the text lines are [Metrics::patterns]).
#[derive(Clone, Debug, Default, Serialize)]
pub struct Patterns {
    /// Inserters from a machine straight into another.
    pub direct_insertion: usize,
    /// Long-handed inserters taking from a belt over another belt (two belts feed one row).
    pub long_over_belt: usize,
    /// Belt lines with inserters on both sides.
    pub two_sided_belts: usize,
    /// Belt lines that must carry two or more items (a machine takes several belt-fed ingredients from one line), and
    /// the items.
    pub multi_item_belts: usize,
    pub multi_item_items: Vec<String>,
    /// Belt lines that machines drop two or more products on, and the products.
    pub mixed_output_belts: usize,
    pub mixed_output_items: Vec<String>,
    /// Belts but no splitter.
    pub no_splitters: bool,
    /// Beacons in reach of a machine on average, and machines a beacon reaches (when there are beacons).
    pub beacons_per_machine: Option<f64>,
    pub machines_per_beacon: Option<f64>,
    /// Inserters from a chest into a machine, and from a machine into a chest.
    pub chest_in: usize,
    pub chest_out: usize,
}

/// Per item/s of the products.
#[derive(Clone, Debug, Serialize)]
pub struct PerItem {
    pub area: f64,
    pub machines: f64,
    pub beacons: f64,
    pub belt_tiles: f64,
    pub inserters: f64,
    pub poles: f64,
}

/// What analyze.py returned, as data. Counts by name keep the order things first appear in the blueprint.
#[derive(Clone, Debug, Serialize)]
pub struct Metrics {
    pub label: String,
    /// The game version the blueprint was made in ("2.0.23"; "?" without one).
    pub version: String,
    /// Bounding box of all entities, w and h.
    #[serde(rename = "box")]
    pub bbox: [i32; 2],
    pub area: i64,
    /// Tiles some entity covers.
    pub covered_tiles: usize,
    /// covered_tiles / area.
    pub density: f64,
    pub entities: usize,
    /// "machine [recipe]" (? for none) -> count, sorted.
    pub machines: IndexMap<String, usize>,
    pub n_machines: usize,
    pub beacons: usize,
    pub machines_in_beacon_reach: usize,
    pub belts: IndexMap<String, usize>,
    pub undergrounds: IndexMap<String, usize>,
    pub splitters: IndexMap<String, usize>,
    /// Belts + undergrounds + 2 per splitter.
    pub belt_tiles: usize,
    pub inserters: IndexMap<String, usize>,
    pub n_inserters: usize,
    pub poles: IndexMap<String, usize>,
    pub n_poles: usize,
    pub pipes: IndexMap<String, usize>,
    pub other: IndexMap<String, usize>,
    /// Machines (by name) without a recipe, or with one the game data does not have.
    pub unknown_recipe: IndexMap<String, usize>,
    /// Products per second with every machine at full speed.
    pub products_full_speed: IndexMap<String, f64>,
    /// Products per second the machines inside can feed (the same share of each).
    pub products_supported: IndexMap<String, f64>,
    /// The recipes whose machines limit the supported rate (when it is below full speed).
    pub bottleneck: Option<String>,
    /// Items from outside per second at the supported rate, by name.
    pub inputs_per_s: IndexMap<String, f64>,
    /// "from->to" -> inserters (machine, belt, chest, none, ...), most first.
    pub inserter_links: IndexMap<String, usize>,
    /// Per item/s of the products (none when nothing is made).
    pub per_item_s: Option<PerItem>,
    pub area_per_machine: Option<f64>,
    pub patterns: Vec<String>,
    pub pattern_counts: Patterns,
}

/// A crafting machine at work: its recipe, crafts per second at full speed, productivity.
#[derive(Clone, Debug)]
struct Craft {
    recipe: String,
    cps: f64,
    prod: f64,
}

fn add(m: &mut IndexMap<String, usize>, k: &str) {
    *m.entry(k.to_string()).or_default() += 1;
}

fn addf(m: &mut IndexMap<String, f64>, k: &str, v: f64) {
    *m.entry(k.to_string()).or_default() += v;
}

/// Items of each product per craft at productivity [prod]: the mean amount times its chance (2.1's independent and
/// shared probabilities), plus the extra fraction; the bonus counts only the part above `ignored_by_productivity`
/// (Kovarex's 40 U-235 given back, an asteroid chunk returned). A product listed twice adds up.
pub fn products_per_craft(r: &Recipe, prod: f64) -> IndexMap<String, f64> {
    let mut out = IndexMap::new();
    for p in &r.products {
        let bonus = (p.mean_amount() - p.ignored_by_productivity.unwrap_or(0.0)).max(0.0) * p.chance();
        addf(&mut out, &p.name, p.expected_amount() + prod * bonus);
    }
    out
}

/// Items of each ingredient per craft.
pub fn ingredients_per_craft(r: &Recipe) -> IndexMap<String, f64> {
    let mut out = IndexMap::new();
    for i in &r.ingredients {
        addf(&mut out, &i.name, i.amount);
    }
    out
}

/// The supported rate (see [supported_rates]).
struct Supported {
    products: IndexMap<String, f64>,
    bottleneck: Option<String>,
    inputs: IndexMap<String, f64>,
}

/// Products scaled by the largest share lambda (at most 1) of their full-speed rate that the machines inside can feed
/// together.
///
/// A small linear program: crafts/s x of every group of machines (one recipe at one productivity), at most what its
/// machines make; for every item made inside, production minus consumption at least lambda times its full-speed rate
/// if it is a product, else at least 0; lambda as large as it gets. Items nothing inside makes are inputs and are not
/// limited. By-products (refinery oils, cracking) are counted exactly, which a walk down from the products gets wrong.
/// Then, at that lambda, the machines are used as little as they can be (each group's share of its capacity, summed),
/// so the inputs are what the products at that rate need, and the recipes still at full capacity are the ones that
/// limit (reported when lambda < 1). analyze.py had no second stage: its simplex stopped at any vertex, so a recipe
/// could sit at full capacity without limiting anything, which is why it left out every recipe making a product, the
/// limiting one too when its product was also used inside.
fn supported_rates(
    data: &BpData,
    targets: &[String],
    made: &IndexMap<String, f64>,
    crafts: &BTreeMap<usize, Craft>,
) -> Supported {
    // Groups of machines with one recipe and one productivity (analyze.py took the first machine's productivity for
    // all machines of a recipe).
    let mut groups: BTreeMap<(String, u64), f64> = BTreeMap::new();
    for c in crafts.values() {
        *groups.entry((c.recipe.clone(), c.prod.to_bits())).or_default() += c.cps;
    }
    let groups: Vec<(String, f64, f64)> = groups.into_iter().map(|((r, p), cap)| (r, f64::from_bits(p), cap)).collect();
    // item -> (group, net items per craft)
    let mut net: IndexMap<String, Vec<(usize, f64)>> = IndexMap::new();
    for (k, (r, prod, _)) in groups.iter().enumerate() {
        let rec = data.recipe(r).expect("a machine's recipe is in the data");
        for (item, a) in products_per_craft(rec, *prod) {
            net.entry(item).or_default().push((k, a));
        }
        for (item, a) in ingredients_per_craft(rec) {
            net.entry(item).or_default().push((k, -a));
        }
    }
    let is_target = |i: &str| targets.iter().any(|t| t == i);
    let mut lp = Program::new();
    let xs: Vec<usize> = groups.iter().map(|(_, _, cap)| lp.add_col(0.0, *cap, 0.0)).collect();
    let lam = lp.add_col(0.0, 1.0, -1.0);
    for (item, coefs) in &net {
        let m = made.get(item).copied().unwrap_or(0.0);
        if m <= 0.0 {
            continue;
        }
        let mut row: Vec<(usize, f64)> = coefs.iter().map(|&(k, a)| (xs[k], a)).collect();
        if is_target(item) {
            row.push((lam, -m));
        }
        lp.add_row(0.0, f64::INFINITY, row);
    }
    let first = lp.solve(&LpOptions::default());
    let (lambda, mut x) = if first.status == Status::Optimal {
        (first.value(lam).clamp(0.0, 1.0), xs.iter().map(|&c| first.value(c)).collect::<Vec<_>>())
    } else {
        (0.0, vec![0.0; xs.len()])
    };
    // At that lambda, the least use of the machines (should the solver find no solution there, the first one's).
    if first.status == Status::Optimal {
        lp.set_bounds(lam, lambda, 1.0);
        lp.set_cost(lam, 0.0);
        for (k, (_, _, cap)) in groups.iter().enumerate() {
            if *cap > 0.0 {
                lp.set_cost(xs[k], 1.0 / cap);
            }
        }
        let second = lp.solve(&LpOptions::default());
        if second.status == Status::Optimal {
            x = xs.iter().map(|&c| second.value(c)).collect();
        }
    }
    let mut limits: BTreeSet<&str> = BTreeSet::new();
    if lambda < 1.0 - 1e-6 {
        let mut at_cap: BTreeMap<&str, bool> = BTreeMap::new();
        for (k, (r, _, cap)) in groups.iter().enumerate() {
            let full = *cap > 0.0 && x[k] >= cap * (1.0 - 1e-6);
            let e = at_cap.entry(r.as_str()).or_insert(true);
            *e = *e && full;
        }
        limits.extend(at_cap.into_iter().filter(|(_, full)| *full).map(|(r, _)| r));
    }
    let mut inputs: BTreeMap<String, f64> = BTreeMap::new();
    for (item, coefs) in &net {
        if made.get(item).copied().unwrap_or(0.0) == 0.0 {
            let used: f64 = -coefs.iter().map(|&(k, a)| a * x[k]).sum::<f64>();
            if used > 1e-9 {
                inputs.insert(item.clone(), used);
            }
        }
    }
    Supported {
        products: targets.iter().map(|t| (t.clone(), made.get(t).copied().unwrap_or(0.0) * lambda)).collect(),
        bottleneck: if limits.is_empty() { None } else { Some(limits.into_iter().collect::<Vec<_>>().join(", ")) },
        inputs: inputs.into_iter().collect(),
    }
}

/// An inserter's pickup and drop tiles.
fn reach_of(ins: &Ent, data: &BpData) -> ((i32, i32), (i32, i32)) {
    let (p, d) = data.inserter_reach(&ins.name);
    let (p, d) = (turn(p, ins.dir), turn(d, ins.dir));
    ((ins.x + p.0, ins.y + p.1), (ins.x + d.0, ins.y + d.1))
}

/// Each inserter's pickup and drop tiles, and the unit step from it towards its pickup.
pub fn inserter_tiles(ins: &Ent, data: &BpData) -> ((i32, i32), (i32, i32), (i32, i32)) {
    let (src, dst) = reach_of(ins, data);
    let unit = ((src.0 - ins.x).signum(), (src.1 - ins.y).signum());
    (src, dst, unit)
}

/// The crafts/s, at full speed, and productivity of a crafting machine: its speed at its quality, its own and its
/// recipe's effects, its modules and the beacons in reach ([beacons]).
fn craft_of(m: &Ent, data: &BpData, beacons: &[&Ent], research_prod: f64) -> Option<Craft> {
    let rname = m.recipe.as_ref()?;
    let r = data.recipe(rname)?;
    if r.energy <= 0.0 {
        return None;
    }
    let ent = data.root.entities.get(&m.name);
    let speed = ent
        .and_then(|e| e.crafting_speed())
        .and_then(|cs| cs.get(&m.quality).or_else(|| cs.get("normal")).copied())
        .unwrap_or(1.0);
    let base = ent.and_then(|e| match e {
        fo_core::data::Entity::Furnace(x) | fo_core::data::Entity::AssemblingMachine(x) => Some(&x.effect_receiver),
        fo_core::data::Entity::RocketSilo(x) => Some(&x.effect_receiver),
        _ => None,
    });
    let mut eff = Effects {
        speed: base.and_then(|b| b.base_effect.get("speed").copied()).unwrap_or(0.0),
        productivity: base.and_then(|b| b.base_effect.get("productivity").copied()).unwrap_or(0.0),
    };
    for (module, q) in &m.modules {
        eff.add(data.module_effects(module, q), 1.0);
    }
    if !beacons.is_empty() {
        let share = 1.0 / (beacons.len() as f64).sqrt();
        for b in beacons {
            let be = data.root.entities.get(&b.name).and_then(|e| e.as_beacon());
            let level = data.quality_level(&b.quality) as f64;
            let de = be.map_or(1.5, |x| x.distribution_effectivity)
                + be.map_or(0.2, |x| x.distribution_effectivity_bonus_per_quality_level) * level;
            for (module, q) in &b.modules {
                eff.add(data.module_effects(module, q), de * share);
            }
        }
    }
    let allowed = r.allowed_effects;
    let prod = if allowed.productivity {
        (eff.productivity + research_prod).max(0.0).min(r.maximum_productivity as f64)
    } else {
        0.0
    };
    let sp = if allowed.speed { (1.0 + eff.speed).max(0.2) } else { 1.0 };
    Some(Craft { recipe: rname.clone(), cps: speed * sp / r.energy, prod })
}

/// The metrics of blueprint [bp] (the object under "blueprint").
pub fn analyze(bp: &Value, data: &BpData, o: &AnalyzeOptions) -> Metrics {
    let grid = Grid::new(bp, data, o.furnace_recipe.as_deref());
    let ents = &grid.ents;
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for e in ents {
        x0 = x0.min(e.x);
        y0 = y0.min(e.y);
        x1 = x1.max(e.x + e.w);
        y1 = y1.max(e.y + e.h);
    }
    let (w, h) = if ents.is_empty() { (0, 0) } else { (x1 - x0, y1 - y0) };
    let area = w as i64 * h as i64;
    let covered = grid.at.len();

    let machines: Vec<&Ent> = ents.iter().filter(|e| e.kind.is_machine()).collect();
    let beacons: Vec<&Ent> = ents.iter().filter(|e| e.kind == Kind::Beacon).collect();
    let inserters: Vec<&Ent> = ents.iter().filter(|e| e.kind == Kind::Inserter).collect();
    let any_belts = ents.iter().any(|e| e.kind.is_belt());

    // Beacons in reach of each machine.
    let mut in_reach: HashMap<usize, Vec<&Ent>> = HashMap::new();
    let mut served: usize = 0;
    for b in &beacons {
        let reach = data.root.entities.get(&b.name).and_then(|e| e.as_beacon()).map(|x| &x.supply_area_distance);
        let r = reach.and_then(|s| s.get(&b.quality).or_else(|| s.get("normal")).copied()).unwrap_or(3);
        let (bx0, by0, bx1, by1) = (b.x - r, b.y - r, b.x + b.w + r, b.y + b.h + r);
        for m in &machines {
            if m.x < bx1 && m.x + m.w > bx0 && m.y < by1 && m.y + m.h > by0 {
                in_reach.entry(m.i).or_default().push(b);
                served += 1;
            }
        }
    }

    // Crafts per second of every machine.
    let mut crafts: BTreeMap<usize, Craft> = BTreeMap::new();
    let mut unknown_recipe: IndexMap<String, usize> = IndexMap::new();
    for m in &machines {
        let bs = in_reach.get(&m.i).map(|v| v.as_slice()).unwrap_or(&[]);
        match craft_of(m, data, bs, o.research_prod) {
            Some(c) => {
                crafts.insert(m.i, c);
            }
            None => add(&mut unknown_recipe, &m.name),
        }
    }

    // Full-speed production and consumption per item (in the order machines and products come).
    let mut made: IndexMap<String, f64> = IndexMap::new();
    let mut used: IndexMap<String, f64> = IndexMap::new();
    for c in crafts.values() {
        let r = data.recipe(&c.recipe).expect("crafts have known recipes");
        for (item, a) in products_per_craft(r, c.prod) {
            addf(&mut made, &item, c.cps * a);
        }
        for (item, a) in ingredients_per_craft(r) {
            addf(&mut used, &item, c.cps * a);
        }
    }

    // Products: given, or everything made and not used inside.
    let targets: Vec<String> = match &o.product {
        Some(p) => p.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        None => made
            .iter()
            .filter(|(i, &v)| {
                let u = used.get(*i).copied().unwrap_or(0.0);
                v > u + 1e-9 && u == 0.0
            })
            .map(|(i, _)| i.clone())
            .collect(),
    };
    let sup = supported_rates(data, &targets, &made, &crafts);

    // Inserter links.
    let lines = grid.belt_lines(data);
    let mut links: IndexMap<String, usize> = IndexMap::new();
    let mut pat = Patterns::default();
    let mut pick_lines: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new(); // machine -> belt lines it picks from
    let mut drop_items: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new(); // belt line -> items dropped on it
    let mut di_items: HashMap<usize, BTreeSet<String>> = HashMap::new(); // machine -> items it gets by direct insertion
    let mut tap_sides: BTreeMap<usize, BTreeSet<(i32, i32)>> = BTreeMap::new(); // belt line -> inserter-to-belt steps
    let link_name = |e: Option<&Ent>| e.map_or("none", |e| e.kind.link_name());
    let solid_products = |m: &Ent| -> Vec<String> {
        crafts
            .get(&m.i)
            .and_then(|c| data.recipe(&c.recipe))
            .map_or(vec![], |r| r.products.iter().filter(|p| !data.is_fluid(&p.name)).map(|p| p.name.clone()).collect())
    };
    for ins in &inserters {
        let (s, d, unit) = inserter_tiles(ins, data);
        let (src, dst) = (grid.at(s), grid.at(d));
        let (sk, dk) = (link_name(src), link_name(dst));
        add(&mut links, &format!("{sk}->{dk}"));
        let reach = (s.0 - ins.x).abs().max((s.1 - ins.y).abs());
        if reach >= 2 && sk == "belt" && link_name(grid.at((ins.x + unit.0, ins.y + unit.1))) == "belt" {
            pat.long_over_belt += 1;
        }
        match (src, dst) {
            (Some(a), Some(b)) if sk == "machine" && dk == "machine" => {
                pat.direct_insertion += 1;
                if let Some(c) = crafts.get(&a.i) {
                    let r = data.recipe(&c.recipe).expect("known recipe");
                    di_items.entry(b.i).or_default().extend(r.products.iter().map(|p| p.name.clone()));
                }
            }
            (Some(a), Some(b)) if sk == "belt" && dk == "machine" => {
                let line = lines[&a.i];
                pick_lines.entry(b.i).or_default().insert(line);
                tap_sides.entry(line).or_default().insert(unit);
            }
            (Some(a), Some(b)) if sk == "machine" && dk == "belt" => {
                let line = lines[&b.i];
                let to_belt = ((d.0 - ins.x).signum(), (d.1 - ins.y).signum());
                tap_sides.entry(line).or_default().insert(to_belt);
                drop_items.entry(line).or_default().extend(solid_products(a));
            }
            _ => {}
        }
    }

    // Belt lines that carry two items: a machine fed by one line with 2+ belt-fed solid ingredients.
    let mut multi: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (mi, ls) in &pick_lines {
        let Some(c) = crafts.get(mi) else { continue };
        if ls.len() != 1 {
            continue;
        }
        let r = data.recipe(&c.recipe).expect("known recipe");
        let di = di_items.get(mi);
        let need: BTreeSet<String> = r
            .ingredients
            .iter()
            .filter(|g| !g.is_fluid() && !data.is_fluid(&g.name))
            .map(|g| g.name.clone())
            .filter(|n| !di.is_some_and(|d| d.contains(n)))
            .collect();
        if need.len() >= 2 {
            multi.entry(*ls.first().expect("one line")).or_default().extend(need);
        }
    }
    let mixed: Vec<&BTreeSet<String>> = drop_items.values().filter(|s| s.len() >= 2).collect();
    pat.two_sided_belts = tap_sides.values().filter(|s| s.iter().any(|&(a, b)| s.contains(&(-a, -b)))).count();
    pat.multi_item_belts = multi.len();
    pat.multi_item_items = multi.values().flatten().cloned().collect::<BTreeSet<_>>().into_iter().collect();
    pat.mixed_output_belts = mixed.len();
    pat.mixed_output_items = mixed.iter().copied().flatten().cloned().collect::<BTreeSet<_>>().into_iter().collect();

    let mut belts = IndexMap::new();
    let mut ugs = IndexMap::new();
    let mut splitters = IndexMap::new();
    let mut ins_c = IndexMap::new();
    let mut poles = IndexMap::new();
    let mut pipes = IndexMap::new();
    let mut other = IndexMap::new();
    for e in ents {
        match e.kind {
            Kind::Belt => add(&mut belts, &e.name),
            Kind::Underground => add(&mut ugs, &e.name),
            Kind::Splitter => add(&mut splitters, &e.name),
            Kind::Inserter => add(&mut ins_c, &e.name),
            Kind::Pole => add(&mut poles, &e.name),
            Kind::Pipe | Kind::PipeToGround => add(&mut pipes, &e.name),
            Kind::Beacon => {}
            k if k.is_machine() => {}
            _ => add(&mut other, &e.name),
        }
    }
    let mut mach: BTreeMap<(String, String), usize> = BTreeMap::new();
    for m in &machines {
        *mach.entry((m.name.clone(), m.recipe.clone().unwrap_or_else(|| "?".into()))).or_default() += 1;
    }
    let sum = |m: &IndexMap<String, usize>| m.values().sum::<usize>();
    let n_belt_tiles = sum(&belts) + sum(&ugs) + 2 * sum(&splitters);
    let n_poles = sum(&poles);

    let total_items: f64 = targets.iter().filter(|t| !data.is_fluid(t)).map(|t| sup.products[t.as_str()]).sum();
    let total_fluid: f64 = targets.iter().filter(|t| data.is_fluid(t)).map(|t| sup.products[t.as_str()]).sum();
    let per = if total_items != 0.0 { total_items } else { total_fluid };

    let in_beacon_reach = machines.iter().filter(|m| in_reach.contains_key(&m.i)).count();
    pat.no_splitters = splitters.is_empty() && any_belts;
    if !beacons.is_empty() {
        let reached: usize = machines.iter().map(|m| in_reach.get(&m.i).map_or(0, |v| v.len())).sum();
        pat.beacons_per_machine = Some(reached as f64 / machines.len().max(1) as f64);
        pat.machines_per_beacon = Some(served as f64 / beacons.len() as f64);
    }
    pat.chest_in = links.get("chest->machine").copied().unwrap_or(0);
    pat.chest_out = links.get("machine->chest").copied().unwrap_or(0);

    // Most common first, ties in the order first seen.
    let mut link_list: Vec<(String, usize)> = links.into_iter().collect();
    link_list.sort_by_key(|l| std::cmp::Reverse(l.1));

    let label = bp.get("label").and_then(|l| l.as_str()).unwrap_or("").to_string();
    let mut m = Metrics {
        label,
        version: version_str(bp),
        bbox: [w, h],
        area,
        covered_tiles: covered,
        density: if area > 0 { covered as f64 / area as f64 } else { 0.0 },
        entities: ents.len(),
        machines: mach.into_iter().map(|((n, r), c)| (format!("{n} [{r}]"), c)).collect(),
        n_machines: machines.len(),
        beacons: beacons.len(),
        machines_in_beacon_reach: in_beacon_reach,
        belts,
        undergrounds: ugs,
        splitters,
        belt_tiles: n_belt_tiles,
        n_inserters: inserters.len(),
        inserters: ins_c,
        poles,
        n_poles,
        pipes,
        other,
        unknown_recipe,
        products_full_speed: targets.iter().map(|t| (t.clone(), made.get(t).copied().unwrap_or(0.0))).collect(),
        products_supported: sup.products,
        bottleneck: sup.bottleneck,
        inputs_per_s: sup.inputs,
        inserter_links: link_list.into_iter().collect(),
        per_item_s: (per > 0.0).then(|| PerItem {
            area: area as f64 / per,
            machines: machines.len() as f64 / per,
            beacons: beacons.len() as f64 / per,
            belt_tiles: n_belt_tiles as f64 / per,
            inserters: inserters.len() as f64 / per,
            poles: n_poles as f64 / per,
        }),
        area_per_machine: (!machines.is_empty()).then(|| area as f64 / machines.len() as f64),
        patterns: vec![],
        pattern_counts: pat,
    };
    m.patterns = pattern_lines(&m);
    m
}

/// The patterns as analyze.py worded them.
fn pattern_lines(m: &Metrics) -> Vec<String> {
    let p = &m.pattern_counts;
    let mut out = vec![];
    if p.direct_insertion > 0 {
        out.push(format!("direct insertion: {} machine-to-machine inserters", p.direct_insertion));
    }
    if p.long_over_belt > 0 {
        out.push(format!("long-handed over a belt: {} (two belts feed one row)", p.long_over_belt));
    }
    if p.two_sided_belts > 0 {
        out.push(format!(
            "belts tapped from both sides: {} belt lines serve machines on both sides",
            p.two_sided_belts
        ));
    }
    if p.multi_item_belts > 0 {
        out.push(format!("belts carrying 2+ items: {} ({})", p.multi_item_belts, p.multi_item_items.join(", ")));
    }
    if p.mixed_output_belts > 0 {
        out.push(format!("outputs merged on one belt: {} ({})", p.mixed_output_belts, p.mixed_output_items.join(", ")));
    }
    if p.no_splitters {
        out.push("no splitters".into());
    }
    if let (Some(b), Some(mm)) = (p.beacons_per_machine, p.machines_per_beacon) {
        out.push(format!("beacons: {} per machine, each reaches {} machines", fixed(b, 1), fixed(mm, 1)));
    }
    if p.chest_in > 0 || p.chest_out > 0 {
        out.push(format!("chest buffers: {} in, {} out", p.chest_in, p.chest_out));
    }
    out
}

/// "(3 transport-belt, 1 fast-transport-belt)", or "" for none.
fn counts(c: &IndexMap<String, usize>) -> String {
    if c.is_empty() {
        return String::new();
    }
    format!("({})", c.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", "))
}

/// The metrics as analyze.py printed them.
pub fn text(m: &Metrics) -> String {
    let mut l = vec![];
    let [w, h] = m.bbox;
    l.push(format!("{}  (game {})", if m.label.is_empty() { "(no label)" } else { &m.label }, m.version));
    l.push(format!(
        "  box {w} x {h} = {} tiles, {}% covered, {} entities",
        m.area,
        fixed(m.density * 100.0, 0),
        m.entities
    ));
    l.push(format!(
        "  machines {}: {}",
        m.n_machines,
        m.machines.iter().map(|(k, c)| format!("{c} {k}")).collect::<Vec<_>>().join(", ")
    ));
    if m.beacons > 0 {
        l.push(format!("  beacons {} ({} machines in reach)", m.beacons, m.machines_in_beacon_reach));
    }
    let sum = |c: &IndexMap<String, usize>| c.values().sum::<usize>();
    l.push(format!(
        "  belts {} {}, undergrounds {}, splitters {} -> {} belt tiles",
        sum(&m.belts),
        counts(&m.belts),
        sum(&m.undergrounds),
        sum(&m.splitters),
        m.belt_tiles
    ));
    l.push(format!("  inserters {} {}; poles {} {}", m.n_inserters, counts(&m.inserters), m.n_poles, counts(&m.poles)));
    if !m.pipes.is_empty() {
        l.push(format!("  pipes {}", counts(&m.pipes)));
    }
    if !m.other.is_empty() {
        l.push(format!("  other {}", counts(&m.other)));
    }
    if !m.unknown_recipe.is_empty() {
        l.push(format!(
            "  no recipe (or one the data lacks): {} (furnaces: pass --furnace-recipe)",
            counts(&m.unknown_recipe)
        ));
    }
    let rates = |r: &IndexMap<String, f64>| r.iter().map(|(k, v)| format!("{k} {}", rate(*v, 4))).collect::<Vec<_>>();
    l.push(format!("  products/s full speed: {}", rates(&m.products_full_speed).join(", ")));
    l.push(format!(
        "  products/s supported:  {}{}",
        rates(&m.products_supported).join(", "),
        m.bottleneck.as_ref().map_or(String::new(), |b| format!("  (limited by {b})"))
    ));
    if !m.inputs_per_s.is_empty() {
        l.push(format!(
            "  inputs/s: {}",
            m.inputs_per_s.iter().map(|(k, v)| format!("{k} {}", rate(*v, 3))).collect::<Vec<_>>().join(", ")
        ));
    }
    if let Some(p) = &m.per_item_s {
        l.push(format!(
            "  per item/s: {} tiles, {} machines, {} beacons, {} belt tiles, {} inserters, {} poles",
            round_str(p.area, 2),
            round_str(p.machines, 3),
            round_str(p.beacons, 3),
            round_str(p.belt_tiles, 2),
            round_str(p.inserters, 2),
            round_str(p.poles, 2)
        ));
    }
    if let Some(a) = m.area_per_machine.filter(|a| *a != 0.0) {
        l.push(format!("  {} tiles per machine", round_str(a, 1)));
    }
    l.push(format!(
        "  inserters: {}",
        m.inserter_links.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
    ));
    for p in &m.patterns {
        l.push(format!("  * {p}"));
    }
    // (No blank at a line's end: analyze.py left one after "poles 0" when there were none.)
    l.iter().map(|x| x.trim_end()).collect::<Vec<_>>().join("\n")
}

/// One character per tile: machines by a letter per recipe, beacons #, belts by their arrow, undergrounds u/U
/// (entrance/exit), splitters S, inserters i (long l, fast f, bulk or stack k), poles +, pipes =, chests C, other ?.
/// A header line says where the map starts and what the letters are.
pub fn ascii_map(bp: &Value, data: &BpData) -> String {
    let grid = Grid::new(bp, data, None);
    let ents = &grid.ents;
    if ents.is_empty() {
        return String::new();
    }
    let x0 = ents.iter().map(|e| e.x).min().expect("entities");
    let y0 = ents.iter().map(|e| e.y).min().expect("entities");
    let x1 = ents.iter().map(|e| e.x + e.w).max().expect("entities");
    let y1 = ents.iter().map(|e| e.y + e.h).max().expect("entities");
    let mut rows = vec![vec![' '; (x1 - x0) as usize]; (y1 - y0) as usize];
    const LETTERS: &[u8] = b"ABCDEFGHJKMNOPQRTVWXYZ";
    let mut letters: IndexSet<String> = IndexSet::new();
    for e in ents {
        let ch = match e.kind {
            k if k.is_machine() => {
                let r = e.recipe.clone().unwrap_or_else(|| e.name.clone());
                let (i, _) = letters.insert_full(r);
                LETTERS[i % LETTERS.len()] as char
            }
            Kind::Beacon => '#',
            Kind::Belt => ['^', '>', 'v', '<'][e.dir],
            Kind::Underground => {
                if e.is_ug_in() {
                    'u'
                } else {
                    'U'
                }
            }
            Kind::Splitter => 'S',
            Kind::Inserter => {
                if e.name.contains("long") {
                    'l'
                } else if e.name.contains("fast") {
                    'f'
                } else if e.name.contains("bulk") || e.name.contains("stack") {
                    'k'
                } else {
                    'i'
                }
            }
            Kind::Pole => '+',
            Kind::Pipe | Kind::PipeToGround => '=',
            Kind::Chest => 'C',
            _ => '?',
        };
        for (tx, ty) in e.tiles() {
            rows[(ty - y0) as usize][(tx - x0) as usize] = ch;
        }
    }
    let legend: Vec<String> =
        letters.iter().enumerate().map(|(i, r)| format!("{}={r}", LETTERS[i % LETTERS.len()] as char)).collect();
    let head = format!(
        "origin ({x0},{y0}); {}; # beacon, ^>v< belt, u/U underground in/out, S splitter, i/l/f/k inserter \
         (plain/long/fast/bulk), + pole, = pipe, C chest",
        legend.join(", ")
    );
    let body: Vec<String> = rows.iter().map(|r| r.iter().collect::<String>().trim_end().to_string()).collect();
    format!("{head}\n{}", body.join("\n"))
}

/// The full-speed products' rates, rounded as the reports show them ("automation-science-pack 0.5").
pub fn rates_line(r: &IndexMap<String, f64>) -> String {
    r.iter().map(|(k, v)| format!("{k} {}", g(*v))).collect::<Vec<_>>().join(", ")
}

/// Directions N E S W as unit steps (re-exported for the test copy).
pub const STEPS: [(i32, i32); 4] = DIRS;
