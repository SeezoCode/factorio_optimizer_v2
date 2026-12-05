//! Port of src/main/kotlin/blocks/Templates.kt: ready-made layouts ("templates") for simple blocks.
//!
//! Ready-made layouts ("templates") for simple blocks, offered next to the searched ones: the floorplan (or a
//! single block's search) uses one only where it packs better, so nothing is forced. Each is validated like any
//! searched layout before it is offered.
//!
//! The machine column: single-recipe blocks of machines of any size with one to four solid ingredients (fuel counts),
//! at most one fluid ingredient and one item product, such as smelting, gears, circuits, science packs, engines,
//! plastic or casting. Machines stand in two columns (or one), a belt or two down the middle, in one of three styles
//! (mw is the machine's width):
//!
//! ```text
//! narrow (2 mw + 4):  |machine|in, out, pole|A|B|in, out, pole|machine|
//! split  (2 mw + 7):  |B1|out|machine|in|A|in|machine|out|B2|
//! wide   (2 mw + 8):  |B1|out|machine|in, in|A1|A2|in, in|machine|out|B2|
//! ```
//!
//! Narrow: belt A carries the ingredients (two of them a lane each), belt B the product; each machine reaches the
//! farther of the two with long-handed inserters. Split (a classic smelting column): A down the middle, the products
//! out of each machine's other side onto an outer belt (a lane each); short inserters only, so it suits fast machines
//! that outrun long-handed inserters, and small machines whose sides have no room for a pole beside two inserters.
//! Wide: three or four ingredients (or two that each fill more than a lane) on two belts down the middle, each machine
//! taking from the nearer with short inserters and from the farther with long-handed ones.
//!
//! A machine gets as many inserters per belt as its rates need, as long as they fit along its side; its side's other
//! tiles take poles (a machine whose sides have no tile left gets a row more for them). Machines are stacked a
//! machine's height apart.
//!
//! When one column's belts would overflow (or the block is large), two columns stand side by side (a double column),
//! sharing their outer product belt or the beacons between them; the planner keeps a recipe's blocks within what a
//! double column carries (see [column_recipes]). Small blocks are also offered as a one-sided column (machines on one
//! side of the belts only).
//!
//! A fluid ingredient comes in a pipe down each column's outer side (narrow style, or a casting column with only the
//! product belt between the machines when the fluid is all they take): the machines turned so that their used fluid
//! inputs face it, pipe-to-ground pairs passing connections the recipe does not use, the header piping the fluid from
//! its port to the top of each pipe column.
//!
//! Short headers above and below the column run the port belts to whichever sides of the block the ports are on (a
//! small belt search, undergrounds included). A belt of two ingredients gets them sideloaded from either side of the
//! belt just above its head, so each lands on a lane of its own whatever lanes it came on; so does a belt of one fed by
//! two ports. Further input ports merge into their item's belt through splitters; an item that feeds more belts than
//! it has ports branches off through splitters to the others. More product ports branch off through splitters, and
//! product belts without a port of their own meet the others by a splitter or a sideload. What the machines leave of
//! an ingredient passes on through its output port: out of the end of a belt it has to itself, or branched off its
//! input belt by a splitter.
//!
//! (Kotlin's `object Templates`: its functions are this module's. Its routing state, kept by closures inside
//! `tryColumn`, is the [Column] struct here; lanes are indices into its arena, where Kotlin compared them by identity.)

use crate::blocks::rotate::{turn_layout, turned};
use crate::config::RunConfiguration;
use crate::data::game_constants::{self as gc, game, GameTables};
use crate::data::RootData;
use crate::geom::{Dir, Kind, Layout, PlacedEntity, Tile};
use crate::place::{connections, connections_of, PlacedMachine, Placement};
use crate::plan::modules::{machine_modules, needs_modules};
use crate::plan::{beacon_need, beacon_spec, in_beacon_range, inserter_rate, BeaconSpec, MachineInstance, ProductionPlan, Role};
use crate::power::place_poles;
use crate::route::port_ends::with_port_ends;
use crate::route::spoilage::spoil_prone;
use crate::search::trial::{score, validation_spec, TrialResult};
use crate::util::fmt::fixed;
use crate::util::jhash::{JMap, JSet};
use crate::util::{jmax, jmin, ksum};
use crate::validate::{validate, OutputSpec, SourceSpec};
use indexmap::IndexMap;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::hash::Hash;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

const LONG: &str = "long-handed-inserter";

fn debug() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("TEMPLATE_DEBUG").is_some())
}
fn timing() -> bool {
    static T: OnceLock<bool> = OnceLock::new();
    *T.get_or_init(|| std::env::var_os("TEMPLATE_TIMING").is_some())
}
static TRIES: AtomicU64 = AtomicU64::new(0);
static ROUTED: AtomicU64 = AtomicU64::new(0);
static VALIDATED: AtomicU64 = AtomicU64::new(0);

/// Most ingredients a column takes: two belts of two lanes.
pub const MAX_INGREDIENTS: usize = 4;
/// Most columns side by side in one block.
pub const MAX_MODULES: i32 = 2;
/// Most machines a one-sided column is offered for.
const ONE_SIDED_MAX: usize = 6;
/// Fewest machines a double column is offered for when a single one fits.
const DOUBLE_MIN: usize = 10;

/// A machine a machine column can hold: one to four solid ingredients (fuel counts), one item product, and at most
/// one fluid ingredient (none: casting needs only the fluid), no fluid product.
pub fn column_machine(m: &MachineInstance) -> bool {
    let fluid_in: HashSet<&String> = m.fluid_in.keys().collect();
    let fluid_demand: HashSet<&String> = m.fluid_demand.keys().collect();
    let min_ingredients = if m.fluid_demand.is_empty() { 1 } else { 0 };
    (2..=6).contains(&m.w)
        && (2..=6).contains(&m.h)
        && m.machine != "recycler"
        && m.needs_fluid.as_ref().is_none_or(|f| m.fluid_demand.contains_key(f))
        && m.fluid_out.is_empty()
        && m.fluid_demand.len() <= 1
        && fluid_in == fluid_demand
        && (min_ingredients..=MAX_INGREDIENTS).contains(&m.demand.len())
        && {
            let products = m.item_products();
            products.len() == 1 && !m.demand.contains_key(products.keys().next().unwrap())
        }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Style {
    Narrow,
    Split,
    Wide,
    /// No ingredient belt (the machines take only a fluid): |pipe|machine|out|B|out|machine|pipe|.
    Cast,
}

impl Style {
    /// Kotlin's `Style.entries`.
    const ENTRIES: [Style; 4] = [Style::Narrow, Style::Split, Style::Wide, Style::Cast];

    fn label(self) -> &'static str {
        match self {
            Style::Narrow => "machine column",
            Style::Split => "split machine column",
            Style::Wide => "wide machine column",
            Style::Cast => "casting column",
        }
    }
}

/// A machine turned ([Orient::rot] quarter turns, [Orient::mirror]ed) so that its used fluid input faces the pipe
/// outside it: the rows (from its top) of the used and the unused connections on that side; none on its top or bottom.
#[derive(Clone, Debug)]
struct Orient {
    rot: i32,
    mirror: bool,
    used: Vec<i32>,
    unused: Vec<i32>,
}

/// How [m] turns so that its fluid comes in on side [outer] only, or none.
fn orient(g: &GameTables, m: &MachineInstance, outer: Dir) -> Option<Orient> {
    for rot in 0..=3 {
        for mirror in [false, true] {
            let cs = connections_of(g, &m.machine, m.w, m.h, &m.fluid_in, &m.fluid_out, 0, 0, rot, mirror);
            if cs.iter().all(|c| c.fluid.is_none()) || cs.iter().any(|c| c.fluid.is_some() && c.side != outer) {
                continue;
            }
            // Stacked machines touch at their tops and bottoms: no connection there.
            if cs.iter().any(|c| c.side == Dir::N || c.side == Dir::S) {
                continue;
            }
            let mut used: Vec<i32> = cs.iter().filter(|c| c.fluid.is_some()).map(|c| c.tile.y).collect();
            used.sort();
            let mut unused: Vec<i32> =
                cs.iter().filter(|c| c.fluid.is_none() && c.side == outer).map(|c| c.tile.y).collect();
            unused.sort();
            return Some(Orient { rot, mirror, used, unused });
        }
    }
    None
}

/// An inserter beside a machine: [Ins::group] the ingredient group it takes from ([Design::belts]), -1 for one
/// putting out the product.
#[derive(Clone, Debug)]
struct Ins {
    name: String,
    group: i32,
}

fn ins_list(k: i32, name: &str, group: i32) -> Vec<Ins> {
    assert!(k >= 0, "Negative size: {k}");
    (0..k).map(|_| Ins { name: name.to_string(), group }).collect()
}

/// A machine's inserters in slot order on its inner track (between it and the middle belts) and its outer track
/// (split and wide). [r_a]: narrow, how far belt A is from the track (1 next to it, 2 beyond B); [near]: wide, the
/// group on the nearer middle belt.
#[allow(clippy::too_many_arguments)]
fn side_ins(
    style: Style,
    si: &str,
    so: &str,
    in_c: &dyn Fn(i32, i32) -> i32,
    out_c: &dyn Fn(i32) -> i32,
    r_a: i32,
    near: i32,
) -> (Vec<Ins>, Vec<Ins>) {
    match style {
        Style::Narrow => {
            let mut a = ins_list(in_c(0, r_a), if r_a == 1 { si } else { LONG }, 0);
            a.extend(ins_list(out_c(3 - r_a), if r_a == 2 { so } else { LONG }, -1));
            (a, vec![])
        }
        Style::Split => (ins_list(in_c(0, 1), si, 0), ins_list(out_c(1), so, -1)),
        Style::Wide => {
            let mut a = ins_list(in_c(near, 1), si, near);
            a.extend(ins_list(in_c(1 - near, 2), LONG, 1 - near));
            (a, ins_list(out_c(1), so, -1))
        }
        Style::Cast => (ins_list(out_c(1), so, -1), vec![]),
    }
}

/// The sides a style's machines can have: (r_a, near) as in [side_ins].
fn side_configs(style: Style) -> &'static [(i32, i32)] {
    match style {
        Style::Narrow => &[(1, 0), (2, 0)],
        Style::Split => &[(1, 0)],
        Style::Wide => &[(0, 0), (0, 1)],
        Style::Cast => &[(1, 0)],
    }
}

/// Inputs are picked from belts, outputs dropped onto them.
fn count(g: &GameTables, config: &RunConfiguration, rate: f64, ins: &str, from_belt: bool) -> i32 {
    1.max((rate / inserter_rate(g, ins, config, from_belt, !from_belt) - 1e-9).ceil() as i32)
}

/// How a column holds a recipe: its style, how many columns side by side ([Design::modules]) and whether machines
/// stand on one side of the belts only, the ingredient groups on its middle belts (one per belt; two items on a belt
/// ride a lane each), the machines' size and rows per machine, and their inserters.
///
/// (Kotlin's `inC` and `outC` lambdas are [Design::in_c] and [Design::out_c]: the same counts from the same needs.)
#[derive(Clone, Debug)]
struct Design {
    style: Style,
    modules: i32,
    one_sided: bool,
    belts: Vec<Vec<String>>,
    mw: i32,
    mh: i32,
    unit: i32,
    short_in: String,
    short_out: String,
    /// What a machine needs at most of each belt group, and puts out at most (what [Design::in_c] and [Design::out_c]
    /// count inserters for).
    needs: Vec<f64>,
    max_out: f64,
    /// The fluid ingredient (piped along each column's outer side), and how the left and right machines turn for it.
    fluid: Option<String>,
    orients: Vec<Orient>,
}

impl Design {
    fn sides_per(&self) -> i32 {
        if self.one_sided {
            1
        } else {
            2
        }
    }
    /// Pipe columns: one outside each column of machines that takes a fluid.
    fn pipes(&self) -> i32 {
        if self.fluid.is_none() {
            0
        } else {
            self.sides_per()
        }
    }
    fn units(&self, n: i32) -> i32 {
        (n + self.modules * self.sides_per() - 1) / (self.modules * self.sides_per())
    }
    fn module_width(&self) -> i32 {
        let mw = self.mw;
        self.pipes()
            + match self.style {
                Style::Narrow => {
                    if self.one_sided {
                        mw + 3
                    } else {
                        2 * mw + 4
                    }
                }
                Style::Split => {
                    if self.one_sided {
                        mw + 4
                    } else {
                        2 * mw + 7
                    }
                }
                Style::Wide => {
                    if self.one_sided {
                        mw + 5
                    } else {
                        2 * mw + 8
                    }
                }
                Style::Cast => {
                    if self.one_sided {
                        mw + 2
                    } else {
                        2 * mw + 3
                    }
                }
            }
    }
    /// Whether neighbouring columns share their outer product belt.
    fn shares_outer(&self) -> bool {
        shares_outer_of(self.style)
    }
    /// Tiles between a beacon column and the machines (a product belt and the inserters onto it, or a pipe).
    fn gap(&self) -> i32 {
        if self.shares_outer() {
            2
        } else {
            self.pipes().min(1)
        }
    }
    /// Core width with beacon columns [o] wide: beacons outside and between the columns; without, neighbours share an
    /// outer belt.
    fn width(&self, o: i32) -> i32 {
        self.modules * self.module_width()
            + if o > 0 {
                (self.modules + if self.one_sided { 0 } else { 1 }) * o
            } else if self.shares_outer() {
                -(self.modules - 1)
            } else {
                0
            }
    }
    /// Estimated area: the core and two header rows a column (more columns route more belts).
    fn area(&self, n: i32, o: i32) -> i32 {
        self.width(o) * (self.unit * self.units(n) + 2 * self.modules)
    }
    /// Inserters per machine taking group [grp]'s items at reach [r] (1: from the belt next to them; 2: long-handed).
    fn in_c(&self, g: &GameTables, config: &RunConfiguration, grp: i32, r: i32) -> i32 {
        count(g, config, self.needs[grp as usize], if r == 1 { &self.short_in } else { LONG }, true)
    }
    /// Inserters per machine putting the product out at reach [r].
    fn out_c(&self, g: &GameTables, config: &RunConfiguration, r: i32) -> i32 {
        count(g, config, self.max_out, if r == 1 { &self.short_out } else { LONG }, false)
    }
    fn side_ins(&self, g: &GameTables, config: &RunConfiguration, r_a: i32, near: i32) -> (Vec<Ins>, Vec<Ins>) {
        side_ins(
            self.style,
            &self.short_in,
            &self.short_out,
            &|grp, r| self.in_c(g, config, grp, r),
            &|r| self.out_c(g, config, r),
            r_a,
            near,
        )
    }
    /// Product belts: one per narrow column, an outer one per side (neighbours sharing one without beacons).
    fn drains(&self, beacons: bool) -> i32 {
        if !self.shares_outer() || self.one_sided {
            self.modules
        } else if beacons {
            2 * self.modules
        } else {
            self.modules + 1
        }
    }
    fn label(&self) -> String {
        format!(
            "{}{}{}{}",
            self.style.label(),
            if self.modules > 1 { format!(", {} columns", self.modules) } else { String::new() },
            if self.one_sided { ", one-sided" } else { "" },
            if self.fluid.is_some() { ", piped" } else { "" }
        )
    }
}

fn fmt(x: f64) -> String {
    fixed(x, 2)
}
fn shares_outer_of(style: Style) -> bool {
    style == Style::Split || style == Style::Wide
}

