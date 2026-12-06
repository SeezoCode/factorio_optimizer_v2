//! Port of tools/blueprints/testcopy.py build: a test copy of a community blueprint, with feeds on the belts that enter
//! it and sinks on the belts that leave it, for the in-game check (as the optimizer's own test_output_string.txt).
//!
//! - Every belt line start that nothing feeds, on a line carrying items no machine inside makes, gets a loader from an
//!   infinity chest of that item. When the line also carries items made inside (gears dropped next to copper), or two
//!   outside items, each outside item is side-loaded onto its own lane (an empty belt behind keeps the joint straight),
//!   the one item on the lane the inside drops leave free.
//! - Every belt line carrying a product (made and not used inside) that ends open gets a loader into a void chest.
//!
//! What a line carries is worked out from the recipes of the machines that take from it and drop onto it. Fluids are
//! not fed (designs with pipes in or out cannot be run this way yet). Lamps and combinators come out unless asked to
//! stay: they mostly label a design and sit where feeds go.
//!
//! Loaders face the way the items travel, an input loader (belt to chest) too, as the optimizer's test copies do.

use crate::analyze::{analyze, inserter_tiles, AnalyzeOptions};
use crate::gamedata::{BpData, Kind};
use crate::grid::{dir_div, left, opposite, Ent, Grid, DIRS};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Belt -> the loader of its tier (others get an express loader).
const LOADERS: [(&str, &str); 4] = [
    ("transport-belt", "loader"),
    ("fast-transport-belt", "fast-loader"),
    ("express-transport-belt", "express-loader"),
    ("turbo-transport-belt", "turbo-loader"),
];

/// Entities that come out unless --keep-decor (testcopy.py DECOR).
const DECOR: [&str; 8] = [
    "small-lamp",
    "constant-combinator",
    "display-panel",
    "decider-combinator",
    "arithmetic-combinator",
    "selector-combinator",
    "power-switch",
    "programmable-speaker",
];

/// What to build: testcopy.py's options.
#[derive(Clone, Debug, Default)]
pub struct TestCopyOptions {
    /// The products, comma separated (default: what is made and not used inside).
    pub product: Option<String>,
    /// The recipe of furnaces that have none (see [AnalyzeOptions::furnace_recipe]).
    pub furnace_recipe: Option<String>,
    /// Keep lamps and combinators.
    pub keep_decor: bool,
}

/// A feed, a sink, or one that could not be placed: where (the belt tile it serves), what, how.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Placed {
    pub at: [i32; 2],
    pub items: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub how: Option<String>,
}

/// What the test copy got.
#[derive(Clone, Debug, Serialize)]
pub struct Report {
    pub feeds: Vec<Placed>,
    pub sinks: Vec<Placed>,
    pub skipped: Vec<Placed>,
    pub decor_removed: usize,
    /// The products per second the design is planned to make (analyze's supported rate).
    pub planned: IndexMap<String, f64>,
    /// The items it takes per second at that rate.
    pub inputs_per_s: IndexMap<String, f64>,
}

/// The blueprint without its lamps and combinators, and how many came out. Wires to them go too: the 2.0 `wires`
/// list, and 1.1 circuit `connections` inside the entities.
fn strip_decor(bp: &Value) -> (Value, usize) {
    let list = bp.get("entities").and_then(|e| e.as_array()).cloned().unwrap_or_default();
    let is_decor = |e: &Value| e.get("name").and_then(|n| n.as_str()).is_some_and(|n| DECOR.contains(&n));
    let kept: Vec<Value> = list.iter().filter(|e| !is_decor(e)).cloned().collect();
    let removed = list.len() - kept.len();
    if removed == 0 {
        return (bp.clone(), 0);
    }
    let ids: HashSet<i64> = kept.iter().filter_map(|e| e.get("entity_number").and_then(|n| n.as_i64())).collect();
    let kept: Vec<Value> = kept
        .into_iter()
        .map(|mut e| {
            if let Some(c) = e.get_mut("connections") {
                drop_wires_to(c, &ids);
            }
            e
        })
        .collect();
    let mut out = bp.clone();
    out["entities"] = Value::Array(kept);
    if let Some(Value::Array(wires)) = out.get_mut("wires") {
        wires.retain(|w| {
            let end = |k: usize| w.get(k).and_then(|x| x.as_i64()).is_some_and(|n| ids.contains(&n));
            end(0) && end(2)
        });
    }
    (out, removed)
}

