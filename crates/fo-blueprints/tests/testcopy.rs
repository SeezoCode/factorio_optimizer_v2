//! Test copies: which belts get a feed, of what and on which lane, which get a sink, what is left alone.

mod common;

use common::*;
use fo_blueprints::testcopy::{build, encode as encode_copy, report_lines, Placed, Report, TestCopyOptions};
use fo_blueprints::{decode, Book};
use serde_json::{json, Value};

/// The test copy of [bp], the entities it added (name, tiles' top-left, direction N E S W, type, chest filter) and
/// the report.
fn copy(bp: &Value) -> (Value, Vec<Added>, Report) {
    copy_with(bp, &TestCopyOptions::default())
}

fn copy_with(bp: &Value, o: &TestCopyOptions) -> (Value, Vec<Added>, Report) {
    let (obj, report) = build(bp, data(), o);
    // The entities kept come first, then those added.
    let kept = bp["entities"].as_array().unwrap().len() - report.decor_removed;
    let added = obj["blueprint"]["entities"].as_array().unwrap()[kept..].iter().map(Added::of).collect();
    (obj, added, report)
}

#[derive(Debug, PartialEq)]
struct Added {
    name: String,
    /// Centre.
    at: (f64, f64),
    dir: i64,
    io: Option<String>,
    filter: Option<String>,
}

impl Added {
    fn of(e: &Value) -> Added {
        Added {
            name: e["name"].as_str().unwrap().into(),
            at: (e["position"]["x"].as_f64().unwrap(), e["position"]["y"].as_f64().unwrap()),
            dir: e["direction"].as_i64().unwrap_or(0) / 4,
            io: e["type"].as_str().map(str::to_string),
            filter: e["infinity_settings"]["filters"][0]["name"].as_str().map(str::to_string),
        }
    }
}

fn a(name: &str, at: (f64, f64), dir: usize, io: Option<&str>, filter: Option<&str>) -> Added {
    Added { name: name.into(), at, dir: dir as i64, io: io.map(str::to_string), filter: filter.map(str::to_string) }
}

fn placed(at: [i32; 2], items: &[&str], how: Option<&str>) -> Placed {
    Placed { at, items: items.iter().map(|s| s.to_string()).collect(), how: how.map(str::to_string) }
}

/// A gear assembler: iron in on a belt below (x 0..2, y 4, going east), gears out onto a belt above (y -2).
fn gears() -> Value {
    blueprint(
        "gears",
        vec![
            belt(0, 4, E),
            belt(1, 4, E),
            belt(2, 4, E),
            machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
            inserter("inserter", 1, 3, S),
            inserter("inserter", 1, -1, S),
            belt(0, -2, E),
            belt(1, -2, E),
            belt(2, -2, E),
        ],
    )
}

#[test]
fn a_feed_where_the_input_belt_starts_and_a_sink_where_the_product_belt_ends() {
    let (obj, added, r) = copy(&gears());
    assert_eq!(r.feeds, vec![placed([0, 4], &["iron-plate"], Some("loader"))]);
    assert_eq!(r.sinks, vec![placed([2, -2], &["iron-gear-wheel"], None)]);
    assert!(r.skipped.is_empty());
    assert_eq!(
        added,
        vec![
            // A loader on the two tiles behind the start, facing along the belt, and a chest of iron behind it.
            a("loader", (-1.0, 4.5), E, Some("output"), None),
            a("infinity-chest", (-2.5, 4.5), 0, None, Some("iron-plate")),
            // A loader taking the gears off the end, into a chest that deletes them.
            a("loader", (4.0, -1.5), E, Some("input"), None),
            a("infinity-chest", (5.5, -1.5), 0, None, None),
        ]
    );
    assert_eq!(obj["blueprint"]["label"], "gears (test feeds)");
    assert_eq!(obj["blueprint"]["entities"][9]["entity_number"], 10);
    assert_eq!(obj["blueprint"]["entities"][10]["infinity_settings"]["remove_unfiltered_items"], true);
    assert_close(r.planned["iron-gear-wheel"], 1.5);
    // It round-trips as a blueprint string.
    assert_eq!(decode(&encode_copy(&obj)).unwrap(), obj);
}

