//! Machine column templates (blocks::templates, the port of blocks/Templates.kt) by what they do: the Kotlin tests
//! (TemplateTest.kt, and FactoryTest.kt's column recipes) ported, and every refusal. Every layout a case gets is a
//! template as common::templates defines it: it validates on its own with the block's plan (power included), holds
//! every machine, has every port, and is the size it claims. Plans are built here (recipes.json as TestData loads
//! it, handTuning), not read from goldens.

mod common;

use common::templates::{column_recipes_faults, template_faults};
use fo_core::blocks::{column_capacity, column_machine, column_recipes, layouts};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::{load_root_data, RootData};
use fo_core::geom::Kind;
use fo_core::plan::{build_plan, Port, ProductionPlan, Role, Terminal};
use fo_core::search::TrialResult;
use serde_json::json;
use std::collections::HashSet;
use std::sync::Arc;

fn data() -> Arc<RootData> {
    load_root_data("recipes.json").expect("recipes.json")
}

/// The Kotlin tests' handTuning: machines at full speed, no duos.
fn hand() -> Tuning {
    let mut t = Tuning::default();
    t.planner.max_utilization = 1.0;
    t.place.duos = false;
    t
}

fn cfg(v: serde_json::Value) -> RunConfiguration {
    RunConfiguration::parse(&v.to_string()).expect("job")
}

/// TemplateTest.job: [item] at [rate] from [input], ports on the given edges.
fn job(item: &str, rate: f64, input: &str, in_edge: &str, out_edge: &str) -> serde_json::Value {
    json!({
        "targets": [{"name": item, "amount": rate}],
        "sources": [{"name": input, "edge": in_edge}],
        "outputs": [{"name": item, "edge": out_edge}],
    })
}

/// TemplateTest.assembly: [item] in assembler 3s from raw [inputs] (item, edge).
fn assembly(item: &str, rate: f64, inputs: &[(&str, &str)], out_edge: &str) -> serde_json::Value {
    json!({
        "targets": [{"name": item, "amount": rate}],
        "machines": ["assembling-machine-3"],
        "raw_resources": inputs.iter().map(|i| i.0).collect::<Vec<_>>(),
        "sources": inputs.iter().map(|(i, e)| json!({"name": i, "edge": e})).collect::<Vec<_>>(),
        "outputs": [{"name": item, "edge": out_edge}],
    })
}