/// 1.1 circuit connections: drops every `{entity_id: n}` whose entity is gone.
fn drop_wires_to(v: &mut Value, ids: &HashSet<i64>) {
    match v {
        Value::Array(a) => {
            a.retain(|x| x.get("entity_id").and_then(|n| n.as_i64()).is_none_or(|n| ids.contains(&n)));
            a.iter_mut().for_each(|x| drop_wires_to(x, ids));
        }
        Value::Object(m) => m.values_mut().for_each(|x| drop_wires_to(x, ids)),
        _ => {}
    }
}

fn step(t: (i32, i32), d: usize, k: i32) -> (i32, i32) {
    let (dx, dy) = DIRS[d];
    (t.0 + dx * k, t.1 + dy * k)
}

/// The entities added and the tiles taken.
struct Placer<'a> {
    occupied: HashSet<(i32, i32)>,
    added: Vec<(Value, Vec<(i32, i32)>)>,
    div: i64,
    data: &'a BpData,
}

impl Placer<'_> {
    fn free(&self, tiles: &[(i32, i32)]) -> bool {
        tiles.iter().all(|t| !self.occupied.contains(t))
    }

    fn put(&mut self, name: &str, tiles: &[(i32, i32)], d: usize, extra: Option<Map<String, Value>>) {
        let x0 = tiles.iter().map(|t| t.0).min().expect("a tile");
        let x1 = tiles.iter().map(|t| t.0).max().expect("a tile");
        let y0 = tiles.iter().map(|t| t.1).min().expect("a tile");
        let y1 = tiles.iter().map(|t| t.1).max().expect("a tile");
        let mut e = Map::new();
        e.insert("name".into(), json!(name));
        e.insert("position".into(), json!({"x": (x0 + x1 + 1) as f64 / 2.0, "y": (y0 + y1 + 1) as f64 / 2.0}));
        if d != 0 {
            e.insert("direction".into(), json!(d as i64 * self.div));
        }
        e.extend(extra.unwrap_or_default());
        self.occupied.extend(tiles.iter().copied());
        self.added.push((Value::Object(e), tiles.to_vec()));
    }

    /// Takes back everything added after [mark] entities.
    fn rollback(&mut self, mark: usize) {
        for (_, tiles) in self.added.drain(mark..) {
            for t in tiles {
                self.occupied.remove(&t);
            }
        }
    }

    /// An infinity chest of [item] (none: one that deletes what it gets).
    fn chest(&mut self, tile: (i32, i32), item: Option<&str>) {
        let mut s = Map::new();
        s.insert("remove_unfiltered_items".into(), json!(true));
        if let Some(item) = item {
            s.insert("filters".into(), json!([{"index": 1, "name": item, "count": 50, "mode": "exactly"}]));
        }
        let mut extra = Map::new();
        extra.insert("infinity_settings".into(), Value::Object(s));
        self.put("infinity-chest", &[tile], 0, Some(extra));
    }

    fn loader(&mut self, name: &str, tiles: &[(i32, i32)], d: usize, io: &str) {
        let mut extra = Map::new();
        extra.insert("type".into(), json!(io));
        self.put(name, tiles, d, Some(extra));
    }

    /// A loader (and its chest) behind the entry [tile] of a line travelling [d], further back along a straight belt
    /// when the near tiles are taken; or, into a belt (not a splitter, which takes nothing from the side, nor an
    /// underground belt, which takes one lane), from either side: the entry becomes a curve, which keeps both lanes full.
    fn feed_straight(&mut self, tile: (i32, i32), d: usize, item: &str, lname: &str, belt: &str, sides: bool) -> bool {
        for k in 0..9 {
            for away in [opposite(d), left(d), opposite(left(d))] {
                if away != opposite(d) && (k == 0 || !sides) {
                    continue; // from the side, the loader needs a belt tile to curve into the entry
                }
                let into = opposite(away);
                let ext: Vec<(i32, i32)> = (1..=k).map(|j| step(tile, away, j)).collect();
                let (a, b, c) = (step(tile, away, k + 1), step(tile, away, k + 2), step(tile, away, k + 3));
                let mut all = ext.clone();
                all.extend([a, b, c]);
                if self.free(&all) {
                    for t in ext {
                        self.put(belt, &[t], into, None);
                    }
                    self.loader(lname, &[a, b], into, "output");
                    self.chest(c, Some(item));
                    return true;
                }
            }
        }
        false
    }

    /// [lanes]: (left lane item, right lane item), one or both. A straight belt back from the entry; k tiles back each
    /// item is side-loaded onto its lane by a loader beside it (a belt behind that tile keeps it straight, not a curve).
    fn feed_lanes(&mut self, tile: (i32, i32), d: usize, lanes: &[(Lane, String)], belt: &str, lname: &str) -> bool {
        let back = opposite(d);
        for k in 1..10 {
            let ext: Vec<(i32, i32)> = (1..=k + 1).map(|j| step(tile, back, j)).collect();
            let joint = ext[k as usize - 1];
            // Per lane: the side it is loaded from, its item, and the side belt, loader (2 tiles) and chest tiles.
            type SidePlan<'a> = (usize, &'a str, [(i32, i32); 4]);
            let plan: Vec<SidePlan> = lanes
                .iter()
                .map(|(lane, item)| {
                    let side = if *lane == Lane::Left { left(d) } else { opposite(left(d)) };
                    let s0 = step(joint, side, 1);
                    (side, item.as_str(), [s0, step(s0, side, 1), step(s0, side, 2), step(s0, side, 3)])
                })
                .collect();
            if !self.free(&ext) || !plan.iter().all(|p| self.free(&p.2)) {
                continue;
            }
            for t in ext {
                self.put(belt, &[t], d, None);
            }
            for (side, item, tiles) in plan {
                let into = opposite(side);
                self.put(belt, &[tiles[0]], into, None);
                self.loader(lname, &[tiles[1], tiles[2]], into, "output");
                self.chest(tiles[3], Some(item));
            }
            return true;
        }
        false
    }

    /// A loader into a void chest after the end [tile] of a line travelling [d], further on along a straight belt
    /// when the near tiles are taken.
    fn sink(&mut self, tile: (i32, i32), d: usize, lname: &str, belt: &str) -> bool {
        for k in 0..9 {
            let ext: Vec<(i32, i32)> = (1..=k).map(|j| step(tile, d, j)).collect();
            let (a, b, c) = (step(tile, d, k + 1), step(tile, d, k + 2), step(tile, d, k + 3));
            let mut all = ext.clone();
            all.extend([a, b, c]);
            if self.free(&all) {
                for t in ext {
                    self.put(belt, &[t], d, None);
                }
                self.loader(lname, &[a, b], d, "input");
                self.chest(c, None);
                return true;
            }
        }
        false
    }

    /// The belt of a belt-line entity's tier ("fast-underground-belt" -> "fast-transport-belt"), an express belt when
    /// that is no belt.
    fn belt_of(&self, name: &str) -> String {
        let b = name.replace("underground-belt", "transport-belt").replace("splitter", "transport-belt");
        if self.data.kind(&b) == Kind::Belt {
            b
        } else {
            "express-transport-belt".into()
        }
    }

    fn loader_of(&self, name: &str) -> String {
        let b = self.belt_of(name);
        LOADERS.iter().find(|(n, _)| *n == b).map_or("express-loader", |(_, l)| l).to_string()
    }
}

