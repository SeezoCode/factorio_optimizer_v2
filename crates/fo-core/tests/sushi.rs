//! The sushi loop (config SushiConfig) on tests/jobs/t3.json with max_rate 0.6/s: the plan puts circuits, inserters
//! and transport belts on it, a trial routes it as a closed loop with every maker gated, and the validator finds
//! nothing wrong. Without a maker's gate, or with the loop cut open, it finds the DEADLOCK. (The flow model of such a
//! layout makes both sciences at 100%: see docs/RUST_PORT.md, 2026-12-06.) In a factory of blocks each block folds
//! the items it makes and uses all of into a loop of its own.

mod common;
use fo_core::blocks::{block_plan_of, split_plan, with_bot_links, with_local_sinks, with_sushi_loops, SplitOptions};
use fo_core::config::{RunConfiguration, SushiConfig, Tuning};
use fo_core::data::game_constants::game;
use fo_core::data::load_root_data;
use fo_core::geom::{Kind, Layout};
use fo_core::plan::model::SUSHI_BELT;
use fo_core::plan::sushi::one_box;
use fo_core::plan::{build_plan, prepare};
use fo_core::search::{run_trial, validation_spec, TrialSetup};
use fo_core::validate::{validate, ErrorType};
use indexmap::IndexMap;
use std::collections::{BTreeSet, HashMap, HashSet};

#[test]
fn sushi_loop_routes_closed_and_gated() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut config0 =
        RunConfiguration::parse(&std::fs::read_to_string(root.join("tests/jobs/t3.json")).expect("t3.json"))
            .expect("job");
    config0.sushi = Some(SushiConfig { max_rate: 0.6 });
    let base = load_root_data(config0.data.as_deref().unwrap_or("recipes.json")).expect("game data");
    let (data, config) = prepare(&base, &config0);
    let tuning = Tuning::defaults();
    let plan = one_box(build_plan(&data, &config, &tuning).expect("plan"));
    let on: Vec<&str> = plan.sushi.keys().map(|s| s.as_str()).collect();
    assert_eq!(on, ["electronic-circuit", "inserter", "transport-belt"]);
    assert!(plan.ports.iter().all(|p| p.item != SUSHI_BELT), "a sushi loop has no port");

    let ok = (1..=6)
        .map(|seed| {
            let mut s = TrialSetup::new(&data, &plan, &config, &tuning, 20, 20, seed);
            s.untimed_endgame = true;
            run_trial(&s, &mut |_| {})
        })
        .find(|r| r.success)
        .expect("a 20 x 20 trial of six routes it");
    let lay = ok.layout.as_ref().expect("a layout");
    let spec = validation_spec(
        &data,
        &plan,
        &config,
        ok.placement.as_ref().expect("a placement"),
        &ok.sources,
        false,
        &HashSet::new(),
        &ok.outputs,
    );
    assert_eq!(validate(lay, &spec), vec![], "the trial's layout validates");

    let net = plan.nets.iter().find(|n| n.item == SUSHI_BELT).expect("the sushi net").id;
    let on_loop = |k: Kind| lay.entities.iter().filter(|e| e.net == Some(net) && e.kind == k).count();
    assert!(on_loop(Kind::Belt) > 0);
    let gated: Vec<usize> = (0..lay.entities.len())
        .filter(|&i| {
            let e = &lay.entities[i];
            e.kind == Kind::Inserter && e.net == Some(net) && e.circuit.as_ref().is_some_and(|c| c.comparator == "<")
        })
        .collect();
    assert_eq!(gated.len(), 3, "one gate per maker");
    assert_eq!(lay.entities.iter().filter(|e| e.read_belt).count(), 1, "one belt reads the loop");

    let deadlocks = |l: &Layout| validate(l, &spec).into_iter().filter(|e| e.type_ == ErrorType::Deadlock).count();
    let mut ungated = lay.clone();
    ungated.entities[gated[0]].circuit = None;
    assert_eq!(deadlocks(&ungated), 1, "a maker without its gate");

    // Cut open: the loop's belt that its last belt runs into (the one taking from the side or from behind with no
    // other feeder) removed leaves an end.
    let mut open = lay.clone();
    let cut = (0..open.entities.len())
        .find(|&i| {
            open.entities[i].net == Some(net) && open.entities[i].kind == Kind::Belt && !open.entities[i].read_belt
        })
        .expect("a loop belt that does not read");
    open.entities.remove(cut);
    open.circuit_wires = open
        .circuit_wires
        .iter()
        .filter(|&&(a, b, _)| a != cut && b != cut)
        .map(|&(a, b, c)| (if a > cut { a - 1 } else { a }, if b > cut { b - 1 } else { b }, c))
        .collect();
    open.wires = vec![];
    assert!(deadlocks(&open) >= 1, "the loop cut open ends somewhere");
}