/// [base] with more fields.
fn with(mut base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

fn plan_of(config: &RunConfiguration) -> ProductionPlan {
    build_plan(&data(), config, &hand()).expect("plan")
}

fn port(id: i32, item: &str, edge: &str, output: bool) -> Port {
    serde_json::from_value(json!({"id": id, "item": item, "specs": [{"name": item, "edge": edge}], "output": output}))
        .expect("port")
}

fn terminal(id: i32, role: Role, item: &str, rate: f64, port: i32) -> Terminal {
    let mut t: Terminal =
        serde_json::from_value(json!({"id": id, "role": "SOURCE", "item": item, "rate": rate, "k": 1, "port": port}))
            .expect("terminal");
    t.role = role;
    t
}

/// TemplateTest.withSplitPort: one more port of [item] on [edge] taking [rate] of what its first port of that item
/// carries.
fn with_split_port(base: &ProductionPlan, item: &str, output: bool, edge: &str, rate: f64) -> ProductionPlan {
    let mut p = base.clone();
    let first = p.ports.iter().find(|q| q.item == item && q.output == output).expect("a port of the item").id;
    let extra = p.ports.len() as i32;
    let tid = p.terminals.len() as i32;
    for t in p.terminals.iter_mut().filter(|t| t.port == Some(first)) {
        t.rate -= rate;
    }
    p.ports.push(port(extra, item, edge, output));
    p.terminals.push(terminal(tid, if output { Role::Output } else { Role::Source }, item, rate, extra));
    for n in p.nets.iter_mut().filter(|n| n.item == item) {
        n.terminals.push(tid);
    }
    p
}

/// As TemplateTest's pass-through cases: [extra] more of [item] in at its first input port, leaving on [edge].
fn with_pass(base: &ProductionPlan, item: &str, edge: &str, extra: f64) -> ProductionPlan {
    let mut p = base.clone();
    let input = p.ports.iter().find(|q| !q.output && q.item == item).expect("an input port").id;
    let pass = p.ports.len() as i32;
    let tid = p.terminals.len() as i32;
    for t in p.terminals.iter_mut().filter(|t| t.port == Some(input)) {
        t.rate += extra;
    }
    p.ports.push(port(pass, item, edge, true));
    p.terminals.push(terminal(tid, Role::Output, item, extra, pass));
    let net = p.nets.iter_mut().find(|n| n.item == item).expect("its net");
    net.terminals.push(tid);
    net.flow += extra;
    p
}

/// The first ports of [a] and [b] paired: one belt, a lane each.
fn paired(base: &ProductionPlan, a: &str, b: &str) -> ProductionPlan {
    let mut p = base.clone();
    let ia = p.ports.iter().position(|q| q.item == a).unwrap();
    let ib = p.ports.iter().position(|q| q.item == b).unwrap();
    let (pa, pb) = (p.ports[ia].id, p.ports[ib].id);
    p.ports[ia].pair_with = pb;
    p.ports[ib].pair_with = pa;
    p
}

/// The templates for [plan], each checked (see common::templates); at least one.
fn check_all(name: &str, config: &RunConfiguration, plan: &ProductionPlan) -> Vec<TrialResult> {
    let d = data();
    let mut notes = vec![];
    let ts = layouts(&d, config, plan, &mut |n| notes.push(n));
    for (i, t) in ts.iter().enumerate() {
        if let Some(f) = template_faults(&d, config, plan, t) {
            panic!("{name} template {i} ({} x {}): {f}", t.w, t.h);
        }
    }
    assert!(!ts.is_empty(), "{name}: no template: {notes:?}");
    ts
}

/// No template for [plan]; the notes, one of them saying [why].
fn refused(name: &str, config: &RunConfiguration, plan: &ProductionPlan, why: &str) {
    let mut notes = vec![];
    let ts = layouts(&data(), config, plan, &mut |n| notes.push(n));
    assert!(ts.is_empty(), "{name}: {} templates", ts.len());
    assert!(notes.iter().any(|n| n.contains(why)), "{name}: {notes:?}");
}

fn has_note(t: &TrialResult, s: &str) -> bool {
    t.notes.iter().any(|n| n.contains(s))
}

fn count(t: &TrialResult, kind: Kind) -> usize {
    t.layout.as_ref().unwrap().entities.iter().filter(|e| e.kind == kind).count()
}

#[test]
fn a_smelting_block_becomes_a_furnace_column_with_ports_on_any_sides() {
    for (i, o) in [("west", "east"), ("north", "north"), ("south", "west"), ("east", "east")] {
        let config = cfg(job("iron-plate", 12.5, "iron-ore", i, o));
        let plan = plan_of(&config);
        assert_eq!(plan.machines.len(), 20);
        let ts = check_all(&format!("iron_{i}_{o}"), &config, &plan);
        // Ten wide and three tiles per pair of furnaces, plus at most a few header rows (or the same lying down).
        let best = ts.iter().min_by_key(|t| t.area()).unwrap();
        assert_eq!(best.w.min(best.h), 10, "{} x {}", best.w, best.h);
        assert!(best.w.max(best.h) <= 30 + 4, "{} x {}", best.w, best.h);
        // Both sides of the template are offered: upright and lying.
        assert!(ts.iter().any(|t| t.w < t.h) && ts.iter().any(|t| t.w > t.h));
    }
}

#[test]
fn what_the_furnaces_leave_of_the_ore_passes_on_through_an_output_port() {
    let config = cfg(job("copper-plate", 10.0, "copper-ore", "north", "east"));
    let plan = with_pass(&plan_of(&config), "copper-ore", "south", 6.0);
    let ts = check_all("copper_pass", &config, &plan);
    assert!(ts.iter().all(|t| t.outputs.iter().any(|o| o.item == "copper-ore")));
}

#[test]
fn two_product_ports_leave_through_a_splitter_two_input_ports_join_through_one() {
    let config = cfg(job("iron-plate", 12.5, "iron-ore", "west", "north"));
    let base = plan_of(&config);
    let two_out = with_split_port(&base, "iron-plate", true, "east", 5.0);
    assert!(check_all("iron_two_out", &config, &two_out).iter().all(|t| count(t, Kind::Splitter) > 0));
    let two_in = with_split_port(&base, "iron-ore", false, "south", 6.0);
    check_all("iron_two_in", &config, &two_in);
    check_all("iron_two_in_two_out", &config, &with_split_port(&two_in, "iron-plate", true, "east", 5.0));
    // Plates to three blocks: ore from the west, plates out east and north.
    let three0 = cfg(job("iron-plate", 18.0, "iron-ore", "west", "east"));
    let mut many = plan_of(&three0);
    for (e, r) in [("north", 3.0), ("east", 2.5)] {
        many = with_split_port(&many, "iron-plate", true, e, r);
    }
    check_all("iron_three_out", &three0, &many);
    // Three input ports on one side, three outputs on two others (a steel block fed by three smelting blocks).
    let steel = cfg(job("steel-plate", 2.5, "iron-plate", "east", "west"));
    let mut three = plan_of(&steel);
    for (e, r) in [("east", 4.0), ("east", 3.0)] {
        three = with_split_port(&three, "iron-plate", false, e, r);
    }
    for (e, r) in [("south", 0.8), ("west", 0.5)] {
        three = with_split_port(&three, "steel-plate", true, e, r);
    }
    check_all("steel_three_in", &steel, &three);
    // Ports on both ends of the column: a bypass lane along it carries belts past the machines.
    let ends = with_split_port(&with_split_port(&base, "iron-plate", true, "south", 2.0), "iron-plate", true, "north", 1.0);
    let ts = check_all("iron_both_ends", &config, &ends);
    assert!(ts.iter().any(|t| has_note(t, "bypass lane")));
}

#[test]
fn gears_come_from_an_assembler_column_too_once_inserters_keep_up() {
    // An assembler 3 makes 2.5 gears/s from 5 plates/s: no inserter takes that from a belt without research.
    let slow = job("iron-gear-wheel", 5.0, "iron-plate", "west", "south");
    let c = cfg(slow.clone());
    refused("gears_slow", &c, &plan_of(&c), "no inserter takes");
    // Assembler 1 at full inserter capacity research: long-handed inserters move 1.2 x 3 a second.
    let config = cfg(with(
        slow,
        json!({"machine": "assembling-machine-1", "machines": ["assembling-machine-1", "electric-furnace"],
               "research": {"inserter_capacity": 7}}),
    ));
    check_all("gears", &config, &plan_of(&config));
}

#[test]
fn beaconed_furnaces_get_a_column_with_beacons_along_both_sides() {
    for (i, o) in [("west", "east"), ("north", "south")] {
        // Beaconed furnaces take 1.67 ore/s each: inserters keep up with capacity research.
        let config = cfg(with(
            job("iron-plate", 24.0, "iron-ore", i, o),
            json!({"research": {"inserter_capacity": 7},
                   "beacons": {"machine_modules": ["productivity-module-3", "productivity-module-3"]}}),
        ));
        let plan = plan_of(&config);
        assert!(plan.machines.iter().all(|m| m.beacons == 2));
        let ts = check_all(&format!("iron_beacons_{i}_{o}"), &config, &plan);
        // (Double columns, two side by side, are offered too.)
        let single: Vec<&TrialResult> = ts.iter().filter(|t| !has_note(t, "columns")).collect();
        assert!(!single.is_empty());
        for t in single {
            let l = t.layout.as_ref().unwrap();
            // Three tiles of beacons outside each column of machines: 16 wide (17 with a bypass lane).
            assert!((16..=17).contains(&t.w.min(t.h)), "{} x {}", t.w, t.h);
            assert!(count(t, Kind::Beacon) >= plan.machines.len() / 2);
            let prod3 = Some(vec!["productivity-module-3".to_string(), "productivity-module-3".to_string()]);
            assert!(l.entities.iter().filter(|e| e.kind == Kind::Machine).all(|e| e.modules == prod3));
        }
    }
}

#[test]
fn a_two_ingredient_recipe_gets_the_narrow_column_an_ingredient_a_lane() {
    let config = cfg(assembly("automation-science-pack", 2.0, &[("copper-plate", "west"), ("iron-gear-wheel", "north")], "east"));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(|m| m.recipe == "automation-science-pack"));
    for t in check_all("red_science", &config, &plan) {
        // Ten wide (eleven with a bypass lane), or the same lying down.
        assert!((10..=11).contains(&t.w.min(t.h)) && (t.w <= 11 || t.h <= 11), "{} x {}", t.w, t.h);
        assert!(has_note(&t, "template: machine column"), "{:?}", t.notes);
    }
    // The same with each ingredient from two ports.
    let two = with_split_port(&plan, "copper-plate", false, "south", 0.8);
    check_all("red_science_four_in", &config, &with_split_port(&two, "iron-gear-wheel", false, "west", 0.7));
}