/// The single key of [m], or none (Kotlin's `keys.singleOrNull()`).
fn single_key<V>(m: &IndexMap<String, V>) -> Option<String> {
    if m.len() == 1 {
        m.keys().next().cloned()
    } else {
        None
    }
}

/// The single value of [m] (Kotlin's `values.single()`).
fn single_value(m: &IndexMap<String, f64>) -> f64 {
    assert!(m.len() == 1, "Collection has {} elements", m.len());
    *m.values().next().unwrap()
}

/// Kotlin's `maxOf` over doubles: `Math.max` from the first.
fn max_of(xs: impl IntoIterator<Item = f64>) -> f64 {
    let mut it = xs.into_iter();
    let first = it.next().expect("Collection is empty.");
    it.fold(first, jmax)
}

/// [style] with [modules] columns ([one_sided]) and ingredient groups [belts] for machines [ms], or none: the
/// inserters (the cheapest that fit beside a machine, leaving a tile for a pole if they can) keep up, and with
/// [lane_cap] each belt carries what its machines need of an item (a lane of it on a belt of two items) and each
/// side's machines put no more on their product lane than it holds.
#[allow(clippy::too_many_arguments)]
fn design_for(
    g: &GameTables,
    style: Style,
    modules: i32,
    one_sided: bool,
    belts: &[Vec<String>],
    ms: &[MachineInstance],
    config: &RunConfiguration,
    lane_cap: Option<f64>,
    why: &mut dyn FnMut(String),
) -> Option<Design> {
    let mw = ms[0].w;
    let mh = ms[0].h;
    let fluid = single_key(&ms[0].fluid_demand);
    if (style == Style::Cast) != belts.is_empty() {
        return None;
    }
    let mut orients = vec![];
    if let Some(fl) = &fluid {
        // A pipe along each column's outer side; only narrow columns (and casting ones) leave that side free.
        if style != Style::Narrow && style != Style::Cast {
            return None;
        }
        if mw != mh {
            why(format!("{} with a fluid is not square", ms[0].machine));
            return None;
        }
        for side in [Dir::W, Dir::E] {
            match orient(g, &ms[0], side) {
                Some(o) => orients.push(o),
                None => {
                    why(format!("no turn of a {} takes {} on one side only", ms[0].machine, fl));
                    return None;
                }
            }
        }
    }
    let long_allowed = config.inserters.allowed.iter().any(|i| i == LONG);
    if style == Style::Narrow && !long_allowed || style == Style::Wide && !long_allowed {
        why("long-handed inserters not allowed".to_string());
        return None;
    }
    let mut shorts: Vec<&String> = config.inserters.allowed.iter().filter(|i| *i != LONG).collect();
    shorts.sort_by_key(|i| g.inserter(i).tier_cost);
    if shorts.is_empty() {
        why("no inserter but long-handed ones allowed".to_string());
        return None;
    }
    let needs: Vec<f64> =
        belts.iter().map(|grp| max_of(ms.iter().map(|mi| ksum(grp.iter().map(|i| mi.demand[i]))))).collect();
    let max_out = max_of(ms.iter().map(|m| single_value(&m.item_products())));
    let mut best: Option<Design> = None;
    let mut best_key: Option<(i32, usize, i32)> = None;
    for si in &shorts {
        for so in &shorts {
            let d = Design {
                style,
                modules,
                one_sided,
                belts: belts.to_vec(),
                mw,
                mh,
                unit: mh,
                short_in: si.to_string(),
                short_out: so.to_string(),
                needs: needs.clone(),
                max_out,
                fluid: fluid.clone(),
                orients: orients.clone(),
            };
            let sides: Vec<(Vec<Ins>, Vec<Ins>)> =
                side_configs(style).iter().map(|&(r_a, near)| d.side_ins(g, config, r_a, near)).collect();
            if sides.iter().any(|(a, b)| a.len() as i32 > mh || b.len() as i32 > mh) {
                continue;
            }
            let free = sides.iter().all(|(a, b)| {
                mh - a.len() as i32 + if shares_outer_of(style) { mh - b.len() as i32 } else { 0 } >= 1
            });
            let key = (
                if free { 0 } else { 1 },
                sides.iter().map(|(a, b)| a.len() + b.len()).sum::<usize>(),
                g.inserter(si).tier_cost + g.inserter(so).tier_cost,
            );
            if best_key.is_none() || key < best_key.unwrap() {
                best_key = Some(key);
                best = Some(Design { unit: if free { mh } else { mh + 1 }, ..d });
            }
        }
    }
    let Some(d) = best else {
        why(format!(
            "no inserter takes {}/s from a belt (or puts {}/s out) along a {} x {} machine's side",
            fmt(needs.iter().copied().reduce(jmax).unwrap_or(0.0)),
            fmt(max_out),
            mw,
            mh
        ));
        return None;
    };
    if let Some(lane_cap) = lane_cap {
        let sp = d.sides_per();
        let per = modules * sp;
        for j in 0..modules {
            let mine: Vec<usize> = (0..ms.len()).filter(|&i| (i as i32 % per) / sp == j).collect();
            for grp in belts {
                for i in grp {
                    let t = ksum(mine.iter().map(|&k| ms[k].demand[i]));
                    if t > (if grp.len() == 1 { 2.0 * lane_cap } else { lane_cap }) + 1e-9 {
                        why(format!(
                            "more of an ingredient than a {} holds ({} {}/s)",
                            if grp.len() == 1 { "belt" } else { "lane" },
                            i,
                            fmt(t)
                        ));
                        return None;
                    }
                }
            }
            for sd in 0..sp {
                let p = ksum(mine.iter().filter(|&&k| k as i32 % sp == sd).map(|&k| single_value(&ms[k].item_products())));
                if p > lane_cap * 0.98 + 1e-9 {
                    why(format!("more product than a lane takes ({}/s)", fmt(p)));
                    return None;
                }
            }
        }
    }
    Some(d)
}

/// [items] without the first [x] (Kotlin's `minus(element)`).
fn minus(items: &[String], x: &String) -> Vec<String> {
    let mut out = items.to_vec();
    if let Some(i) = out.iter().position(|y| y == x) {
        out.remove(i);
    }
    out
}

/// Ways to put [items] (most needed first) on a style's middle belts; items in one of [together] share a belt.
fn belt_options(style: Style, items: &[String], together: &[Vec<String>]) -> Vec<Vec<Vec<String>>> {
    let options: Vec<Vec<Vec<String>>> = match style {
        Style::Narrow | Style::Split => {
            if (1..=2).contains(&items.len()) {
                vec![vec![items.to_vec()]]
            } else {
                vec![]
            }
        }
        Style::Cast => {
            if items.is_empty() {
                vec![vec![]]
            } else {
                vec![]
            }
        }
        Style::Wide => match items.len() {
            0 | 1 => vec![],
            2 => vec![items.iter().map(|i| vec![i.clone()]).collect()],
            3 => items.iter().map(|a| vec![vec![a.clone()], minus(items, a)]).collect(),
            _ => (1..=3)
                .map(|j| vec![vec![items[0].clone(), items[j].clone()], minus(&items[1..], &items[j])])
                .collect(),
        },
    };
    options.into_iter().filter(|o| together.iter().all(|t| o.iter().any(|grp| t.iter().all(|x| grp.contains(x))))).collect()
}

/// Every design that holds [ms] (see [design_for]), up to [max_modules] columns side by side; [why] hears why none
/// does.
fn designs(
    g: &GameTables,
    ms: &[MachineInstance],
    config: &RunConfiguration,
    lane_cap: Option<f64>,
    together: &[Vec<String>],
    max_modules: i32,
    why: &mut dyn FnMut(String),
) -> Vec<Design> {
    let n = ms.len();
    let total: IndexMap<&String, f64> =
        ms[0].demand.keys().map(|i| (i, ksum(ms.iter().map(|m| m.demand[i])))).collect();
    let mut items: Vec<String> = total.keys().map(|k| (*k).clone()).collect();
    items.sort_by(|a, b| total[b].total_cmp(&total[a]));
    let mut out = vec![];
    let mut reason: Option<String> = None;
    for m in 1..=max_modules {
        for one in [false, true] {
            if one && (m > 1 || n > ONE_SIDED_MAX) {
                continue;
            }
            if m > 1 && (n as i32) < 2 * m {
                continue;
            }
            for style in Style::ENTRIES {
                for belts in belt_options(style, &items, together) {
                    let d = design_for(g, style, m, one, &belts, ms, config, lane_cap, &mut |r| {
                        if reason.is_none() || m == 1 && !one {
                            reason = Some(r)
                        }
                    });
                    if let Some(d) = d {
                        out.push(d);
                        break;
                    }
                }
            }
        }
    }
    if out.is_empty() {
        why(reason.unwrap_or_else(|| format!("{} ingredients", items.len())));
    }
    out
}

/// Most machines of [ms] (one recipe) one block's column holds ([modules] columns side by side at most): what its
/// belts carry, with a margin for machines that run a little faster once the plan is split. 0 if none fits. The
/// planner counts single columns: a block's ports always reach one, while a double column needs ports that
/// divide between its columns (see [feedings]).
///
/// (Kotlin's defaults: margin 0.95, modules 1.)
pub fn column_capacity(ms: &[MachineInstance], config: &RunConfiguration, margin: f64, modules: i32) -> i32 {
    let g = game();
    let lane_cap = g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size).throughput / 2.0 * margin;
    let mut best = 0;
    for k in 1..=ms.len() {
        if !designs(&g, &ms[..k], config, Some(lane_cap), &[], modules, &mut |_| {}).is_empty() {
            best = k as i32;
        } else if k as i32 >= 2 * modules {
            break;
        }
    }
    best
}

/// Recipes of [plan] whose machines a machine column can hold with the inserters [config] allows, with at most
/// [max_ingredients] ingredients and at least [min_machines] machines, each with the most machines one block's
/// column holds (i32::MAX: all of them): blocks of only these get a column, so the split keeps them apart,
/// and splits a recipe whose belts one column cannot carry over several blocks. A recipe whose column holds fewer
/// than [min_cap] machines (and not all of them) stays free to mix: many small blocks of it would cost more links
/// than their columns save (and machines in a mixed block may hand their products straight to the next).
///
/// (Kotlin's defaults: max_ingredients [MAX_INGREDIENTS], min_machines 1, min_cap min_machines, columns 1.)
pub fn column_recipes(
    plan: &ProductionPlan,
    config: &RunConfiguration,
    max_ingredients: i32,
    min_machines: i32,
    min_cap: i32,
    columns: i32,
) -> IndexMap<String, i32> {
    if !config.ports_on_ring || config.heat.mode != "off" {
        return IndexMap::new();
    }
    let mut out = IndexMap::new();
    let mut by_recipe: IndexMap<&String, Vec<MachineInstance>> = IndexMap::new();
    for m in &plan.machines {
        by_recipe.entry(&m.recipe).or_default().push(m.clone());
    }
    for (r, ms) in by_recipe {
        let machines: HashSet<&String> = ms.iter().map(|m| &m.machine).collect();
        if (ms.len() as i32) < min_machines
            || !ms.iter().all(column_machine)
            || machines.len() != 1
            || ms[0].demand.len() as i32 > max_ingredients
            || (config.spoilage.mode != "off" && ms.iter().any(spoil_prone))
        {
            continue;
        }
        let cap = column_capacity(&ms, config, 0.95, columns.clamp(1, MAX_MODULES));
        if cap as usize >= ms.len() {
            out.insert(r.clone(), i32::MAX);
        } else if cap >= min_machines.max(min_cap) {
            out.insert(r.clone(), cap);
        }
    }
    out
}

/// How an ingredient that feeds the belts of several columns gets there from its ports.
#[derive(Clone, Debug, PartialEq)]
enum Feeding {
    /// One port: straight onto one column's belt, branching off by splitters to the others' (they share what comes).
    Branch,
    /// Each port to the belt of its column (port -> module), more than one merging there: each column gets what it
    /// needs.
    Assign(HashMap<i32, i32>),
    /// Every port merges into the first one's belt (the trunk), which branches to the other columns after the last
    /// merge.
    Trunk,
}

/// How each ingredient reaches the columns of design [d] (empty for one column), or none when the ports cannot
/// feed them: a port's items go to one column unless they branch off, so either some ports cover each column's
/// need, or all of them fit one trunk belt that branches.
fn feedings(d: &Design, ms: &[MachineInstance], s: &ColumnSpec, belt_cap: f64) -> Option<HashMap<String, Feeding>> {
    if d.modules == 1 {
        return Some(HashMap::new());
    }
    let per = d.modules * d.sides_per();
    let paired: HashSet<&String> = s.pairs.iter().flat_map(|&(a, b)| [a, b]).map(|p| &s.item_of[&p]).collect();
    let mut out = HashMap::new();
    for (item, ports) in &s.inputs {
        if paired.contains(item) {
            continue; // a lane pair comes on one port and branches
        }
        if ports.len() == 1 {
            out.insert(item.clone(), Feeding::Branch);
            continue;
        }
        let mut need = vec![0.0; d.modules as usize];
        for (i, m) in ms.iter().enumerate() {
            need[((i as i32 % per) / d.sides_per()) as usize] += m.demand[item];
        }
        let rates: Vec<f64> = ports.iter().map(|&p| s.port_rate(p)).collect();
        let a = assign_ports(&rates, &need);
        let f = match a {
            Some(a) => Feeding::Assign(ports.iter().enumerate().map(|(k, &p)| (p, a[k])).collect()),
            None if ksum(rates.iter().copied()) <= belt_cap * 0.98 => Feeding::Trunk,
            None => return None,
        };
        out.insert(item.clone(), f);
    }
    Some(out)
}

/// Ports (by [rates]) to columns so that each column's ports bring at least its [need], or none.
fn assign_ports(rates: &[f64], need: &[f64]) -> Option<Vec<i32>> {
    if rates.len() > 8 {
        return None;
    }
    fn rec(i: usize, rates: &[f64], need: &[f64], a: &mut [i32], got: &mut [f64]) -> bool {
        if i == rates.len() {
            return (0..need.len()).all(|k| got[k] >= need[k] - 1e-6);
        }
        for j in 0..need.len() {
            a[i] = j as i32;
            got[j] += rates[i];
            if rec(i + 1, rates, need, a, got) {
                return true;
            }
            got[j] -= rates[i];
        }
        false
    }
    let mut a = vec![0; rates.len()];
    let mut got = vec![0.0; need.len()];
    if rec(0, rates, need, &mut a, &mut got) {
        Some(a)
    } else {
        None
    }
}

/// Every template layout for [plan] (a block's plan), each validated; [note] explains why there is none.
pub fn layouts(
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    note: &mut dyn FnMut(String),
) -> Vec<TrialResult> {
    column(data, config, plan, note).unwrap_or_default()
}

struct ColumnSpec {
    machine: String,
    recipe: String,
    product: String,
    /// Input ports per ingredient, product output ports, and output ports of ingredients passing on.
    inputs: IndexMap<String, Vec<i32>>,
    outputs: Vec<i32>,
    passes: Vec<i32>,
    belt: String,
    underground: String,
    splitter: String,
    max_gap: i32,
    /// Items/s one lane of the tier holds.
    lane_cap: f64,
    /// Beacons each machine needs in range (0: none), the beacon, and the modules in the machines' own slots.
    need: i32,
    beacon: Option<BeaconSpec>,
    modules: Option<Vec<String>>,
    /// Lane pairs: two input ports whose items come on one belt, one a lane (a factory's link pair).
    pairs: Vec<(i32, i32)>,
    /// Items/s through each port (the sum of its terminals' rates, in terminal order).
    port_rates: HashMap<i32, f64>,
    /// Each port's item.
    port_item: HashMap<i32, String>,
    /// The machines' fluid ingredient's input ports.
    fluid_ports: Vec<i32>,
    item_of: HashMap<i32, String>,
}

