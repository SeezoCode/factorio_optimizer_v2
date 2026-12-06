//! analyze on hand-made blueprints whose answers are worked out by hand: footprint, parts, throughput with modules,
//! beacons and quality, the supported rate and what limits it, products with probabilities, furnaces, inserter links,
//! layout patterns and belt lines.

mod common;

use common::*;
use fo_blueprints::analyze::{ascii_map, products_per_craft, text};
use fo_blueprints::grid::Grid;
use fo_blueprints::{analyze, AnalyzeOptions, Metrics};
use serde_json::{json, Value};

fn run(bp: &Value) -> Metrics {
    analyze(bp, data(), &AnalyzeOptions::default())
}

fn rate(m: &indexmap::IndexMap<String, f64>, k: &str) -> f64 {
    *m.get(k).unwrap_or_else(|| panic!("no {k} in {m:?}"))
}

/// An assembler 2 making gears: iron in from a belt below, gears out into a chest above.
///
/// ```text
///  C      y -2
///  i      y -1  (picks up south, from the machine)
/// AAA     y 0..2
///  i      y 3   (picks up south, from the belt)
/// >>>     y 4
/// ```
fn gear_assembler() -> Value {
    blueprint(
        "gears",
        vec![
            machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
            belt(0, 4, E),
            belt(1, 4, E),
            belt(2, 4, E),
            inserter("inserter", 1, 3, S),
            inserter("inserter", 1, -1, S),
            chest(1, -2),
        ],
    )
}

#[test]
fn footprint_parts_and_rate_of_one_assembler() {
    let m = run(&gear_assembler());
    assert_eq!(m.bbox, [3, 7]);
    assert_eq!(m.area, 21);
    assert_eq!(m.covered_tiles, 15);
    assert_close(m.density, 15.0 / 21.0);
    assert_eq!(m.entities, 7);
    assert_eq!(m.machines.get("assembling-machine-2 [iron-gear-wheel]"), Some(&1));
    assert_eq!((m.n_machines, m.beacons, m.belt_tiles, m.n_inserters, m.n_poles), (1, 0, 3, 2, 0));
    assert_eq!(m.other.get("wooden-chest"), Some(&1));
    // Crafting speed 0.75, 0.5 s a gear.
    assert_close(rate(&m.products_full_speed, "iron-gear-wheel"), 1.5);
    assert_close(rate(&m.products_supported, "iron-gear-wheel"), 1.5);
    assert_eq!(m.bottleneck, None);
    assert_close(rate(&m.inputs_per_s, "iron-plate"), 3.0);
    let links: Vec<(&str, usize)> = m.inserter_links.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    assert_eq!(links, vec![("belt->machine", 1), ("machine->chest", 1)]);
    assert_eq!(m.patterns, vec!["no splitters", "chest buffers: 0 in, 1 out"]);
    let per = m.per_item_s.as_ref().unwrap();
    assert_close(per.area, 14.0);
    assert_close(per.inserters, 2.0 / 1.5);
    assert_eq!(m.area_per_machine, Some(21.0));
    assert_eq!(m.version, "2.0.10");
}

#[test]
fn the_text_report() {
    let t = text(&run(&gear_assembler()));
    let want = "gears  (game 2.0.10)
  box 3 x 7 = 21 tiles, 71% covered, 7 entities
  machines 1: 1 assembling-machine-2 [iron-gear-wheel]
  belts 3 (3 transport-belt), undergrounds 0, splitters 0 -> 3 belt tiles
  inserters 2 (2 inserter); poles 0
  other (1 wooden-chest)
  products/s full speed: iron-gear-wheel 1.5
  products/s supported:  iron-gear-wheel 1.5
  inputs/s: iron-plate 3
  per item/s: 14.0 tiles, 0.667 machines, 0.0 beacons, 2.0 belt tiles, 1.33 inserters, 0.0 poles
  21.0 tiles per machine
  inserters: belt->machine 1, machine->chest 1
  * no splitters
  * chest buffers: 0 in, 1 out";
    assert_eq!(t, want);
}

#[test]
fn the_map() {
    let m = ascii_map(&gear_assembler(), data());
    let lines: Vec<&str> = m.lines().collect();
    assert!(lines[0].starts_with("origin (0,-2); A=iron-gear-wheel;"), "{}", lines[0]);
    assert_eq!(&lines[1..], &[" C", " i", "AAA", "AAA", "AAA", " i", ">>>"]);
}