/// The stitch goldens' t3 job (blocks of at most 5 machines) with max_rate 0.6/s: the split lists the sushi items one
/// block makes and uses all of, each block plan folds exactly its own into one loop net, and everything else keeps a
/// net of its item.
#[test]
fn sushi_loops_stay_within_their_blocks() {
    let golden = common::golden("stitch.json.gz");
    let c = golden.as_array().unwrap().iter().find(|c| c["name"] == "t3").expect("t3 case");
    let base = load_root_data(c["data"].as_str().unwrap()).expect("game data");
    let mut config0 = RunConfiguration::parse(c["job"].as_str().unwrap()).expect("job");
    config0.sushi = Some(SushiConfig { max_rate: 0.6 });
    let (data, config) = prepare(&base, &config0);
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    let cfg = config.blocks.clone().expect("a factory of blocks");
    let plan = build_plan(&data, &config, &tuning).expect("plan");
    assert!(plan.sushi.is_empty(), "the planner folds nothing");
    assert!(!plan.sushi_items.is_empty());
    assert!(plan.nets.iter().all(|n| n.item != SUSHI_BELT));
    let pure = IndexMap::new();
    let split = split_plan(
        &plan,
        &cfg,
        &SplitOptions {
            belt_throughput: game().belt_tier_stacked(&config.belt_tier, config.belt_stack_size).throughput,
            seed: config.search.seed,
            aspect: config.box_.aspect,
            reserved: &config.reserved,
            pure: &pure,
            max_utilization: tuning.planner.max_utilization,
        },
    );
    let targets: HashSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let split = with_local_sinks(&split, cfg.local_sinks, &targets, &|_: &str| false);
    let split = with_sushi_loops(&with_bot_links(&split, cfg.bot_links));
    let fp = &split.plan;
    let block_of: HashMap<i32, usize> =
        split.blocks.iter().enumerate().flat_map(|(b, ms)| ms.iter().map(move |&m| (m as i32, b))).collect();
    for item in &fp.sushi_items {
        let blocks: BTreeSet<usize> =
            fp.terminals.iter().filter(|t| &t.item == item).map(|t| block_of[&t.machine.expect("a machine")]).collect();
        assert_eq!(fp.sushi.contains_key(item), blocks.len() == 1, "{item} is in blocks {blocks:?}");
    }
    assert!(!fp.sushi.is_empty(), "some item stays in its block");
    assert_eq!(fp.nets.iter().filter(|n| n.item == SUSHI_BELT && n.terminals.is_empty()).count(), 1);

    let mut folded: Vec<String> = Vec::new();
    for b in 0..split.blocks.len() {
        let p = &block_plan_of(fp, &split, b, &tuning, cfg.shared_outputs).plan;
        for item in p.sushi.keys() {
            assert!(fp.sushi.contains_key(item));
            assert!(p.terminals.iter().all(|t| &t.item != item) && p.nets.iter().all(|n| &n.item != item));
            folded.push(item.clone());
        }
        let loops = p.nets.iter().filter(|n| n.item == SUSHI_BELT).count();
        assert_eq!(loops, usize::from(!p.sushi.is_empty()), "block {b}");
        for (k, t) in p.terminals.iter().enumerate() {
            assert_eq!(t.id, k as i32);
        }
        for (k, n) in p.nets.iter().enumerate() {
            assert_eq!(n.id, k as i32);
            assert!(n.terminals.iter().all(|&t| p.terminals[t as usize].item == n.item), "block {b} net {}", n.item);
        }
    }
    folded.sort();
    assert_eq!(folded, fp.sushi.keys().cloned().collect::<Vec<_>>(), "each loop item folded once, in its block");
}