#[test]
fn two_ingredients_coming_on_one_belt_a_lane_each_run_straight_into_the_column() {
    let config = cfg(assembly("automation-science-pack", 2.0, &[("copper-plate", "west"), ("iron-gear-wheel", "west")], "east"));
    // A factory's lane pair: the two ports pair up (one belt into the block, an item a lane).
    let plan = paired(&plan_of(&config), "copper-plate", "iron-gear-wheel");
    for t in check_all("red_science_pair", &config, &plan) {
        let srcs: Vec<_> = t.sources.iter().filter(|s| s.item == "copper-plate" || s.item == "iron-gear-wheel").collect();
        assert_eq!(srcs.iter().map(|s| s.tile).collect::<HashSet<_>>().len(), 1, "{srcs:?}");
        assert_eq!(srcs.iter().map(|s| s.lane).collect::<HashSet<_>>(), HashSet::from([0, 1]));
        // No junction: the belt runs in as it is, with no sideload onto it.
        assert_eq!(count(&t, Kind::Splitter), 0);
    }
}

#[test]
fn an_input_port_carrying_more_than_a_lane_runs_straight_in_the_other_merging_into_it() {
    let steel = cfg(job("steel-plate", 4.4, "iron-plate", "west", "east"));
    let plan = with_split_port(&plan_of(&steel), "iron-plate", false, "south", 2.0);
    assert!(plan.terminals.iter().any(|t| t.role == Role::Source && t.rate > 15.0));
    assert!(check_all("steel_big_port", &steel, &plan).iter().all(|t| count(t, Kind::Splitter) > 0));
}