#[test]
fn further_back_when_the_tiles_behind_are_taken() {
    let mut bp = gears();
    let mut c = chest(-1, 4);
    c["entity_number"] = json!(10);
    bp["entities"].as_array_mut().unwrap().push(c);
    let (_, added, r) = copy(&bp);
    assert_eq!(r.feeds, vec![placed([0, 4], &["iron-plate"], Some("loader"))]);
    // Straight back is blocked at once, and north of the start is the assembler: a belt curves in from the south
    // (the start becomes a curve, which keeps both lanes full).
    assert_eq!(added[0], a("transport-belt", (0.5, 5.5), N, None, None));
    assert_eq!(added[1], a("loader", (0.5, 7.0), N, Some("output"), None));
}

/// Gears made inside go onto a belt (dropped from its north side, onto its right lane), a red science assembler
/// takes gears and copper from it: copper comes from outside, side-loaded onto the left lane.
///
/// ```text
/// >>>   >>>     y -2: iron in (x 0..2), science out (x 4..6)
///  i     i      y -1
/// GGG   RRR     y 0..2
///  i     i      y 3
/// >>>>>>>>      y 4
/// ```
fn red_science() -> Value {
    let mut e = vec![
        belt(0, -2, E),
        belt(1, -2, E),
        belt(2, -2, E),
        machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
        inserter("inserter", 1, -1, N),
        inserter("inserter", 1, 3, N),
        machine("assembling-machine-2", "automation-science-pack", 4, 0),
        inserter("inserter", 5, 3, S),
        inserter("inserter", 5, -1, S),
        belt(4, -2, E),
        belt(5, -2, E),
        belt(6, -2, E),
    ];
    e.extend((0..8).map(|x| belt(x, 4, E)));
    blueprint("red science", e)
}

#[test]
fn an_outside_item_goes_on_the_lane_the_inside_drops_leave_free() {
    let (_, added, r) = copy(&red_science());
    assert_eq!(
        r.feeds,
        vec![
            placed([0, -2], &["iron-plate"], Some("loader")),
            placed([0, 4], &["copper-plate"], Some("lanes L=copper-plate")),
        ]
    );
    assert_eq!(r.sinks, vec![placed([6, -2], &["automation-science-pack"], None)]);
    // Behind the start: two straight belts; on the first, from the north (its left), the copper is side-loaded.
    let lanes: Vec<&Added> = added.iter().filter(|x| x.at.1 >= 0.0 && x.at.0 < 0.0).collect();
    assert_eq!(
        lanes,
        vec![
            &a("transport-belt", (-0.5, 4.5), E, None, None),
            &a("transport-belt", (-1.5, 4.5), E, None, None),
            &a("transport-belt", (-0.5, 3.5), S, None, None),
            &a("loader", (-0.5, 2.0), S, Some("output"), None),
            &a("infinity-chest", (-0.5, 0.5), 0, None, Some("copper-plate")),
        ]
    );
}

#[test]
fn two_outside_items_one_on_each_lane() {
    // Circuits from one belt carrying both cables and iron from outside.
    let mut e = vec![machine("assembling-machine-2", "electronic-circuit", 0, 0), inserter("inserter", 1, 3, S)];
    e.extend((0..3).map(|x| belt(x, 4, E)));
    let (_, added, r) = copy(&blueprint("circuits", e));
    assert_eq!(
        r.feeds,
        vec![placed([0, 4], &["copper-cable", "iron-plate"], Some("lanes L=copper-cable, R=iron-plate"))]
    );
    let chests: Vec<(f64, f64, String)> = added
        .iter()
        .filter(|x| x.name == "infinity-chest")
        .map(|x| (x.at.0, x.at.1, x.filter.clone().unwrap()))
        .collect();
    // Left of an eastward belt is north.
    assert_eq!(chests, vec![(-0.5, 0.5, "copper-cable".into()), (-0.5, 8.5, "iron-plate".into())]);
}

