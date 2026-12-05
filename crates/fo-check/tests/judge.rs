//! The verdict on small hand-made reports: what passes, what fails and what is only a note.

use fo_check::judge::{judge, JudgeOptions, Verdict};
use fo_check::options::Options;
use serde_json::{json, Value};
use std::collections::BTreeSet;

/// A machine as the check reports it, crafting [crafts] times while measured.
fn machine(name: &str, recipe: Option<&str>, x: f64, y: f64, crafts: i64) -> Value {
    json!({"name": name, "recipe": recipe, "x": x, "y": y, "crafts": crafts, "crafts_per_min": crafts as f64 / 10.0,
           "progress": 0.25, "status": if crafts > 0 { "working" } else { "waiting_for_source_items" },
           "usual_status": if crafts > 0 { "working" } else { "waiting_for_source_items" }})
}

/// A report of 600 measured seconds: everything built and powered, [machines], gears leaving at [gears] per second at
/// the east port (10, 0), plates taken at 1 per second at the west port (0, 0).
fn report(machines: Vec<Value>, gears: f64) -> Value {
    json!({
        "build": {"revived": 6, "ghosts": 6, "blueprint_entities": 6, "tiles": 0, "modules_inserted": 0,
                  "power_networks": 1, "failed": {}},
        "research": {"inserter_stack_size_bonus": 2, "bulk_inserter_capacity_bonus": 0, "belt_stack_size_bonus": 0},
        "warmup_s": 300, "measured_s": 600,
        "machines": machines,
        "outputs": [{"x": 10.5, "y": 0.5, "per_s": {"iron-gear-wheel": gears}}],
        "inputs": [{"x": 0.5, "y": 0.5, "per_s": {"iron-plate": 1.0}}],
        "inserters": 4, "stuck_inserters": [], "idle_inserters": 0,
        "belts": 12, "stuck_belts": []
    })
}

fn gear_machines(crafts: &[i64]) -> Vec<Value> {
    crafts
        .iter()
        .enumerate()
        .map(|(i, c)| machine("assembling-machine-2", Some("iron-gear-wheel"), 3.5 + 4.0 * i as f64, 2.5, *c))
        .collect()
}

/// The ports: gears out at 0.5 per second, plates in at 1.
fn ports() -> Value {
    json!({"outputs": [{"item": "iron-gear-wheel", "x": 10, "y": 0, "edge": "east", "rate": 0.5}],
           "inputs": [{"item": "iron-plate", "x": 0, "y": 0, "edge": "west", "rate": 1.0}]})
}

/// The plan: gear machines at [crafts] per second each.
fn plan(crafts: f64) -> Value {
    json!({"machines": [
        {"recipe": "iron-gear-wheel", "machine": "assembling-machine-2", "crafts": crafts,
         "products": {"iron-gear-wheel": crafts}, "demand": {"iron-plate": 2.0 * crafts}},
        {"recipe": "iron-gear-wheel", "machine": "assembling-machine-2", "crafts": crafts,
         "products": {"iron-gear-wheel": crafts}, "demand": {"iron-plate": 2.0 * crafts}}]})
}

fn opts() -> JudgeOptions {
    JudgeOptions { tolerance: 0.05, belts: 20, ..Default::default() }
}

fn targets(ts: &[&str]) -> BTreeSet<String> {
    ts.iter().map(|s| s.to_string()).collect()
}

fn run(report: &Value, ports: Option<&Value>, plan: Option<&Value>, o: &JudgeOptions) -> Verdict {
    judge(report, ports, plan, o)
}

#[test]
fn a_factory_at_its_plan_passes() {
    let (r, p, pl) = (report(gear_machines(&[150, 150]), 0.5), ports(), plan(0.25));
    let v = run(&r, Some(&p), Some(&pl), &opts());
    assert!(v.passed, "{:?}", v.fails);
    assert!(v.fails.is_empty() && v.notes.is_empty(), "{:?} {:?}", v.fails, v.notes);
    assert_eq!(v.tail(None), "\nPASS\n");
    assert_eq!(v.tail(Some("out/verify_report.json")), "\nfull report: out/verify_report.json\n\nPASS\n");
    assert!(v.text.starts_with("\nBuild: 6 of 6 entities built (6 in the blueprint, 0 tiles), 0 modules inserted"));
    assert!(v.text.contains("Research: inserter stack size +2, bulk inserter capacity +0, belt stack size +0"));
    assert!(v.text.contains("Machines (2), over 600 s after a 300 s warm-up:"));
    let o = &v.outputs[0];
    assert_eq!(
        (o.item.as_str(), o.edge.as_str(), o.got, o.planned, o.found),
        ("iron-gear-wheel", "east", 0.5, 0.5, true)
    );
    let i = &v.inputs[0];
    assert_eq!((i.item.as_str(), i.got, i.planned, i.found), ("iron-plate", 1.0, 1.0, true));
    assert_eq!(v.output_totals.len(), 1);
    assert!(!v.output_totals[0].short);
    assert_eq!(v.groups.len(), 1);
    let g = &v.groups[0];
    assert_eq!((g.recipe.as_str(), g.machine.as_str(), g.n, g.idle), ("iron-gear-wheel", "assembling-machine-2", 2, 0));
    assert!((g.crafts_per_min - 30.0).abs() < 1e-9);
    assert_eq!(g.usual, vec![("working".to_string(), 2)]);
    assert!(v.idle.is_empty() && !v.idle_fail);
    assert!(v
        .text
        .contains("  iron-gear-wheel                    at (10,0) east        0.5  planned      0.5   100.0%"));
}