#[test]
fn modules_and_a_beacon() {
    // Assembler 3 (speed 1.25) with two productivity modules 3 (-15% speed, +10% productivity each), and a beacon
    // with two speed modules 3 (+50% each, times its distribution effectivity 1.5): speed x (1 - 0.3 + 1.5) = 2.2.
    let bp = blueprint(
        "modules",
        vec![
            with_modules(
                machine("assembling-machine-3", "iron-gear-wheel", 0, 0),
                &[("productivity-module-3", "normal", 2)],
            ),
            beacon(3, 0, &[("speed-module-3", "normal", 2)]),
        ],
    );
    let m = run(&bp);
    let crafts = 1.25 * 2.2 / 0.5;
    assert_close(rate(&m.products_full_speed, "iron-gear-wheel"), crafts * 1.2);
    assert_close(rate(&m.inputs_per_s, "iron-plate"), crafts * 2.0);
    assert_eq!(m.machines_in_beacon_reach, 1);
    assert_eq!(m.patterns.last().unwrap(), "beacons: 1.0 per machine, each reaches 1.0 machines");
}

#[test]
fn two_beacons_share_by_the_square_root() {
    // Each of two beacons gives 1.5 / sqrt(2) of its modules' +100%.
    let bp = blueprint(
        "two beacons",
        vec![
            machine("assembling-machine-3", "iron-gear-wheel", 0, 0),
            beacon(3, 0, &[("speed-module-3", "normal", 2)]),
            beacon(-3, 0, &[("speed-module-3", "normal", 2)]),
        ],
    );
    let m = run(&bp);
    let speed = 1.0 + 2.0 * 1.5 / 2f64.sqrt();
    assert_close(rate(&m.products_full_speed, "iron-gear-wheel"), 1.25 * speed / 0.5);
    assert_eq!(m.pattern_counts.beacons_per_machine, Some(2.0));
}

#[test]
fn beacon_reach_is_three_tiles() {
    // Its 9 x 9 area (3 tiles out from its own 3 x 3) reaches a machine two tiles off, not one three tiles off.
    let near = blueprint(
        "near",
        vec![
            machine("assembling-machine-3", "iron-gear-wheel", 0, 0),
            beacon(5, 0, &[("speed-module-3", "normal", 2)]),
        ],
    );
    let far = blueprint(
        "far",
        vec![
            machine("assembling-machine-3", "iron-gear-wheel", 0, 0),
            beacon(6, 0, &[("speed-module-3", "normal", 2)]),
        ],
    );
    assert_eq!(run(&near).machines_in_beacon_reach, 1);
    assert_eq!(run(&far).machines_in_beacon_reach, 0);
    assert_close(rate(&run(&far).products_full_speed, "iron-gear-wheel"), 2.5);
}

#[test]
fn quality_of_machines_modules_and_beacons() {
    // A legendary assembler 3 (speed 3.125) with a legendary speed module 3 (+50% x 2.5).
    let mut m =
        with_modules(machine("assembling-machine-3", "iron-gear-wheel", 0, 0), &[("speed-module-3", "legendary", 1)]);
    m["quality"] = json!("legendary");
    let got = run(&blueprint("legendary", vec![m]));
    assert_close(rate(&got.products_full_speed, "iron-gear-wheel"), 3.125 * 2.25 / 0.5);
    // A legendary beacon: distribution effectivity 1.5 + 0.2 x 5.
    let mut b = beacon(3, 0, &[("speed-module-3", "normal", 2)]);
    b["quality"] = json!("legendary");
    let got = run(&blueprint("legendary beacon", vec![machine("assembling-machine-3", "iron-gear-wheel", 0, 0), b]));
    assert_close(rate(&got.products_full_speed, "iron-gear-wheel"), 1.25 * 3.5 / 0.5);
}

#[test]
fn modules_in_the_old_format() {
    // 1.1 blueprints: 8 directions, modules as {"name": count}.
    let mut e = machine("assembling-machine-3", "iron-gear-wheel", 0, 0);
    e["items"] = json!({"speed-module-3": 2});
    let mut bp = blueprint("1.1", vec![e]);
    bp["version"] = json!((1i64 << 48) | (1 << 32) | (100 << 16));
    let m = run(&bp);
    assert_close(rate(&m.products_full_speed, "iron-gear-wheel"), 1.25 * 2.0 / 0.5);
    assert_eq!(m.version, "1.1.100");
}

/// A cable assembler feeding a circuit assembler by direct insertion (assemblers 1, speed 0.5): 2 cables/s made,
/// 3 wanted.
fn cable_and_circuit() -> Value {
    blueprint(
        "circuits",
        vec![
            machine("assembling-machine-1", "copper-cable", 0, 0),
            machine("assembling-machine-1", "electronic-circuit", 4, 0),
            inserter("inserter", 3, 1, W),
        ],
    )
}