impl ColumnSpec {
    /// Items/s through port [p].
    fn port_rate(&self, p: i32) -> f64 {
        self.port_rates.get(&p).copied().unwrap_or(0.0)
    }

    /// An input belt gets a junction above its head: two items from ports of their own, or one from two ports or
    /// more, each within a lane, when no other belt takes that item (a port carrying more runs straight into the
    /// head, the others merging into it through splitters).
    fn junction(&self, items: &[String], feeds_of_item: i32) -> bool {
        if items.len() == 2 {
            let want: HashSet<&String> = items.iter().collect();
            !self.pairs.iter().any(|(a, b)| match (self.item_of.get(a), self.item_of.get(b)) {
                (Some(x), Some(y)) => HashSet::from([x, y]) == want,
                _ => false,
            })
        } else {
            feeds_of_item == 1 && {
                let ps = &self.inputs[&items[0]];
                ps.len() >= 2 && ps.iter().all(|&p| self.port_rate(p) <= self.lane_cap * 0.98)
            }
        }
    }
}

const SIDES: [&str; 4] = ["north", "east", "south", "west"];

fn no(note: &mut dyn FnMut(String), why: String) -> Option<Vec<TrialResult>> {
    note(format!("no machine column: {why}"));
    None
}

/// The machine column's designs, each in its four turns that fit the plan's port sides, smallest first.
fn column(
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    note: &mut dyn FnMut(String),
) -> Option<Vec<TrialResult>> {
    let g = game();
    let ms = &plan.machines;
    if ms.is_empty() {
        return None;
    }
    let m0 = &ms[0];
    if ms.iter().any(|m| m.recipe != m0.recipe || m.machine != m0.machine) {
        return no(note, "more than one recipe".into());
    }
    if ms.iter().any(|m| !column_machine(m)) {
        return no(
            note,
            format!("{} ({}) is not a machine with one to four solid ingredients and one product", m0.machine, m0.recipe),
        );
    }
    if !config.ports_on_ring {
        return no(note, "ports_on_ring is off".into());
    }
    // Its inserters sit between machines and belts with no tile a heat pipe could take.
    if config.heat.mode != "off" {
        return no(note, "heating (Aquilo)".into());
    }
    if config.spoilage.mode != "off" && ms.iter().any(spoil_prone) {
        return no(note, "spoilage (drains)".into());
    }
    if plan.terminals.iter().any(|t| t.role == Role::Sink) {
        return no(note, "sink chests".into());
    }
    let ingredients: Vec<String> = m0.demand.keys().cloned().collect();
    let product = m0.item_products().keys().next().unwrap().clone();
    let fluid = single_key(&m0.fluid_demand);
    if plan.ports.iter().any(|p| {
        p.specs.len() != 1 || {
            let sp = &p.specs[0];
            !sp.edge.as_deref().is_some_and(|e| SIDES.contains(&e)) || sp.from.is_some() || sp.to.is_some()
        }
    }) {
        return no(note, "ports other than one item per edge".into());
    }
    let fluid_ports: Vec<&crate::plan::Port> = plan.ports.iter().filter(|p| p.fluid).collect();
    if fluid_ports.iter().any(|p| p.output || Some(&p.item) != fluid.as_ref()) {
        return no(note, format!("fluid ports other than of {} in", fluid.as_deref().unwrap_or("no fluid")));
    }
    if let Some(fl) = &fluid {
        if fluid_ports.is_empty() {
            return no(note, format!("no port of {fl}"));
        }
    }
    let ins: Vec<&crate::plan::Port> = plan.ports.iter().filter(|p| !p.output && !p.fluid).collect();
    let outs: Vec<&crate::plan::Port> = plan.ports.iter().filter(|p| p.output).collect();
    if ins.iter().any(|p| !ingredients.contains(&p.item)) || ingredients.iter().any(|i| !ins.iter().any(|p| &p.item == i))
    {
        return no(note, format!("input ports other than of {}", ingredients.join(", ")));
    }
    let prod_out: Vec<&crate::plan::Port> = outs.iter().copied().filter(|p| p.item == product).collect();
    let pass_out: Vec<&crate::plan::Port> = outs.iter().copied().filter(|p| ingredients.contains(&p.item)).collect();
    if prod_out.is_empty() || outs.len() != prod_out.len() + pass_out.len() {
        return no(note, format!("output ports other than of {product} (and of ingredients passing on)"));
    }
    let tier = g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size);
    let lane_cap = tier.throughput / 2.0;
    let mut port_rates: HashMap<i32, f64> = HashMap::new();
    for t in &plan.terminals {
        if let Some(p) = t.port {
            *port_rates.entry(p).or_insert(0.0) += t.rate;
        }
    }
    let port_rate = |p: i32| port_rates.get(&p).copied().unwrap_or(0.0);
    // A port's belt is one belt of the block's tier.
    if let Some(p) = plan.ports.iter().find(|p| !p.fluid && port_rate(p.id) > tier.throughput + 1e-9) {
        return no(note, format!("{} port carries {}/s, more than a belt", p.item, fmt(port_rate(p.id))));
    }
    let in_ports: IndexMap<String, Vec<i32>> = ingredients
        .iter()
        .map(|i| (i.clone(), ins.iter().filter(|p| &p.item == i).map(|p| p.id).collect()))
        .collect();
    // Lane pairs: two ingredients on one belt from one side, each from that port alone (another port of either
    // would put it on the other's lane).
    let mut pairs: Vec<(i32, i32)> = vec![];
    for p in ins.iter().filter(|p| p.pair_with >= 0) {
        let pr = (p.id.min(p.pair_with), p.id.max(p.pair_with));
        if !pairs.contains(&pr) {
            pairs.push(pr);
        }
    }
    let port_at = |i: i32| usize::try_from(i).ok().and_then(|k| plan.ports.get(k));
    for &(a, b) in &pairs {
        let (pa, pb) = (port_at(a), port_at(b));
        let (Some(pa), Some(pb)) = (pa, pb) else {
            return no(note, "lane pairs other than two ingredients on one side".into());
        };
        if pa.output
            || pb.output
            || pa.item == pb.item
            || pa.specs[0].edge != pb.specs[0].edge
            || pairs.iter().filter(|(x, y)| *x == a || *y == a || *x == b || *y == b).count() > 1
        {
            return no(note, "lane pairs other than two ingredients on one side".into());
        }
        if ins.iter().filter(|p| p.item == pa.item).count() > 1 || ins.iter().filter(|p| p.item == pb.item).count() > 1 {
            return no(note, format!("{} or {} on a lane pair and on another port", pa.item, pb.item));
        }
        // Branching one item off the pair's belt would take the other along.
        if pass_out.iter().any(|p| p.item == pa.item || p.item == pb.item) {
            return no(note, format!("{} or {} passing on from a lane pair", pa.item, pb.item));
        }
    }
    let together: Vec<Vec<String>> = pairs
        .iter()
        .map(|&(a, b)| {
            let mut t = vec![plan.ports[a as usize].item.clone()];
            if plan.ports[b as usize].item != t[0] {
                t.push(plan.ports[b as usize].item.clone());
            }
            t
        })
        .collect();
    let all = designs(&g, ms, config, Some(lane_cap), &together, MAX_MODULES, &mut |r| {
        note(format!("no machine column: {r}"))
    });
    if all.is_empty() {
        return None;
    }

    // Beacons: a column of them along each side, outside the machines.
    let need = ms.iter().map(|m| beacon_need(m.crafts, &m.beacon_crafts)).max().unwrap();
    let beacon = if need > 0 {
        match beacon_spec(data, config).expect("beacon") {
            Some(b) => Some(b),
            None => return no(note, format!("{need} beacon(s) per machine but no beacon")),
        }
    } else {
        None
    };
    let modules = if config.beacons.is_none() && config.quality_production.is_none() && !needs_modules(data, &m0.machine) {
        None
    } else {
        data.recipes.get(&m0.recipe).map(|r| machine_modules(data, config, r, &m0.machine)).filter(|m| !m.is_empty())
    };
    let item_of: HashMap<i32, String> =
        in_ports.iter().flat_map(|(i, ps)| ps.iter().map(move |&p| (p, i.clone()))).collect();
    let spec = ColumnSpec {
        machine: m0.machine.clone(),
        recipe: m0.recipe.clone(),
        product: product.clone(),
        inputs: in_ports,
        outputs: prod_out.iter().map(|p| p.id).collect(),
        passes: pass_out.iter().map(|p| p.id).collect(),
        belt: tier.belt.clone(),
        underground: tier.underground.clone(),
        splitter: tier.splitter.clone(),
        max_gap: tier.max_underground_gap,
        lane_cap,
        need,
        beacon,
        modules,
        pairs,
        port_rates,
        port_item: plan.ports.iter().map(|p| (p.id, p.item.clone())).collect(),
        fluid_ports: fluid_ports.iter().map(|p| p.id).collect(),
        item_of,
    };
    // The designs worth building: per number of columns (and one-sided or not) the smallest; a double column only
    // where one column overflows, or for a large block where it is no bigger (its headers route more belts).
    let o = spec.beacon.as_ref().map_or(0, |b| b.size);
    let n = ms.len();
    let ni = n as i32;
    let mut smallest: IndexMap<(i32, bool), &Design> = IndexMap::new();
    for d in &all {
        let e = smallest.entry((d.modules, d.one_sided)).or_insert(d);
        if e.area(ni, o) > d.area(ni, o) {
            *e = d;
        }
    }
    let single = smallest.get(&(1, false)).copied();
    let mut chosen: Vec<&Design> = smallest
        .values()
        .copied()
        .filter(|d| d.modules == 1 || single.is_none() || (n >= DOUBLE_MIN && d.area(ni, o) <= single.unwrap().area(ni, o)))
        .collect();
    chosen.sort_by_key(|d| d.area(ni, o));
    let sides: HashMap<i32, Dir> =
        plan.ports.iter().map(|p| (p.id, Dir::from_name(p.specs[0].edge.as_deref().unwrap()))).collect();
    let mut found: Vec<TrialResult> = vec![];
    for d in chosen {
        for q in 0..=3 {
            let Some(feeding) = feedings(d, ms, &spec, tier.throughput) else { break };
            // Built upright (A heading south), then turned q quarter turns: the ports' sides turned back first.
            let built: HashMap<i32, Dir> = sides.iter().map(|(&p, &dir)| (p, turned(dir, -q))).collect();
            let t0 = Instant::now();
            TRIES.store(0, Ordering::Relaxed);
            ROUTED.store(0, Ordering::Relaxed);
            VALIDATED.store(0, Ordering::Relaxed);
            let r = build_column(&g, data, config, plan, &spec, d, &built, &feeding);
            if timing() {
                println!(
                    "  {} turn {}: {} ms, {} tries, {} routed, {} validated -> {}",
                    d.label(),
                    q,
                    t0.elapsed().as_millis(),
                    TRIES.load(Ordering::Relaxed),
                    ROUTED.load(Ordering::Relaxed),
                    VALIDATED.load(Ordering::Relaxed),
                    r.as_ref().map_or("null".to_string(), |r| format!("{}x{}", r.w, r.h))
                );
            }
            if let Some(r) = r {
                found.push(turn_layout(&r, q));
            }
        }
    }
    if found.is_empty() {
        return no(note, "no header fits the port sides".into());
    }
    // Keep the smallest of each shape (upright or lying).
    let mut by_shape: IndexMap<(i32, i32), TrialResult> = IndexMap::new();
    for r in found {
        match by_shape.get_mut(&(r.w, r.h)) {
            Some(b) => {
                if b.score > r.score {
                    *b = r;
                }
            }
            None => {
                by_shape.insert((r.w, r.h), r);
            }
        }
    }
    let mut out: Vec<TrialResult> = by_shape.into_values().collect();
    out.sort_by_key(|r| r.area());
    Some(out)
}

/// Beacon rows beside a column of [units] machines [unit] rows apart ([mw] x [mh], [gap] tiles from the beacons):
/// beacon start rows and the rows between two beacons where a pole stands (every beacon touches one), so that every
/// machine has [need] beacons in range, or none. Units stacked from a few first rows: beacon, pole row, beacon (or
/// beacon, pole row), and one more beacon with its pole row where the rest has room; also mirrored, from the
/// bottom. The fewest beacons.
#[allow(clippy::too_many_arguments)]
fn beacon_rows(b: &BeaconSpec, need: i32, gap: i32, mw: i32, mh: i32, unit: i32, units: i32) -> Option<(Vec<i32>, Vec<i32>)> {
    let sz = b.size;
    let rows = unit * units;
    let enough = |starts: &[i32]| {
        (0..units).all(|k| starts.iter().filter(|&&s| in_beacon_range(b, 0, s, sz + gap, unit * k, mw, mh)).count() as i32 >= need)
    };
    let mut found: Vec<(Vec<i32>, Vec<i32>)> = vec![];
    for pair in [true, false] {
        for off in 0..=2 * sz {
            for flip in [false, true] {
                let mut starts = vec![];
                let mut gaps = vec![];
                let step = if pair { 2 * sz + 1 } else { sz + 1 };
                let mut r = off;
                while r + step <= rows {
                    starts.push(r);
                    gaps.push(r + sz);
                    if pair {
                        starts.push(r + sz + 1);
                    }
                    r += step;
                }
                if r + sz < rows {
                    starts.push(r);
                    gaps.push(r + sz);
                }
                let mut s2: Vec<i32> = if flip { starts.iter().map(|s| rows - sz - s).collect() } else { starts };
                let mut g2: Vec<i32> = if flip { gaps.iter().map(|g| rows - 1 - g).collect() } else { gaps };
                if !s2.is_empty() && enough(&s2) {
                    s2.sort();
                    g2.sort();
                    found.push((s2, g2));
                }
            }
        }
    }
    let mut best: Option<(Vec<i32>, Vec<i32>)> = None;
    for f in found {
        if best.as_ref().is_none_or(|b| b.0.len() > f.0.len()) {
            best = Some(f);
        }
    }
    best
}

/// Where a column's belts run, upright. Narrow: A next to the left machines' inserters ([Variant::a_near]) or B.
/// Wide: belt groups swapped or not between A1 (heading south) and A2 (heading [Variant::a2]). Product belts heading
/// [Variant::b_dirs] (left to right).
#[derive(Clone, Debug, PartialEq)]
struct Variant {
    a_near: bool,
    swap: bool,
    a2: Dir,
    b_dirs: Vec<Dir>,
}

impl Variant {
    fn new(b_dirs: Vec<Dir>) -> Variant {
        Variant { a_near: true, swap: false, a2: Dir::S, b_dirs }
    }
}

impl std::fmt::Display for Variant {
    /// As the Kotlin data class prints itself.
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(
            f,
            "Variant(aNear={}, swap={}, a2={}, bDirs={})",
            self.a_near,
            self.swap,
            self.a2,
            crate::util::kotlin_list(self.b_dirs.iter())
        )
    }
}