#[test]
fn unbuilt_entities_and_unpowered_networks_fail() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    r["build"]["failed"] = json!({"assembling-machine-2": 2, "inserter": 1});
    r["build"]["power_networks_unwired"] = json!(1);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(!v.passed);
    assert_eq!(
        v.fails,
        vec![
            "3 entities could not be built: assembling-machine-2 x2, inserter x1".to_string(),
            "1 electric networks could not be wired to power".to_string()
        ]
    );
    assert!(v.tail(None).starts_with("\nFAIL\n  - 3 entities could not be built"));
}

#[test]
fn an_idle_machine_is_a_spare_while_every_output_keeps_its_rate() {
    let v = run(&report(gear_machines(&[300, 0]), 0.5), Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(v.passed, "{:?}", v.fails);
    assert_eq!(v.idle.len(), 1);
    assert!(!v.idle_fail);
    assert_eq!(v.idle[0].status, "waiting_for_source_items");
    assert_eq!(v.groups[0].idle, 1);
    assert!(v.text.contains(
        "1 machines finished nothing while measured, of those planned to craft at least once (0 more were planned to \
         craft less than once): spare (every output kept its planned rate)"
    ));
}

#[test]
fn an_idle_machine_fails_once_an_output_falls_short() {
    let v = run(&report(gear_machines(&[150, 0]), 0.25), Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(!v.passed);
    assert!(v.idle_fail);
    assert_eq!(
        v.fails,
        vec![
            "iron-gear-wheel: 0.25/s out, planned 0.5/s".to_string(),
            "1 machines finished nothing while measured, of those planned to craft at least once (0 more were \
             planned to craft less than once)"
                .to_string()
        ]
    );
    assert!(v.output_totals[0].short);
    // (Also a machine at under half its planned crafts is named.)
    let v = run(&report(gear_machines(&[150, 40]), 0.5), Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(v.passed);
    assert_eq!(v.notes, vec!["1 machines made under half their planned crafts: iron-gear-wheel 40/150".to_string()]);
}

#[test]
fn a_machine_planned_to_craft_less_than_once_may_stand() {
    // 0.001 crafts per second over 600 s: 0.6 crafts planned.
    let v = run(&report(gear_machines(&[1, 0]), 0.5), Some(&ports()), Some(&plan(0.001)), &opts());
    assert!(v.passed, "{:?}", v.fails);
    assert!(v.idle.is_empty());
    // Without a plan, every machine that finished nothing counts; without ports, it fails the check.
    let v = run(&report(gear_machines(&[1, 0]), 0.5), None, None, &opts());
    assert!(!v.passed);
    assert_eq!(v.fails, vec!["1 machines finished nothing while measured".to_string()]);
    assert_eq!(v.notes, vec!["no ports.json: rates not compared with the plan".to_string()]);
    assert!(v.text.contains("  (output)                           at (10.5,0.5) iron-gear-wheel 0.5"));
}

#[test]
fn tolerance_and_uncapped() {
    let o = opts();
    let v = run(&report(gear_machines(&[150, 150]), 0.48), Some(&ports()), Some(&plan(0.25)), &o);
    assert!(v.passed, "4% short is within 5%: {:?}", v.fails);
    let tight = JudgeOptions { tolerance: 0.01, ..opts() };
    let v = run(&report(gear_machines(&[150, 150]), 0.48), Some(&ports()), Some(&plan(0.25)), &tight);
    assert_eq!(v.fails, vec!["iron-gear-wheel: 0.48/s out, planned 0.5/s".to_string()]);
    // Output chests emptied without limit: an idle machine fails even with every output at its rate.
    let uncapped = JudgeOptions { uncapped: true, ..opts() };
    let v = run(&report(gear_machines(&[300, 0]), 0.5), Some(&ports()), Some(&plan(0.25)), &uncapped);
    assert!(v.idle_fail && !v.passed);
}

#[test]
fn a_by_product_short_of_its_plan_is_a_note() {
    let mut p = ports();
    p["outputs"].as_array_mut().unwrap().push(json!({"item": "scrap", "x": 10, "y": 6, "edge": "east", "rate": 0.2}));
    let r = report(gear_machines(&[150, 150]), 0.5);
    let o = JudgeOptions { targets: targets(&["iron-gear-wheel"]), ..opts() };
    let v = run(&r, Some(&p), Some(&plan(0.25)), &o);
    assert!(v.passed, "{:?}", v.fails);
    assert_eq!(v.notes, vec!["by-product scrap: 0/s out, planned 0.2/s".to_string()]);
    assert!(!v.outputs[1].found);
    assert!(v.text.contains("(no feed found at this port)"));
    // With no targets known, every output is held to its plan.
    let v = run(&r, Some(&p), Some(&plan(0.25)), &opts());
    assert_eq!(v.fails, vec!["scrap: 0/s out, planned 0.2/s".to_string()]);
    // Totals over two ports of one item.
    assert!(v.text.contains("total iron-gear-wheel"));
}

#[test]
fn ports_without_an_edge_mixed_ports_and_stray_feeds() {
    let p = json!({"outputs": [{"item": "iron-gear-wheel", "x": 10, "y": 0, "edge": null, "rate": 0.5},
                               {"item": "mixed-1", "x": 10, "y": 8, "rate": 1.0}],
                   "inputs": [{"item": "water", "x": 0, "y": 4, "fluid": true, "rate": 10.0}]});
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    r["outputs"].as_array_mut().unwrap().extend([
        json!({"x": 10.5, "y": 8.5, "per_s": {"copper-cable": 0.25, "iron-stick": 0.75}}),
        json!({"x": 30.5, "y": 30.5, "per_s": {"stone": 0.1}}),
        json!({"x": 10.5, "y": 1.5, "per_s": {"iron-gear-wheel": 0.0}}),
    ]);
    r["outputs"][0]["per_s"]["iron-plate"] = json!(0.1);
    let v = run(&r, Some(&p), Some(&plan(0.25)), &opts());
    assert!(v.passed, "{:?}", v.fails);
    assert_eq!(v.outputs[0].edge, "");
    assert_eq!(v.outputs[1].got, 1.0);
    assert!(v.text.contains("[copper-cable 0.25, iron-stick 0.75]"));
    assert!(v.text.contains("also {'iron-plate': 0.1}"));
    assert!(v.text.contains("(not a planned port)               at (30.5,30.5) stone 0.1"));
    // A fluid input is an infinity pipe, not measured; feeds with nothing in them are not listed.
    assert_eq!(v.inputs.len(), 0);
    assert!(!v.text.contains("iron-gear-wheel 0\n"));
}

#[test]
fn machines_without_a_recipe_fail_and_fluid_voids_are_not_machines() {
    let mut ms = gear_machines(&[150, 150]);
    ms.push(machine("assembling-machine-2", None, 20.5, 2.5, 0));
    ms.push(machine("py-gas-vent", None, 24.5, 2.5, 0));
    let v = run(&report(ms, 0.5), Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(v.text.contains("Machines (3), over 600 s"));
    assert!(v.fails.contains(&"1 machines have no recipe".to_string()), "{:?}", v.fails);
    assert!(v.text.contains("(no recipe)"));
}

#[test]
fn stuck_inserters_by_kind() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    let ins = |status: &str, waiting: bool| {
        json!({"x": 1.5, "y": 0.5, "name": "inserter", "holding": "iron-plate", "drop_target": "assembling-machine-2",
               "status": status, "waiting": waiting})
    };
    r["stuck_inserters"] = json!([
        ins("waiting_for_space_in_destination", false),
        ins("working", true),
        ins("disabled_by_script", false),
        ins("disabled_by_control_behavior", false),
        ins("waiting_for_source_items", false)
    ]);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &opts());
    assert_eq!((v.inserters_stuck, v.inserters_stuck_real), (5, 1));
    assert_eq!(v.fails, vec!["1 inserters stuck holding an item".to_string()]);
    assert!(v.text.contains("Inserters: 4, stuck holding an item: 5, never moved with an empty hand: 0"));
    assert!(v.text.contains("(2 of them wait for room where they drop: surplus backing up, not a fault)"));
    assert!(v.text.contains("(2 of them are switched off by the flow rules or a circuit: held, not a fault)"));
    assert!(v.text.contains("  (1.5,0.5) inserter holding iron-plate for assembling-machine-2 (working)"));
}

#[test]
fn stuck_belts_are_listed_up_to_the_limit() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    r["stuck_belts"] = (0..5)
        .map(|i| json!({"x": i as f64 + 0.5, "y": 3.5, "name": "transport-belt", "items": {"iron-plate": 4}}))
        .collect();
    let o = JudgeOptions { belts: 2, ..opts() };
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &o);
    assert!(v.passed, "stuck belts are not a fault: {:?}", v.fails);
    assert_eq!(v.belts_stuck, 5);
    assert!(v
        .text
        .contains("Belts: 12, never moved while holding items: 5\n  (0.5,3.5) transport-belt: iron-plate x4\n"));
    assert!(v.text.contains("  (1.5,3.5) transport-belt: iron-plate x4\n  ... 3 more in the report"));
    assert!(!v.text.contains("(2.5,3.5)"));
}