#[test]
fn three_and_four_ingredients_get_the_wide_column_products_out_of_the_outer_sides() {
    let engine = cfg(assembly("engine-unit", 0.5, &[("steel-plate", "west"), ("iron-gear-wheel", "west"), ("pipe", "north")], "east"));
    let plan = plan_of(&engine);
    assert!(plan.machines.iter().all(|m| m.recipe == "engine-unit"));
    // (Small blocks are also offered one-sided: machines on one side of the belts only.)
    let ts = check_all("engines", &engine, &plan);
    assert!(ts.iter().any(|t| has_note(t, "one-sided")));
    for t in ts.iter().filter(|t| !has_note(t, "one-sided")) {
        assert!((14..=15).contains(&t.w) || (14..=15).contains(&t.h), "{} x {}", t.w, t.h);
        assert!(has_note(t, "wide machine column"), "{:?}", t.notes);
    }
    // Engines out on two sides, one per product belt.
    check_all("engines_two_out", &engine, &with_split_port(&plan, "engine-unit", true, "south", 0.2));
    let frames = cfg(assembly(
        "flying-robot-frame",
        0.5,
        &[("electric-engine-unit", "west"), ("battery", "west"), ("steel-plate", "north"), ("electronic-circuit", "east")],
        "south",
    ));
    let fp = plan_of(&frames);
    assert!(fp.machines.iter().all(|m| m.recipe == "flying-robot-frame"));
    check_all("robot_frames", &frames, &fp);
}