/// A gear assembler fed by a belt that starts at an underground exit with no entrance (a tileable design's neighbour
/// would feed it), and [blocked]: a chest where the feed would go.
fn from_an_exit(blocked: bool) -> Value {
    let mut e = vec![
        underground(0, 4, E, "output"),
        belt(1, 4, E),
        belt(2, 4, E),
        machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
        inserter("inserter", 1, 3, S),
    ];
    if blocked {
        e.push(chest(-3, 4));
    }
    blueprint("exit", e)
}

#[test]
fn an_unpaired_exit_gets_an_entrance_and_a_feed_behind_it() {
    let (_, added, r) = copy(&from_an_exit(false));
    assert_eq!(r.feeds, vec![placed([0, 4], &["iron-plate"], Some("underground entrance + loader"))]);
    assert_eq!(
        added,
        vec![
            a("underground-belt", (-0.5, 4.5), E, Some("input"), None),
            a("loader", (-2.0, 4.5), E, Some("output"), None),
            a("infinity-chest", (-3.5, 4.5), 0, None, Some("iron-plate")),
        ]
    );
}

#[test]
fn no_entrance_is_left_behind_when_its_feed_does_not_fit() {
    // (testcopy.py left the entrance there with nothing behind it.)
    let (_, added, r) = copy(&from_an_exit(true));
    assert!(r.feeds.is_empty());
    assert_eq!(r.skipped, vec![placed([0, 4], &["iron-plate"], Some("no room/plan (underground entrance + loader)"))]);
    assert!(added.is_empty(), "{added:?}");
}

#[test]
fn a_belt_meeting_another_head_on_is_not_fed_by_it() {
    // An eastward belt (x 0..1) ends against a westward one (x 2), which a gear assembler takes iron from: the
    // westward belt still needs a feed (testcopy.py counted the head-on belt as feeding it).
    let e = vec![
        belt(0, 4, E),
        belt(1, 4, E),
        belt(2, 4, W),
        machine("assembling-machine-2", "iron-gear-wheel", 1, 0),
        inserter("inserter", 2, 3, S),
    ];
    let (_, added, r) = copy(&blueprint("head-on", e));
    assert_eq!(r.feeds, vec![placed([2, 4], &["iron-plate"], Some("loader"))]);
    assert_eq!(added[0], a("loader", (4.0, 4.5), W, Some("output"), None));
}

#[test]
fn a_loader_in_the_design_feeds_its_belt() {
    // The design brings its own loader: no feed (testcopy.py put another behind it).
    let e = vec![
        loader(-2, 4, E, "output"),
        belt(0, 4, E),
        belt(1, 4, E),
        belt(2, 4, E),
        machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
        inserter("inserter", 1, 3, S),
    ];
    let (_, added, r) = copy(&blueprint("own loader", e));
    assert!(r.feeds.is_empty() && r.skipped.is_empty(), "{r:?}");
    assert!(added.is_empty());
}

#[test]
fn a_splitter_is_fed_from_behind_only() {
    // A splitter starts the line; behind one of its inputs stands a chest. That input is not fed from the side (a
    // splitter takes nothing there; testcopy.py put a belt there): it is reported instead.
    let e = vec![
        splitter(0, 3, E), // tiles (0,3) (0,4)
        belt(1, 4, E),
        belt(2, 4, E),
        machine("assembling-machine-2", "iron-gear-wheel", 1, 0),
        inserter("inserter", 2, 3, S),
        chest(-1, 4),
    ];
    let (_, added, r) = copy(&blueprint("splitter", e));
    assert_eq!(r.feeds, vec![placed([0, 3], &["iron-plate"], Some("loader"))]);
    assert_eq!(r.skipped, vec![placed([0, 4], &["iron-plate"], Some("no room/plan (loader)"))]);
    assert_eq!(
        added,
        vec![
            a("loader", (-1.0, 3.5), E, Some("output"), None),
            a("infinity-chest", (-2.5, 3.5), 0, None, Some("iron-plate"))
        ]
    );
}