#[test]
fn rocket_parts_are_held_to_the_launched_rate() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    r["silos"] = json!([{"x": 40.5, "y": 40.5, "parts": 3, "launches": 0, "failed_launches": 1}]);
    let pl = json!({"launched": {"rocket-part": 0.01}});
    let o = JudgeOptions::new(&Options::from_flags::<&str>(&[]).unwrap(), BTreeSet::new(), Some(&pl));
    assert_eq!(o.launched.len(), 1);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &o);
    assert_eq!(v.fails, vec!["rocket-part: 0.005/s built, planned 0.01/s".to_string()]);
    assert!(v.launched[0].short);
    assert!(v
        .text
        .contains("rocket silo at (40.5,40.5): 3 parts built, 0 rockets launched while measured, 1 launches refused"));
    r["silos"][0]["parts"] = json!(6);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &o);
    assert!(v.passed, "{:?}", v.fails);
}

#[test]
fn target_makers_must_keep_on_to_the_end() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    // Two planned gear crafts a second over the last two hours: 14400. 0.25 + 0.25 a second: 3600 crafts planned.
    let tl = |h: f64, phase: &str, pf: i64| json!({"h": h, "phase": phase, "pf": {"iron-gear-wheel": pf}});
    r["timeline"] =
        json!([tl(0.0, "warmup", 0), tl(1.0, "measure", 1000), tl(2.0, "measure", 2000), tl(3.0, "measure", 3000)]);
    let o = JudgeOptions { targets: targets(&["iron-gear-wheel"]), ..opts() };
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &o);
    assert!(v.text.contains("Target makers over the last 2.0 hours: iron-gear-wheel 2000 crafts, planned 3600.0"));
    assert_eq!(
        v.fails,
        vec!["iron-gear-wheel kept on to the end only in part: 2000 crafts in the last 2.0 hours, planned 3600.0"
            .to_string()]
    );
    r["timeline"][3]["pf"]["iron-gear-wheel"] = json!(4000);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &o);
    assert!(v.passed, "{:?}", v.fails);
}