#[test]
fn two_ingredients_too_many_for_a_lane_each_take_a_belt_each() {
    // Copper and gears at 8/s each: over a yellow lane (7.5/s), so each gets a belt of its own in the wide column.
    let config = cfg(with(
        assembly("automation-science-pack", 8.0, &[("copper-plate", "west"), ("iron-gear-wheel", "west")], "east"),
        json!({"belt_tier": "basic"}),
    ));
    // Or two narrow columns side by side, each machine's share a lane each.
    for t in check_all("red_science_wide", &config, &plan_of(&config)) {
        assert!(has_note(&t, "wide machine column") || has_note(&t, "2 columns"), "{:?}", t.notes);
    }
}

#[test]
fn stone_furnaces_two_by_two_with_coal_get_a_split_column() {
    let config = cfg(json!({
        "targets": [{"name": "iron-plate", "amount": 6.0}], "machines": ["stone-furnace"],
        "sources": [{"name": "iron-ore", "edge": "west"}, {"name": "coal", "edge": "north"}],
        "outputs": [{"name": "iron-plate", "edge": "east"}],
    }));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(|m| m.machine == "stone-furnace" && m.w == 2 && m.demand.len() == 2));
    let ts = check_all("stone_furnaces", &config, &plan);
    // Ore and coal a lane each down the middle, plates out of both outer sides: 11 wide, two rows a furnace pair.
    let split: Vec<&TrialResult> = ts
        .iter()
        .filter(|t| has_note(t, "template: split machine column") && !has_note(t, "columns") && !has_note(t, "one-sided"))
        .collect();
    assert!(!split.is_empty());
    let n = plan.machines.len() as i32;
    for t in split {
        assert!((11..=12).contains(&t.w.min(t.h)) && t.w.max(t.h) <= 2 * ((n + 1) / 2) + 6, "{} x {}", t.w, t.h);
    }
}

#[test]
fn electromagnetic_plants_four_by_four_get_a_wide_column() {
    let config = cfg(json!({
        "targets": [{"name": "advanced-circuit", "amount": 4.0}], "machines": ["electromagnetic-plant"],
        "raw_resources": ["plastic-bar", "copper-cable", "electronic-circuit"], "research": {"inserter_capacity": 7},
        "sources": [{"name": "plastic-bar", "edge": "west"}, {"name": "copper-cable", "edge": "west"},
                    {"name": "electronic-circuit", "edge": "north"}],
        "outputs": [{"name": "advanced-circuit", "edge": "east"}],
    }));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(|m| m.machine == "electromagnetic-plant" && m.w == 4));
    // Four rows a machine, 16 wide (two 4 x 4 machines, their tracks and four belts).
    for t in check_all("em_plants", &config, &plan).iter().filter(|t| !has_note(t, "one-sided") && !has_note(t, "columns")) {
        assert!(has_note(t, "wide machine column"), "{:?}", t.notes);
        assert!((16..=17).contains(&t.w.min(t.h)), "{} x {}", t.w, t.h);
    }
}

#[test]
fn an_ingredient_sharing_a_belt_passes_on_through_a_splitter_off_its_input_belt() {
    let config = cfg(assembly("automation-science-pack", 2.0, &[("copper-plate", "west"), ("iron-gear-wheel", "north")], "east"));
    let base = plan_of(&config);
    let net = base.nets.iter().find(|n| n.item == "iron-gear-wheel").unwrap().id;
    let plan = with_pass(&base, "iron-gear-wheel", "south", 3.0);
    for t in check_all("red_science_pass", &config, &plan) {
        assert!(t.outputs.iter().any(|o| o.item == "iron-gear-wheel"));
        assert!(t.layout.as_ref().unwrap().entities.iter().any(|e| e.kind == Kind::Splitter && e.net == Some(net)));
    }
}

#[test]
fn without_long_handed_inserters_a_split_column_takes_over() {
    let config = cfg(with(
        job("iron-plate", 12.5, "iron-ore", "west", "east"),
        json!({"inserters": {"allowed": ["inserter", "fast-inserter"]}}),
    ));
    for t in check_all("iron_short_only", &config, &plan_of(&config)) {
        assert!(has_note(&t, "split machine column"), "{:?}", t.notes);
        assert!(t.layout.as_ref().unwrap().entities.iter().all(|e| e.name != "long-handed-inserter"));
    }
}