#[test]
fn the_supported_rate_and_what_limits_it() {
    let m = run(&cable_and_circuit());
    // Cables are used inside: the circuits are the product.
    assert_eq!(m.products_full_speed.keys().collect::<Vec<_>>(), vec!["electronic-circuit"]);
    assert_close(rate(&m.products_full_speed, "electronic-circuit"), 1.0);
    assert_close(rate(&m.products_supported, "electronic-circuit"), 2.0 / 3.0);
    assert_eq!(m.bottleneck.as_deref(), Some("copper-cable"));
    // The cable assembler runs flat out; the circuit assembler two thirds of the time.
    assert_close(rate(&m.inputs_per_s, "copper-plate"), 1.0);
    assert_close(rate(&m.inputs_per_s, "iron-plate"), 2.0 / 3.0);
    assert_eq!(m.pattern_counts.direct_insertion, 1);
    assert_eq!(m.inserter_links.get("machine->machine"), Some(&1));
    assert!(text(&m).contains("products/s supported:  electronic-circuit 0.6667  (limited by copper-cable)"));
}

#[test]
fn a_product_asked_for_is_measured_even_when_used_inside() {
    let o = AnalyzeOptions { product: Some("copper-cable,electronic-circuit".into()), ..Default::default() };
    let m = analyze(&cable_and_circuit(), data(), &o);
    assert_close(rate(&m.products_full_speed, "copper-cable"), 2.0);
    // Both at the same share of their full rate: 2 cables/s make 2 lambda cables and lambda circuits (3 lambda cables
    // into them), so lambda = 0.4.
    assert_close(rate(&m.products_supported, "copper-cable"), 0.8);
    assert_close(rate(&m.products_supported, "electronic-circuit"), 0.4);
    assert_eq!(m.bottleneck.as_deref(), Some("copper-cable"));
}

#[test]
fn products_with_probabilities_and_catalysts() {
    let d = data();
    let up = d.recipe("uranium-processing").unwrap();
    let p = products_per_craft(up, 0.0);
    assert_close(p["uranium-235"], 0.007);
    assert_close(p["uranium-238"], 0.993);
    let p = products_per_craft(up, 0.1);
    assert_close(p["uranium-235"], 0.0077);
    // Kovarex: 41 U-235 out of which 40 are the ones put in, which productivity does not multiply.
    let k = products_per_craft(d.recipe("kovarex-enrichment-process").unwrap(), 0.1);
    assert_close(k["uranium-235"], 41.1);
    assert_close(k["uranium-238"], 2.0);
    // A centrifuge: 12 s a craft.
    let m = run(&blueprint("centrifuge", vec![machine("centrifuge", "uranium-processing", 0, 0)]));
    assert_close(rate(&m.products_full_speed, "uranium-235"), 0.007 / 12.0);
    assert_close(rate(&m.products_full_speed, "uranium-238"), 0.993 / 12.0);
    assert_close(rate(&m.inputs_per_s, "uranium-ore"), 10.0 / 12.0);
}

#[test]
fn research_productivity_adds_to_every_recipe_that_takes_it() {
    let o = AnalyzeOptions { research_prod: 0.5, ..Default::default() };
    let m = analyze(&gear_assembler(), data(), &o);
    assert_close(rate(&m.products_full_speed, "iron-gear-wheel"), 1.5 * 1.5);
    assert_close(rate(&m.inputs_per_s, "iron-plate"), 3.0);
}

#[test]
fn furnaces_take_their_recipe_from_a_tag_or_the_option() {
    let bare = blueprint("furnace", vec![ent("stone-furnace", 0, 0, 2, 2, 0)]);
    let m = run(&bare);
    assert_eq!(m.unknown_recipe.get("stone-furnace"), Some(&1));
    assert!(m.products_full_speed.is_empty());
    assert!(text(&m).contains("no recipe (or one the data lacks): (1 stone-furnace) (furnaces: pass --furnace-recipe)"));
    let o = AnalyzeOptions { furnace_recipe: Some("copper-plate".into()), ..Default::default() };
    let m = analyze(&bare, data(), &o);
    assert_close(rate(&m.products_full_speed, "copper-plate"), 1.0 / 3.2);
    // The optimizer's blueprints say it in a tag, which comes first.
    let mut f = ent("stone-furnace", 0, 0, 2, 2, 0);
    f["tags"] = json!({"recipe": "iron-plate"});
    let m = analyze(&blueprint("tagged", vec![f]), data(), &o);
    assert_close(rate(&m.products_full_speed, "iron-plate"), 1.0 / 3.2);
    assert!(!m.products_full_speed.contains_key("copper-plate"));
}