#[test]
fn lamps_and_combinators_come_out_with_their_wires() {
    let mut bp = gears();
    let ents = bp["entities"].as_array_mut().unwrap();
    ents.push(json!({"entity_number": 10, "name": "small-lamp", "position": {"x": -0.5, "y": 4.5}}));
    ents.push(json!({"entity_number": 11, "name": "constant-combinator", "position": {"x": 5.5, "y": 5.0}}));
    bp["wires"] = json!([[10, 1, 11, 1], [4, 1, 5, 1]]);
    let (obj, added, r) = copy(&bp);
    assert_eq!(r.decor_removed, 2);
    assert_eq!(obj["blueprint"]["wires"], json!([[4, 1, 5, 1]]));
    // The entities added are numbered on from the largest number left.
    assert_eq!(obj["blueprint"]["entities"][9]["entity_number"], 10);
    // The lamp stood where the feed goes.
    assert_eq!(added[0], a("loader", (-1.0, 4.5), E, Some("output"), None));
    let (obj, _, r) = copy_with(&bp, &TestCopyOptions { keep_decor: true, ..Default::default() });
    assert_eq!(r.decor_removed, 0);
    assert_eq!(obj["blueprint"]["wires"].as_array().unwrap().len(), 2);
    assert!(report_lines(&r).iter().any(|l| l.starts_with("feed [iron-plate] at (0,4): loader")));
}

#[test]
fn a_book_entry_works_the_same() {
    let book = json!({"blueprint_book": {"blueprints": [{"index": 4, "blueprint": gears()}]}});
    let b: Book = fo_blueprints::pick(&book, Some("4")).unwrap();
    let (_, r) = build(b.blueprint, data(), &TestCopyOptions::default());
    assert_eq!(r.feeds.len(), 1);
}

/// Two red science assemblers, each taking gears from a belt of its own (a gear assembler drops them there) and
/// copper from a belt they share. [reversed]: the entities in the other order.
///
/// ```text
///  GGG   GGG     y -6..-4: gear assemblers
///   i     i      y -3
///  >>>   >>>     y -2: gear belts X and Y
///   i     i      y -1
///  RRR   RRR     y 0..2
///   i     i      y 3
///  >>>>>>>>      y 4: the shared belt Z
/// ```
fn shared_copper(reversed: bool) -> Value {
    let mut e = vec![];
    for x in [0, 4] {
        e.push(machine("assembling-machine-2", "iron-gear-wheel", x, -6));
        e.push(inserter("inserter", x + 1, -3, N));
        e.extend((x..x + 3).map(|bx| belt(bx, -2, E)));
        e.push(inserter("inserter", x + 1, -1, N));
        e.push(machine("assembling-machine-2", "automation-science-pack", x, 0));
        e.push(inserter("inserter", x + 1, 3, S));
    }
    e.extend((0..8).map(|x| belt(x, 4, E)));
    if reversed {
        e.reverse();
    }
    blueprint("shared copper", e)
}

#[test]
fn an_outside_item_goes_on_the_belt_that_carries_nothing_else() {
    for reversed in [false, true] {
        let (_, _, r) = copy(&shared_copper(reversed));
        // Copper on the shared belt only; the gear belts carry what is dropped on them.
        assert_eq!(r.feeds, vec![placed([0, 4], &["copper-plate"], Some("loader"))], "reversed: {reversed}");
        assert!(r.skipped.is_empty());
    }
}