#[test]
fn foundries_casting_plates_get_a_casting_column_molten_iron_piped_along_the_outside() {
    let config = cfg(json!({
        "targets": [{"name": "iron-plate", "amount": 20.0}], "machines": ["foundry"], "raw_resources": ["molten-iron"],
        "research": {"inserter_capacity": 7},
        "inserters": {"allowed": ["inserter", "long-handed-inserter", "fast-inserter", "bulk-inserter"]},
        "sources": [{"name": "molten-iron", "edge": "west"}], "outputs": [{"name": "iron-plate", "edge": "east"}],
    }));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(|m| m.machine == "foundry" && m.demand.is_empty()));
    for t in check_all("foundry_cast", &config, &plan) {
        assert!(has_note(&t, "casting column"), "{:?}", t.notes);
        assert!(count(&t, Kind::Pipe) > 0);
    }
}

#[test]
fn chemical_plants_making_plastic_get_a_column_with_the_gas_piped_along_the_outside() {
    let config = cfg(json!({
        "targets": [{"name": "plastic-bar", "amount": 6.0}], "machines": ["chemical-plant"],
        "raw_resources": ["petroleum-gas", "coal"],
        "sources": [{"name": "petroleum-gas", "edge": "north"}, {"name": "coal", "edge": "west"}],
        "outputs": [{"name": "plastic-bar", "edge": "east"}],
    }));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(|m| m.machine == "chemical-plant" && m.fluid_demand.contains_key("petroleum-gas")));
    for t in check_all("plastic", &config, &plan) {
        assert!(has_note(&t, "machine column"), "{:?}", t.notes);
    }
}

#[test]
fn double_columns_feed_their_ingredient_by_branching_by_ports_or_by_a_trunk() {
    // Cable at 20/s on yellow belts: one column's product lanes overflow, two side by side hold it. (Two product
    // ports: one would carry more than a belt.)
    let config = cfg(with(
        assembly("copper-cable", 20.0, &[("copper-plate", "west")], "east"),
        json!({"belt_tier": "basic", "research": {"inserter_capacity": 7}}),
    ));
    let base = plan_of(&config);
    let plan = with_split_port(&base, "copper-cable", true, "north", 8.0);
    for (name, p) in [
        ("cable_branch", plan.clone()),
        // (Copper from two ports of 5/s, one a column; 6 and 4 cover no column alone: one trunk belt branches.)
        (
            "cable_assign",
            with_split_port(&with_split_port(&base, "copper-cable", true, "south", 10.0), "copper-plate", false, "south", 5.0),
        ),
        (
            "cable_trunk",
            with_split_port(&with_split_port(&base, "copper-cable", true, "east", 9.0), "copper-plate", false, "north", 4.0),
        ),
        ("cable_pass", with_pass(&plan, "copper-plate", "south", 2.0)),
    ] {
        let ts = check_all(name, &config, &p);
        assert!(ts.iter().all(|t| has_note(t, "2 columns")), "{name}: {:?}", ts.iter().map(|t| &t.notes).collect::<Vec<_>>());
    }
}

#[test]
fn more_columns_and_belts_fluids_and_beacons() {
    // A fluid ingredient beside two solids (lubricant), stacked belts, express belts, speed beacons only.
    let lub = cfg(assembly("electric-engine-unit", 1.0, &[("engine-unit", "west"), ("electronic-circuit", "west"), ("lubricant", "north")], "east"));
    for t in check_all("electric_engines", &lub, &plan_of(&lub)) {
        assert!(count(&t, Kind::Pipe) + count(&t, Kind::PipeUg) > 0);
    }
    let stack = cfg(with(
        job("iron-plate", 40.0, "iron-ore", "west", "east"),
        json!({"belt_tier": "turbo", "belt_stack_size": 4, "research": {"inserter_capacity": 7}}),
    ));
    check_all("stacked", &stack, &plan_of(&stack));
    let beacons = cfg(with(
        assembly("automation-science-pack", 4.0, &[("copper-plate", "west"), ("iron-gear-wheel", "north")], "east"),
        json!({"research": {"inserter_capacity": 7}, "beacons": {}}),
    ));
    assert!(check_all("red_beacons", &beacons, &plan_of(&beacons)).iter().any(|t| count(t, Kind::Beacon) > 0));
    let small = cfg(with(job("iron-gear-wheel", 1.0, "iron-plate", "north", "north"), json!({"research": {"inserter_capacity": 7}})));
    check_all("gears_small", &small, &plan_of(&small));
}