fn variants(d: &Design, drains: i32) -> Vec<Variant> {
    let ns = [Dir::S, Dir::N];
    let b_opts: Vec<Vec<Dir>> = if drains <= 2 {
        (0..(1 << drains)).map(|bits: i32| (0..drains).map(|it| if (bits >> it) & 1 == 0 { Dir::S } else { Dir::N }).collect()).collect()
    } else {
        vec![vec![Dir::S; drains as usize], vec![Dir::N; drains as usize]]
    };
    match d.style {
        Style::Narrow => [true, false]
            .into_iter()
            .flat_map(|a| b_opts.iter().map(move |b| Variant { a_near: a, ..Variant::new(b.clone()) }))
            .collect(),
        Style::Split | Style::Cast => b_opts.iter().map(|b| Variant::new(b.clone())).collect(),
        Style::Wide => [false, true]
            .into_iter()
            .flat_map(|sw| {
                let b_opts = &b_opts;
                ns.into_iter()
                    .flat_map(move |a2| b_opts.iter().map(move |b| Variant { swap: sw, a2, ..Variant::new(b.clone()) }))
            })
            .collect(),
    }
}

/// One upright column of design [d] with the ports on [sides]: the smallest over belt orders, directions and header
/// heights.
#[allow(clippy::too_many_arguments)]
fn build_column(
    g: &GameTables,
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    s: &ColumnSpec,
    d: &Design,
    sides: &HashMap<i32, Dir>,
    feeding: &HashMap<String, Feeding>,
) -> Option<TrialResult> {
    let mut best: Option<TrialResult> = None;
    let core_rows = d.unit * d.units(plan.machines.len() as i32);
    let h_max = 3 + d.modules;
    let mut headers: Vec<(i32, i32)> = (0..=h_max).flat_map(|a| (0..=h_max).map(move |b| (a, b))).collect();
    headers.sort_by_key(|(a, b)| a + b);
    let vs = variants(d, d.drains(s.beacon.is_some()));
    let feeds_of: HashMap<&String, i32> =
        s.inputs.keys().map(|i| (i, d.modules * d.belts.iter().filter(|b| b.contains(i)).count() as i32)).collect();
    let jks = if d.belts.iter().any(|b| s.junction(b, feeds_of[&b[0]])) { 0..=1 } else { 0..=0 };
    // A bypass lane along the column (one tile wider) only when the ports cannot be reached without one: it lets
    // belts reach ports at the column's other end.
    let bypasses: &[bool] = if d.modules == 1 { &[false, true] } else { &[false] };
    for &bypass in bypasses {
        for &(h_top, h_bot) in &headers {
            if let Some(b) = &best {
                if h_top + h_bot > b.h - core_rows {
                    break;
                }
            }
            for v in &vs {
                for jk in jks.clone() {
                    let Some(r) = try_column(g, data, config, plan, s, d, sides, h_top, h_bot, v, bypass, jk, feeding)
                    else {
                        continue;
                    };
                    if best.as_ref().is_none_or(|b| r.score < b.score) {
                        best = Some(r);
                    }
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best
}

/// A belt-family entity of a header path: a belt, or an underground pair from [Step::ug_from] to [Step::tile].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Step {
    tile: Tile,
    dir: Dir,
    ug_from: Option<Tile>,
}

impl Step {
    fn new(tile: Tile, dir: Dir) -> Step {
        Step { tile, dir, ug_from: None }
    }
}

/// A belt down the column, x [Lane::x], heading [Lane::dir], carrying [Lane::items] (in: ingredients to the
/// machines of column [Lane::module]; out: the product).
#[derive(Clone, Debug)]
struct Lane {
    x: i32,
    dir: Dir,
    items: Vec<String>,
    module: i32,
    /// Its first belt (in its heading).
    head: Tile,
    /// The tile before its first belt, and the one its last belt pushes into.
    entrance: Tile,
    exit: Tile,
}

impl Lane {
    fn new(x: i32, dir: Dir, items: Vec<String>, module: i32, core0: i32, core1: i32) -> Lane {
        let head = Tile::new(x, if dir == Dir::S { core0 } else { core1 - 1 });
        Lane {
            x,
            dir,
            items,
            module,
            head,
            entrance: head + dir.opposite(),
            exit: Tile::new(x, if dir == Dir::S { core1 } else { core0 - 1 }),
        }
    }
}

/// Which belt a side's inserter of a group takes from (Kotlin's `feedOf` lambda).
#[derive(Clone, Copy, Debug)]
enum FeedOf {
    One(usize),
    /// A casting column has no ingredient belt.
    None,
    ByGroup { g1: i32, a1: usize, a2: usize },
}

impl FeedOf {
    fn of(self, grp: i32) -> usize {
        match self {
            FeedOf::One(a) => a,
            FeedOf::None => panic!("a casting column has no ingredient belt"),
            FeedOf::ByGroup { g1, a1, a2 } => {
                if grp == g1 {
                    a1
                } else {
                    a2
                }
            }
        }
    }
}

/// One side of a column: its machines' x, their inner and outer inserter tracks, towards the middle, their
/// inserters, belts per group (product belt: made by `drain_at` as Kotlin's was); and the pipe outside it with how
/// its machines turn for the fluid.
struct Side {
    mx: i32,
    inner: i32,
    outer: Option<i32>,
    toward: Dir,
    ins: (Vec<Ins>, Vec<Ins>),
    feed_of: FeedOf,
    pipe_x: Option<i32>,
    orient: Option<Orient>,
}

/// Belts routed so far per item, in path order, each path with whether a straight belt feeds its first step from
/// behind (a product belt's or an input belt's end) and whether its last step runs straight on into an input
/// belt's head; splitters go across straight belts of these (branches and merges), and a product belt may be
/// sideloaded onto them. [Tree::feed] and [Tree::side]: the input belt and junction side it leads to.
#[derive(Clone, Debug)]
struct Tree {
    steps: Vec<Step>,
    fed_behind: bool,
    goes_on: bool,
    side: i32,
    feed: Option<usize>,
}

#[derive(Clone, Debug)]
struct Split {
    trunk: Tile,
    half: Tile,
    dir: Dir,
    item: String,
    pair: bool,
}

/// A routed path: [Routed::feed] the input belt it reaches, [Routed::side] the junction side it reaches (merged into
/// a path that reaches it, too; -1 for none), [Routed::takes] whether it is the first there; [Routed::drain] the
/// belt whose end it starts at; [Routed::merge_end]: it ends in the free half of a splitter (else a splitter it has
/// starts it, a branch).
#[derive(Clone, Debug)]
struct Routed {
    steps: Vec<Step>,
    port: Option<Tile>,
    split: Option<Split>,
    feed: Option<usize>,
    side: i32,
    takes: bool,
    rate: f64,
    drain: Option<usize>,
    sideloads: Option<Tile>,
    merge_end: bool,
}

impl Routed {
    fn new(steps: Vec<Step>, port: Option<Tile>, split: Option<Split>) -> Routed {
        Routed {
            steps,
            port,
            split,
            feed: None,
            side: -1,
            takes: false,
            rate: 0.0,
            drain: None,
            sideloads: None,
            merge_end: false,
        }
    }
}

/// A connection: an input or output port, a product belt to merge in, a lane pair (input [Conn::port] and
/// [Conn::with]), a branch to another belt of [Conn::item] ([Conn::branch]), or an ingredient passing on
/// ([Conn::pass]). ([Conn::merge]: the lane, by its index; Kotlin compared lanes by identity.)
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Conn {
    input: bool,
    port: i32,
    item: String,
    merge: Option<usize>,
    with: i32,
    branch: bool,
    pass: bool,
    module: i32,
    trunk: bool,
}

impl Conn {
    fn new(input: bool, port: i32, item: &str) -> Conn {
        Conn {
            input,
            port,
            item: item.to_string(),
            merge: None,
            with: -1,
            branch: false,
            pass: false,
            module: -1,
            trunk: false,
        }
    }
}

/// A path search's states, costs and the queue (cost, then the order states were queued: no ties).
struct Search<S, K> {
    cost: HashMap<K, i32>,
    prev: HashMap<S, Option<S>>,
    heap: BinaryHeap<Reverse<(i32, usize)>>,
    queued: Vec<S>,
}

impl<S: Copy + Eq + Hash, K: Eq + Hash> Search<S, K> {
    fn new() -> Self {
        Search { cost: HashMap::new(), prev: HashMap::new(), heap: BinaryHeap::new(), queued: vec![] }
    }
    fn visit(&mut self, k: K, st: S, from: Option<S>, c: i32) {
        if c < self.cost.get(&k).copied().unwrap_or(i32::MAX) {
            self.cost.insert(k, c);
            self.prev.insert(st, from);
            self.heap.push(Reverse((c, self.queued.len())));
            self.queued.push(st);
        }
    }
    fn poll(&mut self) -> Option<(i32, S)> {
        self.heap.pop().map(|Reverse((c, i))| (c, self.queued[i]))
    }
    fn trace(&self, end: S) -> Vec<S> {
        let mut out = vec![];
        let mut p = Some(end);
        while let Some(x) = p {
            out.push(x);
            p = self.prev.get(&x).copied().flatten();
        }
        out.reverse();
        out
    }
}

/// A pipe path state: a plain pipe on [PipeStep::tile], or ([PipeStep::exit]) a pipe-to-ground exit there opening
/// that way, its entrance on [PipeStep::from].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipeStep {
    tile: Tile,
    exit: Option<Dir>,
    from: Option<Tile>,
}

/// One upright column being routed (Kotlin's `tryColumn` locals and closures): its geometry, then the routing state,
/// reset for each order of the connections.
struct Column<'a> {
    s: &'a ColumnSpec,
    d: &'a Design,
    plan: &'a ProductionPlan,
    sides: &'a HashMap<i32, Dir>,
    w: i32,
    h: i32,
    lanes: Vec<Lane>,
    feeds: Vec<usize>,
    drains: Vec<usize>,
    module_of: Vec<i32>,
    net_of: HashMap<String, i32>,
    /// Junction of each input belt that has one (by lane): the belt [jk] + 1 tiles before its head, sideloaded from
    /// both sides.
    junction: Vec<Option<Tile>>,
    occ: HashSet<Tile>,
    /// Tiles no belt may use: below an input belt's end (leftovers would spill there; a pass-through leaving from
    /// there is the exception).
    feed_exits: HashSet<Tile>,
    /// Every input belt's end, on the ring too: no port belt may stand there (leftovers would push onto it).
    all_exits: HashSet<Tile>,
    /// A belt may run past the tile before a product belt's first one, but not point into it (it would feed it).
    no_heading: HashMap<Tile, Dir>,
    core_belts: HashSet<Tile>,
    /// Every fluid connection tile of the machines: no header pipe may stand there.
    conn_tiles: HashSet<Tile>,
    /// Pipe-to-ground ends per axis: a pair must not have another on its line between its ends.
    ug_line: [HashSet<Tile>; 2],
    pipe_tops: Vec<Tile>,

    // Routing state, reset for each order of the connections.
    used: HashSet<Tile>,
    reserved: HashSet<Tile>,
    /// Tiles inside some underground pair's span (ends included), per axis: no other pair on that axis may touch them.
    spans: [HashSet<Tile>; 2],
    ug_ends: [HashSet<Tile>; 2],
    trees: HashMap<String, Vec<Tree>>,
    /// Per input belt with a junction (by lane): what reaches each of its sides (all of it goes onto one lane), the
    /// item there, and the heading it comes in.
    side_load: Vec<[f64; 2]>,
    side_item: Vec<[Option<String>; 2]>,
    side_dir: Vec<[Option<Dir>; 2]>,
    /// Per input belt without a junction: whether a path reaches its head.
    supplied: HashSet<usize>,
    /// Product belts (and input belts passing on) whose end is routed.
    drained: HashSet<usize>,
    /// Belts a product belt is sideloaded onto: no splitter may replace them.
    sideloaded: HashSet<Tile>,
    splits: Vec<Split>,
}

impl Column<'_> {
    fn in_box(&self, t: Tile) -> bool {
        (0..self.w).contains(&t.x) && (0..self.h).contains(&t.y)
    }
    fn side_of_ring(&self, t: Tile) -> Option<Dir> {
        let (w, h) = (self.w, self.h);
        if (0..w).contains(&t.x) && t.y == -1 {
            Some(Dir::N)
        } else if (0..w).contains(&t.x) && t.y == h {
            Some(Dir::S)
        } else if (0..h).contains(&t.y) && t.x == -1 {
            Some(Dir::W)
        } else if (0..h).contains(&t.y) && t.x == w {
            Some(Dir::E)
        } else {
            None
        }
    }
    fn ring_tiles(&self, dd: Dir) -> Vec<Tile> {
        let (w, h) = (self.w, self.h);
        match dd {
            Dir::N => (0..w).map(|x| Tile::new(x, -1)).collect(),
            Dir::S => (0..w).map(|x| Tile::new(x, h)).collect(),
            Dir::W => (0..h).map(|y| Tile::new(-1, y)).collect(),
            Dir::E => (0..h).map(|y| Tile::new(w, y)).collect(),
        }
    }
    /// What the machines of [f]'s column take of [item] (all of it comes on [f]: no other belt of the column
    /// carries it).
    fn demand(&self, f: usize, item: &str) -> f64 {
        let module = self.lanes[f].module;
        ksum(
            (0..self.plan.machines.len())
                .filter(|&i| self.module_of[i] == module)
                .map(|i| self.plan.machines[i].demand.get(item).copied().unwrap_or(0.0)),
        )
    }
    /// Nothing belt-like stands or will stand on [t] (an inserter or machine there is fine).
    fn no_belt(&self, t: Tile) -> bool {
        !self.used.contains(&t)
            && !self.core_belts.contains(&t)
            && (self.in_box(t) || self.side_of_ring(t).is_none() || !self.used.contains(&t))
    }
    fn free(&self, t: Tile) -> bool {
        self.in_box(t)
            && !self.occ.contains(&t)
            && !self.used.contains(&t)
            && !self.reserved.contains(&t)
            && !self.feed_exits.contains(&t)
    }

    /// A belt path from one of [starts] (each a belt that will stand there, heading that way) until [done] says
    /// the last step finishes it; belts turn left or right, undergrounds jump up to the tier's gap. The cheapest:
    /// a belt costs one, an underground pair one more than the tiles it spans, so belts go round or straight on
    /// where they can (straight runs are where splitters branch and merge) and undergrounds cross other belts.
    fn path(&self, starts: &[Step], done: &dyn Fn(&Step) -> bool) -> Option<Vec<Step>> {
        // States are tile, heading and whether an underground exit stands there (where it came from does not
        // matter for what can follow).
        let key = |st: &Step| (st.tile, st.dir, st.ug_from.is_some());
        let mut q: Search<Step, (Tile, Dir, bool)> = Search::new();
        for st in starts.iter().filter(|st| self.no_heading.get(&st.tile) != Some(&st.dir)) {
            q.visit(key(st), *st, None, 0);
        }
        while let Some((c, cur)) = q.poll() {
            if c > q.cost[&key(&cur)] {
                continue;
            }
            if done(&cur) {
                return Some(q.trace(cur));
            }
            let nt = cur.tile + cur.dir;
            if !self.free(nt) {
                continue;
            }
            // After an underground exit the next belt keeps going straight (a turn right after one is unverified).
            if self.no_heading.get(&nt) != Some(&cur.dir) {
                let st = Step::new(nt, cur.dir);
                q.visit(key(&st), st, Some(cur), c + 1);
            }
            if cur.ug_from.is_none() {
                for t in [cur.dir.cw(), cur.dir.ccw()] {
                    if self.no_heading.get(&nt) != Some(&t) {
                        let st = Step::new(nt, t);
                        q.visit(key(&st), st, Some(cur), c + 1);
                    }
                }
            }
            let axis = cur.dir.axis() as usize;
            if !self.spans[axis].contains(&nt) {
                for j in 2..=self.s.max_gap + 1 {
                    let e = nt.step(cur.dir, j);
                    if !self.in_box(e) || self.ug_ends[axis].contains(&nt.step(cur.dir, j - 1)) {
                        break;
                    }
                    if self.free(e) && !self.spans[axis].contains(&e) && self.no_heading.get(&e) != Some(&cur.dir) {
                        let st = Step { tile: e, dir: cur.dir, ug_from: Some(nt) };
                        q.visit(key(&st), st, Some(cur), c + j + 2);
                    }
                }
            }
        }
        None
    }

    /// Plain straight belts of [item]'s paths, fed from behind: each with its heading and whether a straight belt
    /// goes on from it.
    fn straights(&self, item: &str) -> Vec<(Step, bool)> {
        let mut out = vec![];
        let split: HashSet<Tile> = self.splits.iter().flat_map(|s| [s.trunk, s.half]).collect();
        let Some(trees) = self.trees.get(item) else { return out };
        for tr in trees {
            let p = &tr.steps;
            for i in 0..p.len() {
                let b = p[i];
                if b.ug_from.is_some() || !self.in_box(b.tile) || split.contains(&b.tile) || self.sideloaded.contains(&b.tile)
                {
                    continue;
                }
                let behind = if i > 0 {
                    let a = p[i - 1];
                    a.dir == b.dir && a.tile + a.dir == b.tile
                } else {
                    tr.fed_behind
                };
                if !behind {
                    continue;
                }
                let ahead = if i < p.len() - 1 {
                    let c = p[i + 1];
                    c.dir == b.dir && c.ug_from.is_none() && b.tile + b.dir == c.tile
                } else {
                    tr.goes_on
                };
                out.push((b, ahead));
            }
        }
        out
    }

    /// Straight belts of [item]'s paths a splitter could go across: fed from behind, going on straight ahead, with a
    /// free tile beside it for the splitter's other half. Returns (trunk, other half, heading).
    fn split_spots(&self, item: &str, merge: bool) -> Vec<(Tile, Tile, Dir)> {
        let mut out = vec![];
        for (b, ahead) in self.straights(item) {
            if !ahead {
                continue;
            }
            for side in [b.dir.cw(), b.dir.ccw()] {
                let h = b.tile + side;
                // A merge's other output leads nowhere, inside the box (outside it, a belt between blocks
                // could stand there); nothing feeds a branch's half from behind.
                let keep = if merge { h + b.dir } else { h + b.dir.opposite() };
                if self.free(h) && self.in_box(keep) && self.no_belt(keep) {
                    out.push((b.tile, h, b.dir));
                }
            }
        }
        out
    }

    /// Whether [f] still takes [item] (with [pair_item]: the two of a lane pair) from a path of its own.
    fn open(&self, f: usize, item: &str, pair_item: Option<&str>) -> bool {
        let lane = &self.lanes[f];
        if !lane.items.iter().any(|i| i == item) || pair_item.is_some_and(|p| !lane.items.iter().any(|i| i == p)) {
            return false;
        }
        if self.junction[f].is_some() {
            let its = &self.side_item[f];
            return pair_item.is_none()
                && its.contains(&None)
                && (lane.items.len() == 1 || !its.iter().any(|x| x.as_deref() == Some(item)));
        }
        !self.supplied.contains(&f) && (pair_item.is_some() || lane.items.len() == 1)
    }

    /// Whether [st] finishes a path into [f]: into its head straight on, or onto a free side of its junction.
    fn reaches(&self, f: usize, st: &Step) -> bool {
        let lane = &self.lanes[f];
        let Some(j) = self.junction[f] else { return st.tile + st.dir == lane.head && st.dir == lane.dir };
        let ds = &self.side_dir[f];
        let taken = ds[0].or(ds[1]);
        st.tile + st.dir == j && st.dir.axis() != lane.dir.axis() && Some(st.dir) != taken
    }

    /// [p] as a path into one of [cands] (each still open): which it reached, and the junction side it takes.
    fn into(&self, p: Vec<Step>, cands: &[usize], port: Option<Tile>, split: Option<Split>, item: &str, rate: f64) -> Routed {
        let last = *p.last().unwrap();
        let f = *cands.iter().find(|&&f| self.reaches(f, &last)).expect("a lane the path reaches");
        if self.junction[f].is_none() {
            return Routed { feed: Some(f), ..Routed::new(p, port, split) };
        }
        Routed {
            feed: Some(f),
            side: self.side_item[f].iter().position(|x| x.is_none()).map_or(-1, |i| i as i32),
            takes: true,
            rate: jmin(rate, self.demand(f, item)),
            ..Routed::new(p, port, split)
        }
    }

    /// The path of [item] already routed that [t] is on (its index).
    fn tree_at(&self, item: &str, t: Tile) -> Option<usize> {
        self.trees.get(item)?.iter().position(|tr| tr.steps.iter().any(|st| st.tile == t))
    }

    // An input: from the ring on its side, straight in, to a belt heading into an input belt's head, onto a free
    // side of an input belt's junction (carrying at most a lane's worth there), or into the free half of a
    // splitter across the belt of an input of its item already routed (a merge; its other output leads nowhere).
    // ([module]: only into that column's belt; [trunk]: only merging into the item's first path, the trunk.)
    fn route_in(&self, port: i32, item: &str, pair_item: Option<&str>, module: i32, trunk: bool) -> Option<Routed> {
        let dd = self.sides[&port];
        // A lane pair's two belts join right outside its port when the factory has no room for that next to the
        // supplier: the ring tiles beside it stay free of other ports.
        let starts: Vec<Step> = self
            .ring_tiles(dd)
            .into_iter()
            .filter(|t| {
                !self.used.contains(t)
                    && !self.occ.contains(t)
                    && !self.all_exits.contains(t)
                    && (pair_item.is_none() || [*t + dd.cw(), *t + dd.ccw()].iter().all(|n| !self.used.contains(n)))
            })
            .map(|t| Step::new(t, dd.opposite()))
            .collect();
        let port_rate = self.s.port_rate(port);
        let cands: Vec<usize> = if trunk {
            vec![]
        } else {
            self.feeds
                .iter()
                .copied()
                .filter(|&f| {
                    (module < 0 || self.lanes[f].module == module)
                        && self.open(f, item, pair_item)
                        && (self.junction[f].is_none() || jmin(port_rate, self.demand(f, item)) <= self.s.lane_cap * 0.98)
                })
                .collect()
        };
        if !cands.is_empty() {
            let p = self.path(&starts, &|st| cands.iter().any(|&f| self.reaches(f, st)))?;
            let first = p[0].tile;
            return Some(self.into(p, &cands, Some(first), None, item, port_rate));
        }
        if pair_item.is_some() || self.trees.get(item).is_none_or(|t| t.is_empty()) {
            return None;
        }
        // A merge adds to its side's lane: it stays within a lane's worth there (a trunk branches off before).
        let merges: Vec<(Tile, Tile, Dir)> = self
            .split_spots(item, true)
            .into_iter()
            .filter(|&(t, _, _)| {
                let tr = self.tree_at(item, t);
                if trunk {
                    return tr == Some(0);
                }
                let Some(tr) = tr else { return module < 0 };
                let tr = &self.trees[item][tr];
                if module >= 0 && tr.feed.map(|f| self.lanes[f].module) != Some(module) {
                    return false;
                }
                tr.side < 0
                    || tr.feed.is_none()
                    || self.side_load[tr.feed.unwrap()][tr.side as usize] + port_rate <= self.s.lane_cap * 0.98
            })
            .collect();
        let by_half: IndexMap<Tile, (Tile, Tile, Dir)> = merges.iter().map(|m| (m.1, *m)).collect();
        let p = self.path(&starts, &|st| by_half.get(&(st.tile + st.dir)).is_some_and(|&(_, _, h)| st.dir == h))?;
        let last = *p.last().unwrap();
        let (t, hf, d2) = by_half[&(last.tile + last.dir)];
        let split = Split { trunk: t, half: hf, dir: d2, item: item.to_string(), pair: false };
        // The merge's other output must lead nowhere: not onto this path.
        let ahead = split.half + split.dir;
        if p.iter().any(|st| st.tile == ahead || st.ug_from == Some(ahead)) {
            return None;
        }
        let tr = self.tree_at(item, split.trunk).map(|i| &self.trees[item][i]);
        let first = p[0].tile;
        Some(Routed {
            feed: tr.and_then(|t| t.feed),
            side: tr.map_or(-1, |t| t.side),
            rate: port_rate,
            merge_end: true,
            ..Routed::new(p, Some(first), Some(split))
        })
    }

    /// Starts of a path at the ends of [lanes]: a belt pushed into from each end, heading on or turning.
    fn end_starts(&self, lanes: &[usize]) -> Vec<Step> {
        lanes
            .iter()
            .map(|&l| &self.lanes[l])
            .filter(|l| {
                self.in_box(l.exit)
                    && !self.occ.contains(&l.exit)
                    && !self.used.contains(&l.exit)
                    && !self.reserved.contains(&l.exit)
            })
            .flat_map(|l| [l.dir, l.dir.cw(), l.dir.ccw()].map(|d| Step::new(l.exit, d)))
            .collect()
    }

    /// Branches off [item]'s paths: splitters across them whose free half starts a path. Returns (trunk, half,
    /// heading).
    fn branches(&self, item: &str) -> Vec<(Tile, Tile, Dir)> {
        self.split_spots(item, false)
    }

    fn branch_starts(&self, bs: &[(Tile, Tile, Dir)]) -> Vec<Step> {
        bs.iter()
            .flat_map(|&(_, half, h)| {
                let st = half + h;
                if self.free(st) {
                    vec![Step::new(st, h), Step::new(st, h.cw()), Step::new(st, h.ccw())]
                } else {
                    vec![]
                }
            })
            .collect()
    }

    // An ingredient's belt that has no port of its own left: a branch off a path of the item already routed, into
    // its head or onto its junction (a lane pair's belt: off the pair's path, both lanes along).
    // ([after_merges]: off the trunk only, after every splitter on it, so that each branch shares what all ports
    // bring.)
    fn route_branch(&self, item: &str, pair_item: Option<&str>, after_merges: bool) -> Option<Routed> {
        let cands: Vec<usize> = self
            .feeds
            .iter()
            .copied()
            .filter(|&f| {
                self.open(f, item, pair_item)
                    && (self.junction[f].is_none() || self.demand(f, item) <= self.s.lane_cap * 0.98)
            })
            .collect();
        if cands.is_empty() {
            return None;
        }
        let mut bs = self.branches(item);
        if after_merges {
            let trunk = self.trees.get(item)?.first()?;
            let idx: HashMap<Tile, usize> = trunk.steps.iter().enumerate().map(|(i, st)| (st.tile, i)).collect();
            let last: i64 = self
                .splits
                .iter()
                .filter(|s| s.item == item)
                .filter_map(|s| idx.get(&s.trunk))
                .max()
                .map_or(-1, |&i| i as i64);
            bs.retain(|(t, _, _)| idx.get(t).map_or(-1, |&i| i as i64) > last);
        }
        let pair = pair_item.is_some();
        // A splitter right before the head: its free half feeds the belt straight away.
        let heads = |half: Tile, h: Dir, f: usize| {
            self.junction[f].is_none() && half + h == self.lanes[f].head && h == self.lanes[f].dir
        };
        if let Some(&(t, half, h)) = bs.iter().find(|&&(_, half, h)| cands.iter().any(|&f| heads(half, h, f))) {
            let f = *cands.iter().find(|&&f| heads(half, h, f)).unwrap();
            let split = Split { trunk: t, half, dir: h, item: item.to_string(), pair };
            return Some(Routed { feed: Some(f), ..Routed::new(vec![], None, Some(split)) });
        }
        let p = self.path(&self.branch_starts(&bs), &|st| cands.iter().any(|&f| self.reaches(f, st)))?;
        let first = p[0].tile;
        let &(t, hf, d2) = bs.iter().find(|&&(_, half, h)| half + h == first).unwrap();
        let split = Split { trunk: t, half: hf, dir: d2, item: item.to_string(), pair };
        // Nothing of this path may feed the branch's half from behind.
        let behind = split.half + split.dir.opposite();
        if p.iter().any(|st| st.tile == behind || st.ug_from == Some(behind)) {
            return None;
        }
        Some(self.into(p, &cands, None, Some(split), item, f64::MAX))
    }

    /// The last step of a path out on side [dd]: onto the ring there, heading out.
    fn leaves(&self, st: &Step, dd: Dir) -> bool {
        let nt = st.tile + st.dir;
        self.side_of_ring(nt) == Some(dd)
            && st.dir == dd
            && !self.used.contains(&nt)
            && !self.occ.contains(&nt)
            && !self.all_exits.contains(&nt)
    }

    // An output: a belt pushed into from the end of a product belt not yet routed (or of an input belt carrying
    // only the item, passing on), or a branch off a splitter across a straight belt of the item already routed,
    // to a belt on the ring of its side heading out. (Kotlin's fromEnds.)
    fn out_of_ends(&self, dd: Dir, ends: &[usize]) -> Option<Routed> {
        // A belt end already on the ring: it is the port if it is on the right side.
        if let Some(&l) = ends.iter().find(|&&l| {
            let lane = &self.lanes[l];
            !self.in_box(lane.exit)
                && self.side_of_ring(lane.exit) == Some(dd)
                && lane.dir == dd
                && !self.used.contains(&lane.exit)
        }) {
            let exit = self.lanes[l].exit;
            return Some(Routed { drain: Some(l), ..Routed::new(vec![Step::new(exit, dd)], Some(exit), None) });
        }
        let from: Vec<usize> = ends.iter().copied().filter(|&l| self.in_box(self.lanes[l].exit)).collect();
        if from.is_empty() {
            return None;
        }
        let mut p = self.path(&self.end_starts(&from), &|st| self.leaves(st, dd))?;
        let port_tile = p.last().unwrap().tile + dd;
        let drain = *from.iter().find(|&&l| self.lanes[l].exit == p[0].tile).unwrap();
        p.push(Step::new(port_tile, dd));
        Some(Routed { drain: Some(drain), ..Routed::new(p, Some(port_tile), None) })
    }

    fn branch_out(&self, dd: Dir, item: &str) -> Option<Routed> {
        let bs = self.branches(item);
        // A branch whose half points straight out of the box on the port's side is the port itself.
        if let Some(&(t, half, h)) = bs.iter().find(|&&(_, half, h)| {
            let st = half + h;
            h == dd
                && self.side_of_ring(st) == Some(dd)
                && !self.used.contains(&st)
                && !self.occ.contains(&st)
                && !self.all_exits.contains(&st)
        }) {
            let split = Split { trunk: t, half, dir: h, item: item.to_string(), pair: false };
            return Some(Routed::new(vec![Step::new(half + h, dd)], Some(half + h), Some(split)));
        }
        let mut p = self.path(&self.branch_starts(&bs), &|st| self.leaves(st, dd))?;
        let port_tile = p.last().unwrap().tile + dd;
        let first = p[0].tile;
        let &(t, hf, d2) = bs.iter().find(|&&(_, half, h)| half + h == first).unwrap();
        let split = Split { trunk: t, half: hf, dir: d2, item: item.to_string(), pair: false };
        let behind = split.half + split.dir.opposite();
        if p.iter().any(|st| st.tile == behind || st.ug_from == Some(behind)) {
            return None;
        }
        p.push(Step::new(port_tile, dd));
        Some(Routed::new(p, Some(port_tile), Some(split)))
    }

    fn route_out(&self, port: i32, item: &str, pass: bool, merged: bool) -> Option<Routed> {
        let dd = self.sides[&port];
        if pass {
            let ends: Vec<usize> = self
                .feeds
                .iter()
                .copied()
                .filter(|&f| self.lanes[f].items.len() == 1 && self.lanes[f].items[0] == item && !self.drained.contains(&f))
                .collect();
            return self.out_of_ends(dd, &ends).or_else(|| self.branch_out(dd, item));
        }
        // [merged]: the product belts meet first and every port after the first branches off (ports whose rates
        // are not what each belt carries).
        let ends: Vec<usize> = if merged && self.trees.get(item).is_some_and(|t| !t.is_empty()) {
            vec![]
        } else {
            self.drains.iter().copied().filter(|l| !self.drained.contains(l)).collect()
        };
        if !ends.is_empty() {
            self.out_of_ends(dd, &ends)
        } else {
            self.branch_out(dd, item)
        }
    }

    // A product belt without a port of its own: from its end into the free half of a splitter across a straight
    // belt of the product already routed (its other output leading nowhere), or sideloaded onto one.
    fn route_merge(&self, l: usize) -> Option<Routed> {
        if !self.in_box(self.lanes[l].exit) {
            return None;
        }
        let item = self.s.product.as_str();
        let by_half: IndexMap<Tile, (Tile, Tile, Dir)> =
            self.split_spots(item, true).into_iter().map(|m| (m.1, m)).collect();
        let side_targets: IndexMap<Tile, Step> = self.straights(item).into_iter().map(|(b, _)| (b.tile, b)).collect();
        let p = self.path(&self.end_starts(&[l]), &|st| {
            let nt = st.tile + st.dir;
            by_half.get(&nt).is_some_and(|&(_, _, h)| st.dir == h)
                || side_targets.get(&nt).is_some_and(|b| st.dir.axis() != b.dir.axis())
        })?;
        let last = *p.last().unwrap();
        let nt = last.tile + last.dir;
        let split = by_half
            .get(&nt)
            .filter(|&&(_, _, h)| last.dir == h)
            .map(|&(t, hf, d2)| Split { trunk: t, half: hf, dir: d2, item: item.to_string(), pair: false });
        if let Some(sp) = &split {
            let ahead = sp.half + sp.dir;
            if p.iter().any(|st| st.tile == ahead || st.ug_from == Some(ahead)) {
                return None;
            }
        }
        let merge_end = split.is_some();
        let sideloads = if split.is_none() { Some(nt) } else { None };
        Some(Routed { drain: Some(l), sideloads, merge_end, ..Routed::new(p, None, split) })
    }

    fn book(&mut self, r: &Routed, item: &str) {
        for st in &r.steps {
            self.used.insert(st.tile);
            if let Some(a) = st.ug_from {
                self.used.insert(a);
                let axis = st.dir.axis() as usize;
                let mut c = a;
                loop {
                    self.spans[axis].insert(c);
                    if c == st.tile {
                        break;
                    }
                    c = c + st.dir;
                }
                self.ug_ends[axis].insert(a);
                self.ug_ends[axis].insert(st.tile);
            }
        }
        let f = r.feed;
        if let Some(first) = r.steps.first() {
            let end = self
                .drains
                .iter()
                .chain(self.feeds.iter())
                .copied()
                .find(|&l| r.split.is_none() && first.tile == self.lanes[l].exit && (r.drain.is_none() || r.drain == Some(l)));
            let last = r.steps.last().unwrap();
            let tree = Tree {
                steps: r.steps.clone(),
                fed_behind: end.is_some_and(|l| first.dir == self.lanes[l].dir),
                goes_on: !r.merge_end
                    && f.is_some_and(|f| self.junction[f].is_none() && last.tile + last.dir == self.lanes[f].head),
                side: r.side,
                feed: f,
            };
            self.trees.entry(item.to_string()).or_default().push(tree);
        }
        if let Some(f) = f {
            if self.junction[f].is_some() && r.side >= 0 {
                self.side_load[f][r.side as usize] += r.rate;
                if r.takes {
                    self.side_item[f][r.side as usize] = Some(item.to_string());
                    self.side_dir[f][r.side as usize] = Some(r.steps.last().unwrap().dir);
                }
            }
            if self.junction[f].is_none() && !r.merge_end {
                self.supplied.insert(f);
            }
        }
        if let Some(l) = r.drain {
            self.drained.insert(l);
        }
        if let Some(t) = r.sideloads {
            self.sideloaded.insert(t);
        }
        if let Some(sp) = &r.split {
            self.splits.push(sp.clone());
            self.used.insert(sp.half);
            // A merge's free half leads nowhere: nothing may stand in front of it; nothing may feed a branch's half.
            let keep = if r.merge_end { sp.half + sp.dir } else { sp.half + sp.dir.opposite() };
            if self.in_box(keep) && !self.occ.contains(&keep) {
                self.reserved.insert(keep);
            }
        }
    }

    /// The fluid's header pipes, once the belts are routed: from its first port to the top of a pipe column, then
    /// from those pipes to the other columns' tops, then the other ports onto them; pipe-to-ground pairs pass
    /// under belts. The pipes and the fluid's sources, or none.
    fn route_pipes(&self) -> Option<(Vec<PlacedEntity>, Vec<SourceSpec>)> {
        let Some(fl) = self.d.fluid.as_deref() else { return Some((vec![], vec![])) };
        let fnet = self.net_of.get(fl).copied();
        let mut taken: HashSet<Tile> = HashSet::new();
        // Plain pipes of the network: anything pipe-like beside them joins it. (A Java HashSet: the next search
        // starts from them in its order.)
        let mut plain: JSet<Tile> = JSet::new();
        let mut spans_p: [HashSet<Tile>; 2] = [HashSet::new(), HashSet::new()];
        let mut lines: [HashSet<Tile>; 2] = [self.ug_line[0].clone(), self.ug_line[1].clone()];
        let halves: HashSet<Tile> = self.splits.iter().map(|s| s.half).collect();
        let mut out: Vec<PlacedEntity> = vec![];
        let pfree = |t: Tile, taken: &HashSet<Tile>| {
            self.in_box(t)
                && !self.occ.contains(&t)
                && !self.used.contains(&t)
                && !halves.contains(&t)
                && !self.reserved.contains(&t)
                && !taken.contains(&t)
                && !self.conn_tiles.contains(&t)
                && !self.feed_exits.contains(&t)
        };
        let search = |starts: &[Tile],
                      goal: &dyn Fn(Tile) -> bool,
                      taken: &HashSet<Tile>,
                      lines: &[HashSet<Tile>; 2],
                      spans_p: &[HashSet<Tile>; 2]|
         -> Option<Vec<PipeStep>> {
            let mut q: Search<PipeStep, (Tile, Option<Dir>)> = Search::new();
            for &t in starts {
                let st = PipeStep { tile: t, exit: None, from: None };
                q.visit((t, None), st, None, 0);
            }
            while let Some((c, cur)) = q.poll() {
                if c > q.cost[&(cur.tile, cur.exit)] {
                    continue;
                }
                if cur.exit.is_none() && goal(cur.tile) {
                    return Some(q.trace(cur));
                }
                let dirs: Vec<Dir> = match cur.exit {
                    Some(e) => vec![e],
                    None => Dir::ALL.to_vec(),
                };
                for dd in dirs {
                    let nt = cur.tile + dd;
                    if !pfree(nt, taken) {
                        continue;
                    }
                    q.visit((nt, None), PipeStep { tile: nt, exit: None, from: None }, Some(cur), c + 1);
                    let axis = dd.axis() as usize;
                    if spans_p[axis].contains(&nt) {
                        continue;
                    }
                    for k in 1..=gc::PIPE_TO_GROUND_GAP + 1 {
                        let e = nt.step(dd, k);
                        if !self.in_box(e) || lines[axis].contains(&e) || spans_p[axis].contains(&e) {
                            break;
                        }
                        if pfree(e, taken) {
                            q.visit((e, Some(dd)), PipeStep { tile: e, exit: Some(dd), from: Some(nt) }, Some(cur), c + k + 3);
                        }
                    }
                }
            }
            None
        };
        let pipe = |name: &str, kind: Kind, t: Tile, dir: Dir| PlacedEntity {
            fluid: Some(fl.to_string()),
            net: fnet,
            ..PlacedEntity::new(name, kind, t.x, t.y, dir)
        };
        let book = |path: &[PipeStep],
                        out: &mut Vec<PlacedEntity>,
                        taken: &mut HashSet<Tile>,
                        plain: &mut JSet<Tile>,
                        lines: &mut [HashSet<Tile>; 2],
                        spans_p: &mut [HashSet<Tile>; 2]| {
            for st in path {
                if let Some(exit) = st.exit {
                    let a = st.from.unwrap();
                    out.push(pipe(gc::PIPE_TO_GROUND, Kind::PipeUg, a, exit.opposite()));
                    out.push(pipe(gc::PIPE_TO_GROUND, Kind::PipeUg, st.tile, exit));
                    taken.insert(a);
                    taken.insert(st.tile);
                    let axis = exit.axis() as usize;
                    lines[axis].insert(a);
                    lines[axis].insert(st.tile);
                    let mut t = a;
                    loop {
                        spans_p[axis].insert(t);
                        if t == st.tile {
                            break;
                        }
                        t = t + exit;
                    }
                } else if !plain.contains(&st.tile) {
                    out.push(pipe(gc::PIPE, Kind::Pipe, st.tile, Dir::N));
                    taken.insert(st.tile);
                    plain.insert(st.tile);
                }
            }
        };
        let mut sources: Vec<SourceSpec> = vec![];
        let mut left: HashSet<Tile> = self.pipe_tops.iter().copied().collect();
        for (i, &p) in self.s.fluid_ports.iter().enumerate() {
            let side = self.sides[&p];
            // The port's pipe stands on the ring; the first port leads to a column's top, later ones join the pipes.
            let starts: Vec<Tile> = self
                .ring_tiles(side)
                .into_iter()
                .filter(|t| {
                    !self.used.contains(t) && !self.occ.contains(t) && !self.all_exits.contains(t) && !taken.contains(t)
                })
                .collect();
            let port_start = starts.iter().any(|&t| pfree(t + side.opposite(), &taken));
            if starts.is_empty() || !port_start {
                return None;
            }
            // From the ring a path may only step into the box.
            let path = {
                let goal = |t: Tile| {
                    if i == 0 {
                        left.contains(&t)
                    } else {
                        self.in_box(t) && Dir::ALL.iter().any(|&d| plain.contains(&(t + d)))
                    }
                };
                search(&starts, &goal, &taken, &lines, &spans_p)?
            };
            book(&path, &mut out, &mut taken, &mut plain, &mut lines, &mut spans_p);
            for st in &path {
                left.remove(&st.tile);
            }
            sources.push(SourceSpec { fluid: true, port: p, ..SourceSpec::new(path[0].tile, fl, self.s.port_rate(p)) });
            if i == 0 {
                while !left.is_empty() {
                    let starts: Vec<Tile> = plain.iter().copied().filter(|&t| self.in_box(t)).collect();
                    let more = search(&starts, &|t| left.contains(&t), &taken, &lines, &spans_p)?;
                    book(&more, &mut out, &mut taken, &mut plain, &mut lines, &mut spans_p);
                    for st in &more {
                        left.remove(&st.tile);
                    }
                }
            }
        }
        if !left.is_empty() {
            return None;
        }
        Some((out, sources))
    }
}