#[test]
fn what_the_check_did_for_the_factory_is_listed() {
    let mut r = report(gear_machines(&[150, 150]), 0.5);
    r["fed"] = json!(10);
    r["fed_measure"] = json!({"[iron-plate]": 60});
    r["voided"] = json!(1);
    r["voided_by"] = json!({"iron-gear-wheel/iron-gear-wheel": 6});
    r["pumped"] = json!(0);
    r["warnings"] = json!(["a warning"]);
    let v = run(&r, Some(&ports()), Some(&plan(0.25)), &opts());
    assert!(v.passed, "notes only: {:?}", v.fails);
    assert!(v.text.contains("Fed by the check while measured (the factory's own supply fell short), per second:"));
    assert!(v.text.contains("planned use        1  (10%)"), "{}", v.text);
    assert!(v.text.contains("Moved by virtual pumps while measured, per second: nothing"));
    assert_eq!(
        v.notes,
        vec![
            "a warning".to_string(),
            "virtual sinks: 1 recipe/item pairs had surplus deleted (see above)".to_string(),
            "fed by the check: 1 items (the layout ran with every machine supplied; see above)".to_string()
        ]
    );
    assert!(v
        .text
        .ends_with("note: fed by the check: 1 items (the layout ran with every machine supplied; see above)\n"));
}

#[test]
fn options_carry_over() {
    let o = Options::from_flags(&["--machines", "--belts", "3", "--tolerance", "0.2", "--uncapped"]).unwrap();
    let j = JudgeOptions::new(&o, targets(&["a"]), None);
    assert!(j.machines && j.uncapped);
    assert_eq!((j.belts, j.tolerance), (3, 0.2));
    assert!(j.launched.is_empty());
    // --machines lists every machine even past 40.
    let many = gear_machines(&[150; 41]);
    let v = run(&report(many.clone(), 0.5), Some(&ports()), None, &opts());
    assert!(!v.text.contains("status (usual)"));
    let v = run(&report(many, 0.5), Some(&ports()), None, &JudgeOptions { machines: true, ..opts() });
    assert!(v.text.contains("status (usual)"));
}