#[test]
fn mixed_blocks_and_other_plans_get_no_template_and_say_why() {
    let iron = job("iron-plate", 12.5, "iron-ore", "west", "north");
    let c = cfg(iron.clone());
    let base = plan_of(&c);
    let t3 = RunConfiguration::parse(&std::fs::read_to_string(common::root().join("src/test/resources/jobs/t3.json")).unwrap()).unwrap();
    refused("mixed", &t3, &plan_of(&t3), "more than one recipe");
    refused("no_ring", &cfg(with(iron.clone(), json!({"ports_on_ring": false}))), &base, "ports_on_ring is off");
    refused("heat", &cfg(with(iron.clone(), json!({"heat": {"mode": "pipes"}}))), &base, "heating (Aquilo)");
    let mut sink = base.clone();
    let mut t = terminal(sink.terminals.len() as i32, Role::Sink, "iron-plate", 0.1, 0);
    t.port = None;
    sink.terminals.push(t);
    refused("sink", &c, &sink, "sink chests");
    let span = cfg(with(iron.clone(), json!({"sources": [{"name": "iron-ore", "edge": "west", "from": 2, "to": 8}]})));
    refused("span", &span, &plan_of(&span), "ports other than one item per edge");
    let mut stray = base.clone();
    stray.ports.push(port(stray.ports.len() as i32, "coal", "south", false));
    refused("other_input", &c, &stray, "input ports other than of iron-ore");
    let mut stray_out = base.clone();
    stray_out.ports.push(port(stray_out.ports.len() as i32, "stone", "south", true));
    refused("other_output", &c, &stray_out, "output ports other than of iron-plate");
    let mut fluid = base.clone();
    let mut water = port(fluid.ports.len() as i32, "water", "north", false);
    water.fluid = true;
    fluid.ports.push(water);
    refused("fluid_port", &c, &fluid, "fluid ports other than of no fluid in");
    let over = cfg(with(job("iron-plate", 20.0, "iron-ore", "west", "east"), json!({"belt_tier": "basic"})));
    refused("over_belt", &over, &plan_of(&over), "port carries 20.00/s, more than a belt");
    let red = cfg(assembly("automation-science-pack", 2.0, &[("copper-plate", "west"), ("iron-gear-wheel", "north")], "east"));
    refused("pair_sides", &red, &paired(&plan_of(&red), "copper-plate", "iron-gear-wheel"), "lane pairs other than two ingredients on one side");
    let red_west = cfg(assembly("automation-science-pack", 2.0, &[("copper-plate", "west"), ("iron-gear-wheel", "west")], "east"));
    let pair = paired(&plan_of(&red_west), "copper-plate", "iron-gear-wheel");
    refused("pair_port", &red_west, &with_split_port(&pair, "copper-plate", false, "south", 0.5), "on a lane pair and on another port");
    refused("pair_pass", &red_west, &with_pass(&pair, "iron-gear-wheel", "south", 1.0), "passing on from a lane pair");
    let engine = assembly("engine-unit", 0.5, &[("steel-plate", "west"), ("iron-gear-wheel", "west"), ("pipe", "north")], "east");
    let short = cfg(with(engine, json!({"inserters": {"allowed": ["inserter", "fast-inserter"]}})));
    refused("short_only", &short, &plan_of(&short), "long-handed inserters not allowed");
    let long = cfg(with(iron, json!({"inserters": {"allowed": ["long-handed-inserter"]}})));
    refused("long_only", &long, &plan_of(&long), "no inserter but long-handed ones allowed");
    let steel = cfg(with(job("steel-plate", 6.5, "iron-plate", "west", "east"), json!({"belt_tier": "basic"})));
    let overflow = with_split_port(&with_split_port(&plan_of(&steel), "iron-plate", false, "south", 11.0), "iron-plate", false, "north", 10.0);
    refused("overflow", &steel, &overflow, "more of an ingredient than a belt holds (iron-plate 32.50/s)");
    let cable = cfg(with(assembly("copper-cable", 14.0, &[("copper-plate", "west")], "east"), json!({"belt_tier": "basic", "research": {"inserter_capacity": 7}})));
    refused("cable_lane", &cable, &plan_of(&cable), "more product than a lane takes");
    let bioflux = with(
        assembly("bioflux", 2.0, &[("yumako-mash", "west"), ("jelly", "west"), ("nutrients", "north")], "east"),
        json!({"machines": ["biochamber"], "research": {"inserter_capacity": 7}, "spoilage": {"mode": "drain"}}),
    );
    let bc = cfg(bioflux);
    refused("spoilage", &bc, &plan_of(&bc), "spoilage (drains)");
}