#[allow(clippy::too_many_arguments)]
fn try_column(
    g: &GameTables,
    data: &RootData,
    config: &RunConfiguration,
    plan: &ProductionPlan,
    s: &ColumnSpec,
    d: &Design,
    sides: &HashMap<i32, Dir>,
    h_top: i32,
    h_bot: i32,
    v: &Variant,
    bypass: bool,
    // Rows between an input junction and its belt's head (straight belts).
    jk: i32,
    // How each ingredient reaches several columns (see [feedings]).
    feeding: &HashMap<String, Feeding>,
) -> Option<TrialResult> {
    let t0 = Instant::now();
    TRIES.fetch_add(1, Ordering::Relaxed);
    let n = plan.machines.len() as i32;
    let m = d.modules;
    let sp = d.sides_per();
    let units = d.units(n);
    let unit = d.unit;
    let (mw, mh) = (d.mw, d.mh);
    // With beacons a column of them stands outside each column of machines (and between two columns).
    let o = s.beacon.as_ref().map_or(0, |b| b.size);
    if let Some(b) = &s.beacon {
        if !in_beacon_range(b, 0, 0, o + d.gap(), 0, mw, mh) {
            return None;
        }
    }
    let beacon_rows = match &s.beacon {
        None => None,
        Some(b) => Some(beacon_rows(b, s.need, d.gap(), mw, mh, unit, units)?),
    };
    let mut beacon_xs: Vec<i32> = vec![];
    let mut x0s: Vec<i32> = vec![];
    let mut cx = 0;
    for j in 0..m {
        if o > 0 {
            beacon_xs.push(cx);
            cx += o;
        } else if j > 0 && d.shares_outer() {
            cx -= 1; // the outer product belt between them is shared
        }
        x0s.push(cx);
        cx += d.module_width();
    }
    if o > 0 && !d.one_sided {
        beacon_xs.push(cx);
        cx += o;
    }
    let core_w = cx;
    let w = core_w + if bypass { 1 } else { 0 };
    let core0 = h_top;
    let core1 = h_top + unit * units; // first row below the column
    let h = core1 + h_bot;
    let net_of: HashMap<String, i32> = plan.nets.iter().map(|n| (n.item.clone(), n.id)).collect();

    let mut lanes: Vec<Lane> = vec![];
    let mut feeds: Vec<usize> = vec![];
    let mut drains: Vec<usize> = vec![];
    let drain_at = |x: i32, lanes: &mut Vec<Lane>, drains: &mut Vec<usize>| -> usize {
        if let Some(&l) = drains.iter().find(|&&l| lanes[l].x == x) {
            return l;
        }
        lanes.push(Lane::new(x, v.b_dirs[drains.len()], vec![s.product.clone()], -1, core0, core1));
        drains.push(lanes.len() - 1);
        lanes.len() - 1
    };
    let feed = |x: i32, dir: Dir, items: &[String], j: i32, lanes: &mut Vec<Lane>, feeds: &mut Vec<usize>| -> usize {
        lanes.push(Lane::new(x, dir, items.to_vec(), j, core0, core1));
        feeds.push(lanes.len() - 1);
        lanes.len() - 1
    };
    let mut side_geo: Vec<Vec<Side>> = (0..m).map(|_| vec![]).collect();
    let pw = if d.fluid.is_some() { 1 } else { 0 };
    for j in 0..m {
        let x0 = x0s[j as usize];
        let geo = &mut side_geo[j as usize];
        match d.style {
            Style::Narrow => {
                let xm = x0 + pw;
                let a = feed(xm + mw + if v.a_near { 1 } else { 2 }, Dir::S, &d.belts[0], j, &mut lanes, &mut feeds);
                drain_at(xm + mw + if v.a_near { 2 } else { 1 }, &mut lanes, &mut drains);
                geo.push(Side {
                    mx: xm,
                    inner: xm + mw,
                    outer: None,
                    toward: Dir::E,
                    ins: d.side_ins(g, config, if v.a_near { 1 } else { 2 }, 0),
                    feed_of: FeedOf::One(a),
                    pipe_x: if pw > 0 { Some(x0) } else { None },
                    orient: d.orients.first().cloned(),
                });
                if !d.one_sided {
                    geo.push(Side {
                        mx: xm + mw + 4,
                        inner: xm + mw + 3,
                        outer: None,
                        toward: Dir::W,
                        ins: d.side_ins(g, config, if v.a_near { 2 } else { 1 }, 0),
                        feed_of: FeedOf::One(a),
                        pipe_x: if pw > 0 { Some(xm + 2 * mw + 4) } else { None },
                        orient: d.orients.get(1).cloned(),
                    });
                }
            }
            Style::Cast => {
                let xm = x0 + pw;
                drain_at(xm + mw + 1, &mut lanes, &mut drains);
                geo.push(Side {
                    mx: xm,
                    inner: xm + mw,
                    outer: None,
                    toward: Dir::E,
                    ins: d.side_ins(g, config, 1, 0),
                    feed_of: FeedOf::None,
                    pipe_x: Some(x0),
                    orient: d.orients.first().cloned(),
                });
                if !d.one_sided {
                    geo.push(Side {
                        mx: xm + mw + 3,
                        inner: xm + mw + 2,
                        outer: None,
                        toward: Dir::W,
                        ins: d.side_ins(g, config, 1, 0),
                        feed_of: FeedOf::None,
                        pipe_x: Some(xm + 2 * mw + 3),
                        orient: d.orients.get(1).cloned(),
                    });
                }
            }
            Style::Split => {
                let a = feed(x0 + mw + 3, Dir::S, &d.belts[0], j, &mut lanes, &mut feeds);
                let ins = d.side_ins(g, config, 1, 0);
                drain_at(x0, &mut lanes, &mut drains);
                geo.push(Side {
                    mx: x0 + 2,
                    inner: x0 + mw + 2,
                    outer: Some(x0 + 1),
                    toward: Dir::E,
                    ins,
                    feed_of: FeedOf::One(a),
                    pipe_x: None,
                    orient: None,
                });
                if !d.one_sided {
                    let ins = d.side_ins(g, config, 1, 0);
                    drain_at(x0 + 2 * mw + 6, &mut lanes, &mut drains);
                    geo.push(Side {
                        mx: x0 + mw + 5,
                        inner: x0 + mw + 4,
                        outer: Some(x0 + 2 * mw + 5),
                        toward: Dir::W,
                        ins,
                        feed_of: FeedOf::One(a),
                        pipe_x: None,
                        orient: None,
                    });
                }
            }
            Style::Wide => {
                let (g1, g2) = if v.swap { (1, 0) } else { (0, 1) };
                let a1 = feed(x0 + mw + 3, Dir::S, &d.belts[g1 as usize], j, &mut lanes, &mut feeds);
                let a2 = feed(x0 + mw + 4, v.a2, &d.belts[g2 as usize], j, &mut lanes, &mut feeds);
                let by_group = FeedOf::ByGroup { g1, a1, a2 };
                let ins = d.side_ins(g, config, 0, g1);
                drain_at(x0, &mut lanes, &mut drains);
                geo.push(Side {
                    mx: x0 + 2,
                    inner: x0 + mw + 2,
                    outer: Some(x0 + 1),
                    toward: Dir::E,
                    ins,
                    feed_of: by_group,
                    pipe_x: None,
                    orient: None,
                });
                if !d.one_sided {
                    let ins = d.side_ins(g, config, 0, g2);
                    drain_at(x0 + 2 * mw + 7, &mut lanes, &mut drains);
                    geo.push(Side {
                        mx: x0 + mw + 6,
                        inner: x0 + mw + 5,
                        outer: Some(x0 + 2 * mw + 6),
                        toward: Dir::W,
                        ins,
                        feed_of: by_group,
                        pipe_x: None,
                        orient: None,
                    });
                }
            }
        }
    }
    if drains.len() != v.b_dirs.len() {
        return None;
    }
    // Machines by column.
    let module_of: Vec<i32> = (0..n).map(|i| (i % (m * sp)) / sp).collect();
    let feeds_of_item: HashMap<&String, i32> = s
        .inputs
        .keys()
        .map(|i| (i, feeds.iter().filter(|&&f| lanes[f].items.contains(i)).count() as i32))
        .collect();
    // Junction of each input belt that has one: the belt jk + 1 tiles before its head, sideloaded from both sides.
    let mut junction: Vec<Option<Tile>> = vec![None; lanes.len()];
    for &f in &feeds {
        let l = &lanes[f];
        if s.junction(&l.items, feeds_of_item[&l.items[0]]) {
            junction[f] = Some(l.head.step(l.dir.opposite(), 1 + jk));
        }
    }
    for &f in &feeds {
        if junction[f].is_some() && (if lanes[f].dir == Dir::S { h_top } else { h_bot }) < 1 + jk {
            return None;
        }
    }
    // Two junctions side by side would meet: each needs the tile beside the other's belt.
    let jts: Vec<Tile> = feeds.iter().filter_map(|&f| junction[f]).collect();
    if jts.iter().any(|a| jts.iter().any(|b| a.y == b.y && (a.x - b.x).abs() == 1)) {
        return None;
    }

    let mut ents: Vec<PlacedEntity> = vec![];
    let mut occ: HashSet<Tile> = HashSet::new();
    let put = |e: PlacedEntity, ents: &mut Vec<PlacedEntity>, occ: &mut HashSet<Tile>| {
        occ.extend(e.rect().iter_tiles());
        ents.push(e);
    };
    let net_for = |items: &[String]| if items.len() == 1 { net_of.get(&items[0]).copied() } else { None };
    let mut machines: Vec<PlacedMachine> = vec![];
    let mut pole_slots: Vec<Tile> = vec![];
    // Per pipe column (by x): the rows of used and of unused fluid connections on it. (A Java HashMap: iterated in its
    // order.)
    let mut pipe_rows: JMap<i32, (Vec<i32>, Vec<i32>)> = JMap::new();
    // Every fluid connection tile of the machines: no header pipe may stand there.
    let mut conn_tiles: HashSet<Tile> = HashSet::new();
    for k in 0..units {
        let y0 = core0 + unit * k;
        for j in 0..m {
            for (si, gs) in side_geo[j as usize].iter().enumerate() {
                let id = (k * m + j) * sp + si as i32;
                let (inner, outer) = &gs.ins;
                let out_start = if (outer.len() as i32) < mh { 1 } else { 0 };
                if id < n {
                    let mi = &plan.machines[id as usize];
                    let rot = Dir::from_ordinal(gs.orient.as_ref().map_or(0, |o| o.rot) as usize);
                    let mirror = gs.orient.as_ref().is_some_and(|o| o.mirror);
                    put(
                        PlacedEntity {
                            recipe: Some(mi.recipe.clone()),
                            w: mw,
                            h: mh,
                            modules: s.modules.clone(),
                            mirror,
                            ..PlacedEntity::new(&mi.machine, Kind::Machine, gs.mx, y0, rot)
                        },
                        &mut ents,
                        &mut occ,
                    );
                    machines.push(PlacedMachine { id, x: gs.mx, y: y0, rot, mirror });
                    if let (Some(px), Some(or)) = (gs.pipe_x, &gs.orient) {
                        let rows = pipe_rows.get_or_insert_with(px, || (vec![], vec![]));
                        rows.0.extend(or.used.iter().map(|u| y0 + u));
                        rows.1.extend(or.unused.iter().map(|u| y0 + u));
                        conn_tiles.extend(connections(g, mi, gs.mx, y0, rot.ordinal() as i32, mirror).iter().map(|c| c.tile));
                    }
                    // Inner track: inputs pick from the middle belts (pickup side towards them), outputs from the
                    // machine.
                    for (i, ins) in inner.iter().enumerate() {
                        let y = y0 + i as i32;
                        let e = if ins.group >= 0 {
                            PlacedEntity {
                                net: net_for(&lanes[gs.feed_of.of(ins.group)].items),
                                ..PlacedEntity::new(&ins.name, Kind::Inserter, gs.inner, y, gs.toward)
                            }
                        } else {
                            PlacedEntity {
                                net: net_of.get(&s.product).copied(),
                                ..PlacedEntity::new(&ins.name, Kind::Inserter, gs.inner, y, gs.toward.opposite())
                            }
                        };
                        put(e, &mut ents, &mut occ);
                    }
                    // Outer track: outputs pick from the machine (towards the middle) and drop on the outer belt.
                    if let Some(ox) = gs.outer {
                        for (i, ins) in outer.iter().enumerate() {
                            put(
                                PlacedEntity {
                                    net: net_of.get(&s.product).copied(),
                                    ..PlacedEntity::new(&ins.name, Kind::Inserter, ox, y0 + out_start + i as i32, gs.toward)
                                },
                                &mut ents,
                                &mut occ,
                            );
                        }
                    }
                }
                // The tracks' tiles no inserter takes (as if the machine stood there), and the rows below the machine.
                for y in y0..y0 + unit {
                    let iy = y - y0;
                    if iy >= inner.len() as i32 {
                        pole_slots.push(Tile::new(gs.inner, y));
                    }
                    if let Some(ox) = gs.outer {
                        if !(out_start..out_start + outer.len() as i32).contains(&iy) {
                            pole_slots.push(Tile::new(ox, y));
                        }
                    }
                    if iy >= mh {
                        for x in gs.mx..gs.mx + mw {
                            pole_slots.push(Tile::new(x, y));
                        }
                    }
                }
            }
        }
    }
    for &l in feeds.iter().chain(drains.iter()) {
        let lane = &lanes[l];
        for y in core0..core1 {
            put(
                PlacedEntity { net: net_for(&lane.items), ..PlacedEntity::new(&s.belt, Kind::Belt, lane.x, y, lane.dir) },
                &mut ents,
                &mut occ,
            );
        }
    }
    // The fluid down each column's outer side, fed from the header above: a pipe on every used connection, pipes
    // between them, and pipe-to-ground pairs past unused connections (which no pipe may touch).
    let mut pipe_tops: Vec<Tile> = vec![];
    // Pipe-to-ground ends per axis: a pair must not have another on its line between its ends.
    let mut ug_line: [HashSet<Tile>; 2] = [HashSet::new(), HashSet::new()];
    if let Some(fl) = &d.fluid {
        if h_top < 1 {
            return None;
        }
        let fnet = net_of.get(fl).copied();
        let pipe = |name: &str, kind: Kind, x: i32, y: i32, dir: Dir| PlacedEntity {
            fluid: Some(fl.clone()),
            net: fnet,
            ..PlacedEntity::new(name, kind, x, y, dir)
        };
        for (&px, rows) in pipe_rows.iter() {
            let mut used_rows = rows.0.clone();
            used_rows.sort();
            let unused: HashSet<i32> = rows.1.iter().copied().collect();
            if used_rows.is_empty() {
                continue;
            }
            pipe_tops.push(Tile::new(px, core0 - 1));
            let mut a = core0 - 1;
            for &b in &used_rows {
                if (a + 1..b).any(|y| unused.contains(&y)) {
                    if b - a < 3 || b - a - 3 > gc::PIPE_TO_GROUND_GAP {
                        return None;
                    }
                    put(pipe(gc::PIPE_TO_GROUND, Kind::PipeUg, px, a + 1, Dir::N), &mut ents, &mut occ);
                    put(pipe(gc::PIPE_TO_GROUND, Kind::PipeUg, px, b - 1, Dir::S), &mut ents, &mut occ);
                    ug_line[1].insert(Tile::new(px, a + 1));
                    ug_line[1].insert(Tile::new(px, b - 1));
                } else {
                    for y in a + 1..b {
                        put(pipe(gc::PIPE, Kind::Pipe, px, y, Dir::N), &mut ents, &mut occ);
                    }
                }
                put(pipe(gc::PIPE, Kind::Pipe, px, b, Dir::N), &mut ents, &mut occ);
                a = b;
            }
        }
        // The pipe columns' other tiles take poles.
        for &px in pipe_rows.keys() {
            for y in core0..core1 {
                if !occ.contains(&Tile::new(px, y)) {
                    pole_slots.push(Tile::new(px, y));
                }
            }
        }
    }
    // Each junction and the straight belts from it to its belt's head.
    for &f in &feeds {
        let Some(j) = junction[f] else { continue };
        let lane = &lanes[f];
        let mut t = j;
        while t != lane.head {
            put(
                PlacedEntity { net: net_for(&lane.items), ..PlacedEntity::new(&s.belt, Kind::Belt, t.x, t.y, lane.dir) },
                &mut ents,
                &mut occ,
            );
            t = t + lane.dir;
        }
    }
    // Beacons beside the machines, a pole in the row between two (the middle of the beacon column).
    let mut beacon_area: HashSet<Tile> = HashSet::new();
    if let (Some(b), Some(rows)) = (&s.beacon, &beacon_rows) {
        for &bx in &beacon_xs {
            for y in core0..core1 {
                for x in bx..bx + o {
                    beacon_area.insert(Tile::new(x, y));
                }
            }
            for &r in &rows.0 {
                put(
                    PlacedEntity {
                        w: o,
                        h: o,
                        modules: Some(b.modules.clone()),
                        ..PlacedEntity::new(&b.name, Kind::Beacon, bx, core0 + r, Dir::N)
                    },
                    &mut ents,
                    &mut occ,
                );
            }
            for &r in &rows.1 {
                pole_slots.push(Tile::new(bx + o / 2, core0 + r));
            }
        }
    }

    let in_box = |t: Tile| (0..w).contains(&t.x) && (0..h).contains(&t.y);
    // Tiles no belt may use: below an input belt's end (leftovers would spill there; a pass-through leaving
    // from there is the exception), and the column's pole slots and beacon gaps (the room of a missing last
    // machine stays free for belts).
    let feed_exits: HashSet<Tile> = feeds.iter().map(|&f| lanes[f].exit).filter(|&t| in_box(t)).collect();
    let all_exits: HashSet<Tile> = feeds.iter().map(|&f| lanes[f].exit).collect();
    let reserved0: HashSet<Tile> =
        pole_slots.iter().chain(beacon_area.iter()).copied().filter(|t| !occ.contains(t)).collect();
    let no_heading: HashMap<Tile, Dir> = drains.iter().map(|&l| (lanes[l].entrance, lanes[l].dir)).collect();
    let core_belts: HashSet<Tile> = feeds
        .iter()
        .chain(drains.iter())
        .flat_map(|&l| (core0..core1).map(move |y| (l, y)))
        .map(|(l, y)| Tile::new(lanes[l].x, y))
        .collect();
    let n_lanes = lanes.len();
    let mut col = Column {
        s,
        d,
        plan,
        sides,
        w,
        h,
        lanes,
        feeds,
        drains,
        module_of,
        net_of,
        junction,
        occ,
        feed_exits,
        all_exits,
        no_heading,
        core_belts,
        conn_tiles,
        ug_line,
        pipe_tops,
        used: HashSet::new(),
        reserved: HashSet::new(),
        spans: [HashSet::new(), HashSet::new()],
        ug_ends: [HashSet::new(), HashSet::new()],
        trees: HashMap::new(),
        side_load: vec![[0.0; 2]; n_lanes],
        side_item: vec![[None, None]; n_lanes],
        side_dir: vec![[None; 2]; n_lanes],
        supplied: HashSet::new(),
        drained: HashSet::new(),
        sideloaded: HashSet::new(),
        splits: vec![],
    };

    // Connections: inputs first (each item's first ports onto its belts' heads or junction sides, the rest merge
    // in), branches to the belts of an item that has fewer ports than belts, then outputs (the first from a product
    // belt's end, the rest branch off, product belts left over merge in), ingredients passing on last; a few
    // orders of each group.
    let paired_ports: HashSet<i32> = s.pairs.iter().flat_map(|&(a, b)| [a, b]).collect();
    // Per item fed as a trunk: its first port (the largest), the one not merging.
    let trunk_head: HashMap<&String, i32> = feeding
        .iter()
        .filter(|(_, f)| **f == Feeding::Trunk)
        .map(|(i, _)| {
            let ps = &s.inputs[i];
            let mut best = ps[0];
            for &p in &ps[1..] {
                if s.port_rate(best) < s.port_rate(p) {
                    best = p;
                }
            }
            (i, best)
        })
        .collect();
    let mut ins: Vec<Conn> = vec![];
    for (i, ps) in &s.inputs {
        for &p in ps.iter().filter(|p| !paired_ports.contains(p)) {
            let module = match feeding.get(i) {
                Some(Feeding::Assign(md)) => md.get(&p).copied().unwrap_or(-1),
                _ => -1,
            };
            ins.push(Conn { module, trunk: trunk_head.get(i).is_some_and(|&h| h != p), ..Conn::new(true, p, i) });
        }
    }
    for &(a, b) in &s.pairs {
        ins.push(Conn { with: b, ..Conn::new(true, a, &s.item_of[&a]) });
    }
    let conn_rate = |c: &Conn| s.port_rate(c.port) + if c.with >= 0 { s.port_rate(c.with) } else { 0.0 };
    ins.sort_by(|a, b| conn_rate(b).total_cmp(&conn_rate(a)));
    let paired_items: HashSet<&String> = paired_ports.iter().map(|p| &s.item_of[p]).collect();
    let feeds_of_item = |i: &String| col.feeds.iter().filter(|&&f| col.lanes[f].items.contains(i)).count() as i32;
    let branch_count = |i: &String, ports: usize| match feeding.get(i) {
        Some(Feeding::Assign(_)) => 0,
        Some(Feeding::Trunk) => feeds_of_item(i) - 1,
        _ => 0.max(feeds_of_item(i) - ports as i32),
    };
    let mut brs: Vec<Conn> = vec![];
    for (i, ps) in s.inputs.iter().filter(|(i, _)| !paired_items.contains(i)) {
        for _ in 0..branch_count(i, ps.len()) {
            brs.push(Conn { branch: true, ..Conn::new(true, -1, i) });
        }
    }
    for &(a, b) in &s.pairs {
        let (ia, ib) = (&s.item_of[&a], &s.item_of[&b]);
        let k = col.feeds.iter().filter(|&&f| col.lanes[f].items.contains(ia) && col.lanes[f].items.contains(ib)).count()
            as i32;
        for _ in 0..0.max(k - 1) {
            brs.push(Conn { with: b, branch: true, ..Conn::new(true, -1, ia) });
        }
    }
    let mut out_ports = s.outputs.clone();
    out_ports.sort_by(|a, b| s.port_rate(*b).total_cmp(&s.port_rate(*a)));
    let outs: Vec<Conn> = out_ports.iter().map(|&p| Conn::new(false, p, &s.product)).collect();
    let mut pass_ports = s.passes.clone();
    pass_ports.sort_by(|a, b| s.port_rate(*b).total_cmp(&s.port_rate(*a)));
    let pass: Vec<Conn> = pass_ports.iter().map(|&p| Conn { pass: true, ..Conn::new(false, p, &s.port_item[&p]) }).collect();
    let rotations = |xs: &[Conn]| -> Vec<Vec<Conn>> {
        if xs.len() <= 1 {
            vec![xs.to_vec()]
        } else {
            (0..xs.len()).map(|i| xs[i..].iter().chain(xs[..i].iter()).cloned().collect()).collect()
        }
    };
    // Product belts without a port of their own merge in once the ports are routed, or (merged) right after the
    // first port, the other ports branching off after them.
    let merges: Vec<Conn> = if col.drains.len() > 1 {
        col.drains.iter().map(|&l| Conn { merge: Some(l), ..Conn::new(false, -1, &s.product) }).collect()
    } else {
        vec![]
    };
    let modes: &[bool] = if col.drains.len() > 1 && outs.len() > 1 { &[false, true] } else { &[false] };
    let cat = |parts: &[&[Conn]]| -> Vec<Conn> { parts.iter().flat_map(|p| p.iter().cloned()).collect() };
    let mut orders: Vec<(Vec<Conn>, bool)> = vec![];
    let mut seen: HashSet<(Vec<Conn>, bool)> = HashSet::new();
    for a in rotations(&ins) {
        for b in rotations(&outs) {
            for &md in modes {
                let bm: Vec<Conn> = if md {
                    cat(&[&b[..b.len().min(1)], &merges, &b[b.len().min(1)..]])
                } else {
                    cat(&[&b, &merges])
                };
                for o in [
                    cat(&[&a, &brs, &bm, &pass]),
                    cat(&[&bm, &a, &brs, &pass]),
                    cat(&[&a, &brs, &pass, &bm]),
                    cat(&[&pass, &a, &brs, &bm]),
                ] {
                    let k = (o, md);
                    if seen.insert(k.clone()) {
                        orders.push(k);
                    }
                }
            }
        }
    }
    orders.truncate(32);
    // Routing is the same for the same first connections: an order starting with ones that failed fails too.
    let mut failed: HashSet<(Vec<Conn>, bool)> = HashSet::new();
    for (order, merged) in &orders {
        let merged = *merged;
        if (1..=order.len()).any(|k| failed.contains(&(order[..k].to_vec(), merged))) {
            continue;
        }
        col.used.clear();
        col.reserved.clear();
        col.spans.iter_mut().for_each(|s| s.clear());
        col.ug_ends.iter_mut().for_each(|s| s.clear());
        col.reserved.extend(reserved0.iter().copied());
        col.trees.clear();
        col.splits.clear();
        col.drained.clear();
        col.sideloaded.clear();
        col.supplied.clear();
        col.side_load.iter_mut().for_each(|x| *x = [0.0; 2]);
        col.side_item.iter_mut().for_each(|x| *x = [None, None]);
        col.side_dir.iter_mut().for_each(|x| *x = [None; 2]);
        let mut got: Vec<(&Conn, Routed)> = vec![];
        let mut ok = true;
        for c in order {
            if c.merge.is_some_and(|l| col.drained.contains(&l)) {
                continue;
            }
            let pair_item: Option<&str> = if c.with >= 0 { Some(s.item_of[&c.with].as_str()) } else { None };
            let r = if c.branch {
                col.route_branch(&c.item, pair_item, feeding.get(&c.item) == Some(&Feeding::Trunk))
            } else if c.input {
                col.route_in(c.port, &c.item, pair_item, c.module, c.trunk)
            } else if let Some(l) = c.merge {
                col.route_merge(l)
            } else {
                col.route_out(c.port, &c.item, c.pass, merged)
            };
            let Some(r) = r else {
                ok = false;
                let at = order.iter().position(|x| x == c).unwrap();
                failed.insert((order[..at + 1].to_vec(), merged));
                if debug() {
                    println!(
                        "  {} {}x{} top {} bot {} {}: {}{} {} port {} ({}) fails after {}",
                        d.label(),
                        w,
                        h,
                        h_top,
                        h_bot,
                        v,
                        if c.input { "in" } else { "out" },
                        if c.branch { " branch" } else { "" },
                        c.item,
                        c.port,
                        sides.get(&c.port).map_or("null".to_string(), |d| d.to_string()),
                        got.len()
                    );
                }
                break;
            };
            col.book(&r, &c.item);
            if c.with >= 0 && !c.branch {
                if let Some(pt) = r.port {
                    let dd = sides[&c.port];
                    col.used.insert(pt + dd.cw());
                    col.used.insert(pt + dd.ccw());
                }
            }
            got.push((c, r));
        }
        if !ok || col.drains.iter().any(|l| !col.drained.contains(l)) {
            continue;
        }
        // Every input belt gets all its items.
        if col.feeds.iter().any(|&f| {
            if col.junction[f].is_some() {
                col.lanes[f].items.iter().any(|it| !col.side_item[f].iter().any(|x| x.as_ref() == Some(it)))
            } else {
                !col.supplied.contains(&f)
            }
        }) {
            continue;
        }
        let Some((pipe_ents, fluid_sources)) = col.route_pipes() else { continue };
        ROUTED.fetch_add(1, Ordering::Relaxed);
        let mut all: Vec<PlacedEntity> = ents.clone();
        all.extend(pipe_ents);
        let trunks: HashSet<Tile> = col.splits.iter().map(|s| s.trunk).collect();
        for (c, r) in &got {
            // (A lane pair's belt carries two items: no net of one.)
            let net = if c.with >= 0 { None } else { col.net_of.get(&c.item).copied() };
            for st in &r.steps {
                if let Some(a) = st.ug_from {
                    all.push(PlacedEntity { net, ..PlacedEntity::new(&s.underground, Kind::UgIn, a.x, a.y, st.dir) });
                    all.push(PlacedEntity { net, ..PlacedEntity::new(&s.underground, Kind::UgOut, st.tile.x, st.tile.y, st.dir) });
                } else if trunks.contains(&st.tile) {
                    // a splitter stands there
                } else {
                    all.push(PlacedEntity { net, ..PlacedEntity::new(&s.belt, Kind::Belt, st.tile.x, st.tile.y, st.dir) });
                }
            }
        }
        for sp in &col.splits {
            all.push(PlacedEntity {
                net: if sp.pair { None } else { col.net_of.get(&sp.item).copied() },
                ..PlacedEntity::new(
                    &s.splitter,
                    Kind::Splitter,
                    sp.trunk.x.min(sp.half.x),
                    sp.trunk.y.min(sp.half.y),
                    sp.dir,
                )
            });
        }
        // A lane pair: its first item on the left lane, the other on the right (looking along the belt into the
        // block).
        let mut sources0: Vec<SourceSpec> = vec![];
        for (c, r) in got.iter().filter(|(c, _)| c.input && !c.branch) {
            let pt = r.port.expect("an input's port");
            if c.with < 0 {
                sources0.push(SourceSpec { port: c.port, ..SourceSpec::new(pt, &c.item, s.port_rate(c.port)) });
            } else {
                sources0.push(SourceSpec { lane: 0, port: c.port, ..SourceSpec::new(pt, &c.item, s.port_rate(c.port)) });
                sources0.push(SourceSpec {
                    lane: 1,
                    port: c.with,
                    ..SourceSpec::new(pt, &s.item_of[&c.with], s.port_rate(c.with))
                });
            }
        }
        sources0.extend(fluid_sources);
        let outputs0: Vec<OutputSpec> = got
            .iter()
            .filter(|(c, _)| !c.input && c.merge.is_none())
            .map(|(c, r)| OutputSpec {
                port: c.port,
                ..OutputSpec::new(r.port.expect("an output's port"), &c.item, s.port_rate(c.port))
            })
            .collect();
        // Port ends that belong to the block (route::with_port_ends): chests, requesters and voids just outside the
        // box.
        let ends = with_port_ends(&all, &sources0, &outputs0, plan, config, w, h);
        if !ends.missing.is_empty() {
            continue;
        }
        let all = ends.entities;
        let sources = ends.sources;
        let outputs = ends.outputs;
        // Poles on the free slots (and free header tiles if those are not enough).
        let taken: HashSet<Tile> = all.iter().flat_map(|e| e.rect().tiles()).collect();
        // (With the room of a missing last machine.)
        let header_free: Vec<Tile> = (0..h)
            .flat_map(|y| (0..w).map(move |x| Tile::new(x, y)))
            .filter(|t| !taken.contains(t) && (t.y < core0 || t.y >= core1 || !reserved0.contains(t)))
            .collect();
        let mut placed = machines.clone();
        placed.sort_by_key(|m| m.id);
        let placement = Placement { w, h, machines: placed };
        let label = format!("template {} {}x{}", d.label(), w, h);
        let layout = if config.power.mode == "none" {
            Layout { label, ..Layout::new(w, h, all) }
        } else {
            // (Ends outside the box: poles beside them too.)
            let mut near_ends: Vec<Tile> = vec![];
            let mut near_seen: HashSet<Tile> = HashSet::new();
            for t in ends.outside.iter() {
                for dy in -2..=2 {
                    for dx in -2..=2 {
                        let nt = Tile::new(t.x + dx, t.y + dy);
                        if !taken.contains(&nt) && near_seen.insert(nt) {
                            near_ends.push(nt);
                        }
                    }
                }
            }
            let cands: Vec<Tile> = pole_slots
                .iter()
                .copied()
                .filter(|t| !taken.contains(t))
                .chain(header_free)
                .chain(near_ends)
                .collect();
            let ps = place_poles(&all, &cands, &config.power.pole, &[]);
            if !ps.ok {
                continue;
            }
            let off = all.len();
            let mut es = all;
            es.extend(ps.poles);
            Layout {
                wires: ps.wires.iter().map(|&(a, b)| (a + off, b + off)).collect(),
                label,
                ..Layout::new(w, h, es)
            }
        };
        let mut outside: HashSet<Tile> = sources.iter().map(|s| s.tile).chain(outputs.iter().map(|o| o.tile)).collect();
        outside.extend(ends.outside.iter().copied());
        outside.extend(
            layout
                .entities
                .iter()
                .filter(|e| e.kind == Kind::Pole)
                .flat_map(|e| e.rect().tiles())
                .filter(|t| !(0..w).contains(&t.x) || !(0..h).contains(&t.y)),
        );
        let vspec =
            validation_spec(data, plan, config, &placement, &sources, config.power.mode != "none", &outside, &outputs);
        VALIDATED.fetch_add(1, Ordering::Relaxed);
        let errs = validate(&layout, &vspec);
        if debug() && !errs.is_empty() {
            println!(
                "  {} {}x{} top {} bot {} {}: invalid {:?}",
                d.label(),
                w,
                h,
                h_top,
                h_bot,
                v,
                errs.iter().take(3).collect::<Vec<_>>()
            );
        }
        if !errs.is_empty() {
            continue;
        }
        let score = score(&layout, config);
        let note = format!(
            "template: {} of {} {} ({}), headers {}/{}{}{}{}",
            d.style.label(),
            n,
            s.machine,
            s.recipe,
            h_top,
            h_bot,
            if m > 1 { format!(", {m} columns") } else { String::new() },
            if d.one_sided { ", one-sided" } else { "" },
            if bypass { ", bypass lane" } else { "" }
        );
        return Some(TrialResult {
            success: true,
            w,
            h,
            seed: 0,
            layout: Some(layout),
            placement: Some(placement),
            errors: vec![],
            route: None,
            score,
            stage: "ok".into(),
            anneal_t0: 0.0,
            millis: t0.elapsed().as_millis() as i64,
            notes: vec![note],
            sources,
            outputs,
            summary: None,
            heat_ports: vec![],
        });
    }
    None
}