/// A lane of a belt, facing along it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane {
    Left,
    Right,
}

fn lanes_str(lanes: &[(Lane, String)]) -> String {
    lanes
        .iter()
        .map(|(l, i)| format!("{}={i}", if *l == Lane::Left { "L" } else { "R" }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The test copy ({"blueprint": ...}) of blueprint [bp] (the object under "blueprint") and what was fed.
pub fn build(bp: &Value, data: &BpData, o: &TestCopyOptions) -> (Value, Report) {
    let (bp, decor_removed) = if o.keep_decor { (bp.clone(), 0) } else { strip_decor(bp) };
    let div = dir_div(&bp);
    let grid = Grid::new(&bp, data, o.furnace_recipe.as_deref());
    let m = analyze(
        &bp,
        data,
        &AnalyzeOptions { product: o.product.clone(), furnace_recipe: o.furnace_recipe.clone(), research_prod: 0.0 },
    );
    let targets: BTreeSet<&str> = m.products_supported.keys().map(|s| s.as_str()).collect();
    let lines = grid.belt_lines(data);
    let beltish: Vec<&Ent> = grid.ents.iter().filter(|e| e.kind.is_belt()).collect();
    let recipe_of = |e: &Ent| e.recipe.as_deref().and_then(|r| data.recipe(r)).filter(|_| e.kind.is_machine());

    // Who takes from and drops onto each belt line.
    let mut takes: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new(); // machine -> lines it takes from
    let mut dropped: HashMap<usize, BTreeSet<String>> = HashMap::new(); // line -> items dropped onto it
    let mut drop_lanes: HashMap<usize, (usize, usize)> = HashMap::new(); // line -> inside drops on (left, right)
    let mut di: HashMap<usize, BTreeSet<String>> = HashMap::new(); // machine -> items it gets by direct insertion
    for ins in grid.ents.iter().filter(|e| e.kind == Kind::Inserter) {
        let (s, d, _) = inserter_tiles(ins, data);
        let (src, dst) = (grid.at(s), grid.at(d));
        match (src, dst) {
            (Some(a), Some(b)) if a.kind.is_belt() && recipe_of(b).is_some() => {
                takes.entry(b.i).or_default().insert(lines[&a.i]);
            }
            (Some(a), Some(b)) if recipe_of(a).is_some() => {
                let items: BTreeSet<String> = recipe_of(a)
                    .expect("checked")
                    .products
                    .iter()
                    .filter(|p| !data.is_fluid(&p.name))
                    .map(|p| p.name.clone())
                    .collect();
                if b.kind.is_belt() {
                    let line = lines[&b.i];
                    dropped.entry(line).or_default().extend(items);
                    // The inserter stands on one side of the belt and drops onto the far lane.
                    let side = ((ins.x - d.0).signum(), (ins.y - d.1).signum());
                    let l = DIRS[left(b.dir)];
                    let e = drop_lanes.entry(line).or_default();
                    if side == l {
                        e.1 += 1;
                    } else if side == (-l.0, -l.1) {
                        e.0 += 1;
                    }
                } else if b.kind.is_machine() {
                    di.entry(b.i).or_default().extend(items);
                }
            }
            _ => {}
        }
    }

    // Outside items each line must carry: the belt-fed ingredients of its takers that nothing drops onto it.
    let none = BTreeSet::new();
    let mut need: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for (mi, ls) in &takes {
        let r = recipe_of(&grid.ents[*mi]).expect("takers have recipes");
        let on_lines: BTreeSet<&String> = ls.iter().flat_map(|c| dropped.get(c).unwrap_or(&none)).collect();
        let d = di.get(mi).unwrap_or(&none);
        need.insert(
            *mi,
            r.ingredients
                .iter()
                .filter(|g| !g.is_fluid() && !data.is_fluid(&g.name))
                .map(|g| g.name.clone())
                .filter(|n| !d.contains(n) && !on_lines.contains(n))
                .collect(),
        );
    }
    // A machine taking from one line: that line carries all of it. Taking from several: what none of them is known to
    // carry goes on those that carry nothing yet, neither from outside nor dropped inside; else on those that carry
    // nothing from outside; else on all of them. (testcopy.py did not look at what is dropped inside, so with two
    // assembler rows each taking carbon from a belt of its own and tungsten from a shared one, which belt got the
    // tungsten depended on which assembler came first.)
    let mut cand: HashMap<usize, BTreeSet<String>> = HashMap::new();
    for (mi, ls) in &takes {
        if ls.len() == 1 {
            cand.entry(*ls.first().expect("one")).or_default().extend(need[mi].iter().cloned());
        }
    }
    for _ in 0..5 {
        for (mi, ls) in &takes {
            if ls.len() < 2 {
                continue;
            }
            let known: BTreeSet<&String> = ls.iter().flat_map(|c| cand.get(c).unwrap_or(&none)).collect();
            let rest: Vec<String> = need[mi].iter().filter(|n| !known.contains(n)).cloned().collect();
            if rest.is_empty() {
                continue;
            }
            let empty: Vec<usize> = ls.iter().copied().filter(|c| cand.get(c).is_none_or(|s| s.is_empty())).collect();
            let bare: Vec<usize> =
                empty.iter().copied().filter(|c| dropped.get(c).is_none_or(|s| s.is_empty())).collect();
            let to: Vec<usize> = match (bare.is_empty(), empty.is_empty()) {
                (false, _) => bare,
                (true, false) => empty,
                (true, true) => ls.iter().copied().collect(),
            };
            for c in to {
                cand.entry(c).or_default().extend(rest.iter().cloned());
            }
        }
    }

    // Underground exits an entrance feeds.
    let paired_out: HashSet<usize> =
        beltish.iter().filter(|e| e.is_ug_in()).filter_map(|e| grid.exit_of(e, data)).collect();
    // Belt-line tiles something pushes into, and from which way (the pusher's travel direction). Only what the tile's
    // entity takes counts: a belt meeting another head-on, or a belt aimed at a splitter's side, feeds nothing.
    let mut fed: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for e in &beltish {
        if e.is_ug_in() || (e.kind == Kind::Loader && e.io.as_deref() == Some("input")) {
            continue; // into the ground, or into a chest
        }
        for t in e.tiles() {
            let n = step(t, e.dir, 1);
            if grid.at(n).is_some_and(|o| o.i != e.i && o.kind.is_belt() && o.accepts(e.dir)) {
                fed.entry(n).or_default().push(e.dir);
            }
        }
    }

    let mut p = Placer { occupied: grid.at.keys().copied().collect(), added: vec![], div, data };
    let mut report = Report {
        feeds: vec![],
        sinks: vec![],
        skipped: vec![],
        decor_removed,
        planned: m.products_supported.clone(),
        inputs_per_s: m.inputs_per_s.clone(),
    };
    for e in &beltish {
        // A loader in the design brings its own items or takes them away: not an entry or an end to serve.
        if e.kind == Kind::Loader {
            continue;
        }
        let c = lines[&e.i];
        let items: Vec<String> = cand.get(&c).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        let dropped_here = dropped.get(&c).cloned().unwrap_or_default();
        let (in_l, in_r) = drop_lanes.get(&c).copied().unwrap_or((0, 0));
        // The one outside item goes on the lane with fewer inside drops.
        let lanes: Option<Vec<(Lane, String)>> = match items.len() {
            1 => Some(vec![(if in_l <= in_r { Lane::Left } else { Lane::Right }, items[0].clone())]),
            2 => Some(vec![(Lane::Left, items[0].clone()), (Lane::Right, items[1].clone())]),
            _ => None,
        };
        let lname = p.loader_of(&e.name);
        let belt = p.belt_of(&e.name);
        let tiles: Vec<(i32, i32)> = e.tiles().collect();
        for &tile in &tiles {
            // Entries: a line start nothing feeds. An underground exit is fed through the ground, unless no entrance
            // pairs with it (a tileable design's neighbour feeds it): then it takes a feed behind it like a belt.
            if e.is_ug_out() && paired_out.contains(&e.i) {
                continue;
            }
            let arrivals = if e.kind == Kind::Splitter {
                tiles.iter().any(|t| fed.contains_key(t))
            } else {
                fed.contains_key(&tile)
            };
            if arrivals || items.is_empty() {
                continue;
            }
            let (ok, how) = if e.is_ug_out() {
                // An exit takes items only through the ground: an entrance right behind it, the feed behind that.
                let back = step(tile, opposite(e.dir), 1);
                let mark = p.added.len();
                let mut ok = p.free(&[back]);
                if ok {
                    let mut extra = Map::new();
                    extra.insert("type".into(), json!("input"));
                    p.put(&e.name, &[back], e.dir, Some(extra));
                    ok = if items.len() == 1 && dropped_here.is_empty() {
                        p.feed_straight(back, e.dir, &items[0], &lname, &belt, false)
                    } else {
                        lanes.as_ref().is_some_and(|l| p.feed_lanes(back, e.dir, l, &belt, &lname))
                    };
                    if !ok {
                        p.rollback(mark); // no entrance without a feed behind it
                    }
                }
                (ok, "underground entrance + loader".to_string())
            } else if items.len() == 1 && dropped_here.is_empty() {
                let sides = e.kind == Kind::Belt;
                (p.feed_straight(tile, e.dir, &items[0], &lname, &belt, sides), "loader".to_string())
            } else {
                let how = match &lanes {
                    Some(l) => format!("lanes {}", lanes_str(l)),
                    None => format!("{} outside items: no plan for more than two", items.len()),
                };
                (lanes.as_ref().is_some_and(|l| p.feed_lanes(tile, e.dir, l, &belt, &lname)), how)
            };
            let at = [tile.0, tile.1];
            if ok {
                report.feeds.push(Placed { at, items: items.clone(), how: Some(how) });
            } else {
                report.skipped.push(Placed { at, items: items.clone(), how: Some(format!("no room/plan ({how})")) });
            }
        }
        // Ends: a line carrying a product, at a tile pushing into nothing.
        let products: Vec<String> = dropped_here.iter().filter(|i| targets.contains(i.as_str())).cloned().collect();
        if products.is_empty() || e.is_ug_in() {
            continue;
        }
        for &tile in &tiles {
            if grid.at(step(tile, e.dir, 1)).is_some() {
                continue; // it goes on, or into a machine or a chest: not an open end
            }
            if p.sink(tile, e.dir, &lname, &belt) {
                report.sinks.push(Placed { at: [tile.0, tile.1], items: products.clone(), how: None });
            } else {
                report.skipped.push(Placed {
                    at: [tile.0, tile.1],
                    items: dropped_here.iter().cloned().collect(),
                    how: Some("no room to sink".into()),
                });
            }
        }
    }

    let mut out = bp.clone();
    let mut ents: Vec<Value> = bp.get("entities").and_then(|e| e.as_array()).cloned().unwrap_or_default();
    let n = ents.iter().filter_map(|e| e.get("entity_number").and_then(|x| x.as_i64())).max().unwrap_or(0);
    for (k, (mut e, _)) in p.added.into_iter().enumerate() {
        e["entity_number"] = json!(n + k as i64 + 1);
        ents.push(e);
    }
    out["entities"] = Value::Array(ents);
    let label = bp.get("label").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).unwrap_or("blueprint");
    out["label"] = json!(format!("{label} (test feeds)"));
    (json!({ "blueprint": out }), report)
}

/// The blueprint string of a blueprint object ({"blueprint": ...}).
pub fn encode(obj: &Value) -> String {
    fo_core::emit::encode::compress_and_encode(&serde_json::to_string(obj).expect("JSON"))
}

/// The lines testcopy.py printed to stderr: each feed, sink and skipped one, and the planned rate.
pub fn report_lines(r: &Report) -> Vec<String> {
    let items = |p: &Placed| format!("[{}]", p.items.join(", "));
    let mut out = vec![];
    for f in &r.feeds {
        out.push(format!("feed {} at ({},{}): {}", items(f), f.at[0], f.at[1], f.how.as_deref().unwrap_or("")));
    }
    for f in &r.sinks {
        out.push(format!("sink {} at ({},{})", items(f), f.at[0], f.at[1]));
    }
    for f in &r.skipped {
        out.push(format!("SKIPPED {} at ({},{}): {}", items(f), f.at[0], f.at[1], f.how.as_deref().unwrap_or("")));
    }
    if r.decor_removed > 0 {
        out.push(format!("left out {} lamps and combinators (--keep-decor keeps them)", r.decor_removed));
    }
    out.push(format!("planned products/s: {}", crate::analyze::rates_line(&r.planned)));
    out
}