#[test]
fn column_recipes_keep_apart_what_a_column_holds() {
    // FactoryTest: furnaces fit a column (and so do the cable and gear assembler 3s, in split columns of short
    // inserters).
    let config = cfg(json!({
        "targets": [{"name": "electronic-circuit", "amount": 6.0}, {"name": "iron-gear-wheel", "amount": 2.0}],
        "sources": [{"name": "iron-ore", "edge": "west"}, {"name": "copper-ore", "edge": "west"}],
        "blocks": {"max_machines": 20},
    }));
    let plan = plan_of(&config);
    for (args, cols) in [((4, 1, 1), 1), ((4, 4, 10), 1), ((4, 1, 1), 2), ((2, 1, 1), 1)] {
        let pure = column_recipes(&plan, &config, args.0, args.1, args.2, cols);
        if let Some(f) = column_recipes_faults(&plan, &config, args.0, args.1, args.2, cols, &pure) {
            panic!("{args:?} {cols}: {f}");
        }
        if args == (4, 1, 1) {
            assert!(pure.contains_key("iron-plate") && pure.contains_key("copper-plate"), "{pure:?}");
        }
    }
    let red = cfg(json!({
        "targets": [{"name": "automation-science-pack", "amount": 1.5}], "machines": ["assembling-machine-3"],
        "raw_resources": ["iron-plate", "copper-plate"],
        "sources": [{"name": "iron-plate", "edge": "west"}, {"name": "copper-plate", "edge": "west"}],
        "outputs": [{"name": "automation-science-pack", "edge": "east"}],
        "blocks": {"max_machines": 6, "size_by": "machines"},
    }));
    let rp = plan_of(&red);
    // Red science (copper and gears, a lane each) fits a column.
    assert!(column_recipes(&rp, &red, 4, 1, 1, 1).contains_key("automation-science-pack"));
    // Nothing without ports on the ring.
    let off = cfg(json!({
        "targets": [{"name": "iron-plate", "amount": 12.5}], "ports_on_ring": false,
        "sources": [{"name": "iron-ore", "edge": "west"}], "outputs": [{"name": "iron-plate", "edge": "east"}],
    }));
    assert!(column_recipes(&plan_of(&off), &off, 4, 1, 1, 1).is_empty());
}

#[test]
fn column_capacity_grows_with_belts_and_columns() {
    let config = cfg(job("iron-plate", 40.0, "iron-ore", "west", "east"));
    let plan = plan_of(&config);
    assert!(plan.machines.iter().all(column_machine));
    let one = column_capacity(&plan.machines, &config, 0.95, 1);
    let two = column_capacity(&plan.machines, &config, 0.95, 2);
    // Electric furnaces take 0.625 ore/s each: one column takes at most a red belt (30/s, at 95%), two more.
    assert!(one > 0 && two >= one, "{one} {two}");
    let ore: f64 = plan.machines[..one as usize].iter().map(|m| m.demand["iron-ore"]).sum();
    assert!(ore <= 30.0 * 0.95 + 1e-9, "{one} furnaces take {ore}/s");
    let basic = cfg(with(job("iron-plate", 40.0, "iron-ore", "west", "east"), json!({"belt_tier": "basic"})));
    assert!(column_capacity(&plan_of(&basic).machines, &basic, 0.95, 1) < one);
}