/// Belts tapped from both sides, a belt carrying two items, a long-handed inserter over a belt, two products
/// dropped on one belt.
///
/// ```text
/// AAAi|iBBB     y 0..2: circuit assemblers either side of a belt going south (x 4)
/// CCC l|        y 4..6: a gear assembler fed over that belt from a second one (x 5)
/// DDD FFF       y 8..10: cable and gear assemblers
///  i   i        y 11
/// >>>>>>>       y 12: both drop onto it
/// ```
fn patterns_bp() -> Value {
    let mut e = vec![
        machine("assembling-machine-2", "electronic-circuit", 0, 0),
        inserter("inserter", 3, 1, E),
        inserter("inserter", 5, 1, W),
        machine("assembling-machine-2", "electronic-circuit", 6, 0),
        machine("assembling-machine-2", "iron-gear-wheel", 0, 4),
        inserter("long-handed-inserter", 3, 5, E),
        machine("assembling-machine-2", "copper-cable", 0, 8),
        machine("assembling-machine-2", "iron-gear-wheel", 4, 8),
        inserter("inserter", 1, 11, N),
        inserter("inserter", 5, 11, N),
    ];
    e.extend((0..6).map(|y| belt(4, y, S)));
    e.extend((4..7).map(|y| belt(5, y, S)));
    e.extend((0..7).map(|x| belt(x, 12, E)));
    blueprint("patterns", e)
}

#[test]
fn layout_patterns() {
    let m = run(&patterns_bp());
    let p = &m.pattern_counts;
    assert_eq!(p.direct_insertion, 0);
    assert_eq!(p.long_over_belt, 1);
    assert_eq!(p.two_sided_belts, 1);
    assert_eq!((p.multi_item_belts, p.multi_item_items.clone()), (1, vec!["copper-cable".into(), "iron-plate".into()]));
    assert_eq!(
        (p.mixed_output_belts, p.mixed_output_items.clone()),
        (1, vec!["copper-cable".into(), "iron-gear-wheel".into()])
    );
    assert!(p.no_splitters);
    assert_eq!(
        m.patterns,
        vec![
            "long-handed over a belt: 1 (two belts feed one row)",
            "belts tapped from both sides: 1 belt lines serve machines on both sides",
            "belts carrying 2+ items: 1 (copper-cable, iron-plate)",
            "outputs merged on one belt: 1 (copper-cable, iron-gear-wheel)",
            "no splitters",
        ]
    );
    assert_eq!(m.inserter_links.get("belt->machine"), Some(&3));
    assert_eq!(m.inserter_links.get("machine->belt"), Some(&2));
}

#[test]
fn belt_lines_join_where_the_game_passes_items_on() {
    let bp = blueprint(
        "lines",
        vec![
            splitter(0, 0, N), // 0: tiles (0,0) (1,0)
            belt(2, 0, W),     // 1: into the splitter's side: not joined
            belt(0, 1, N),     // 2: into its back: joined
            underground(0, 3, E, "input"),
            underground(4, 3, E, "output"), // 4: joined to its entrance
            belt(5, 3, E),                  // 5
            belt(6, 3, E),
            belt(7, 3, E), // 7
            belt(8, 3, W), // 8: head-on with 7: not joined
            belt(7, 2, S), // 9: side-loads 7: joined
            belt(3, 3, E), // 10: into the back of the exit: not joined
            belt(4, 2, S), // 11: into the exit's side: joined
        ],
    );
    let grid = Grid::new(&bp, data(), None);
    let lines = grid.belt_lines(data());
    let same = |a: usize, b: usize| lines[&a] == lines[&b];
    assert!(same(0, 2));
    assert!(!same(0, 1));
    assert!(same(3, 4) && same(4, 5) && same(5, 7));
    assert!(!same(7, 8));
    assert!(same(9, 7));
    assert!(!same(10, 4));
    assert!(same(11, 4));
}

#[test]
fn an_empty_blueprint() {
    let m = run(&blueprint("empty", vec![]));
    assert_eq!((m.bbox, m.area, m.entities), ([0, 0], 0, 0));
    assert!(m.per_item_s.is_none() && m.area_per_machine.is_none());
    assert_eq!(ascii_map(&blueprint("empty", vec![]), data()), "");
}
