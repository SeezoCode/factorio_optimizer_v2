//! The block engine (blocks::engine) on a small factory: the split and block layouts of the stitch goldens' "t3" case
//! (two blocks). Block 1 starts without a layout (its search finds a first one, past the time limit if need be),
//! block 2 from its saved layout, and block 1 has a shape variant. Commands sent at the start are answered: the
//! lanes and the limit change, a skip of a block that does not exist is refused. Every block ends with a layout and
//! every better layout was reported. (The Kotlin engine's turns depend on timing, so this is not a parity test.)

mod common;
use fo_core::blocks::{
    block_config, block_from_json, block_plan_of, run_engine, split_from_json, with_bot_links, with_local_sinks,
    BlockPlan, EngineCommand, EngineEvent, EngineSetup, Job,
};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::data::load_root_data;
use fo_core::data::loader::fluid_void;
use fo_core::plan::prepare;
use fo_core::power::harness::has_overflow_valve;
use fo_core::search::TrialResult;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[test]
fn engine_runs_blocks_in_turns() {
    let golden = common::golden("stitch.json.gz");
    let c = golden.as_array().unwrap().iter().find(|c| c["name"] == "t3").expect("t3 case");
    let base = load_root_data(c["data"].as_str().unwrap()).expect("game data");
    let config0 = RunConfiguration::parse(c["job"].as_str().unwrap()).expect("job");
    let (data, config) = prepare(&base, &config0);
    let tuning = Tuning::defaults().with_overrides(config0.tuning.as_ref()).expect("tuning");
    let cfg = config.blocks.clone().expect("a factory of blocks");
    let split0 = split_from_json(c["split"].as_str().unwrap()).expect("split.json");
    let valves = has_overflow_valve(&data);
    let targets: HashSet<String> = config.targets.iter().map(|t| t.name.clone()).collect();
    let split = with_local_sinks(&split0, cfg.local_sinks, &targets, &|f: &str| valves && fluid_void(f).is_some());
    let split = with_bot_links(&split, cfg.bot_links);
    let plan = split.plan.clone();
    let bps: Vec<BlockPlan> =
        (0..split.blocks.len()).map(|b| block_plan_of(&plan, &split, b, &tuning, cfg.shared_outputs)).collect();
    let saved: Vec<Vec<Arc<TrialResult>>> = c["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| block_from_json(t.as_str().unwrap()).unwrap().into_iter().map(Arc::new).collect())
        .collect();
    assert_eq!(bps.len(), 2);

    let jobs = vec![
        Job { block: 0, variant: 0, factor: 1.0 },
        Job { block: 1, variant: 0, factor: 1.0 },
        Job { block: 0, variant: 1, factor: 1.5 },
    ];
    let initial: Vec<Option<Arc<TrialResult>>> = vec![None, Some(saved[1][0].clone()), None];
    let configs: Vec<RunConfiguration> = jobs
        .iter()
        .zip(&initial)
        .map(|(j, init)| {
            let bx = split.geometry.boxes[j.block];
            let aspect = init.as_ref().map_or(bx.w as f64 / bx.h as f64 * j.factor, |r| r.w as f64 / r.h as f64);
            block_config(&config, 1e7, aspect, None)
        })
        .collect();
    let commands = Mutex::new(vec![
        ("c1".to_string(), EngineCommand::parse("lanes 1").unwrap()),
        ("c2".to_string(), EngineCommand::parse("skip 9").unwrap()),
        ("c3".to_string(), EngineCommand::parse("limit 20").unwrap()),
    ]);
    let answers: Mutex<Vec<(String, bool, String)>> = Mutex::new(vec![]);
    let better: Mutex<Vec<(usize, usize)>> = Mutex::new(vec![]);
    let statuses = Mutex::new(0);
    let lines: Mutex<Vec<String>> = Mutex::new(vec![]);
    let t0 = Instant::now();
    let outcome = run_engine(
        EngineSetup {
            data: &data,
            tuning: &tuning,
            bps: &bps,
            jobs,
            configs,
            initial,
            weights: vec![1.0, 1.0],
            threads: 2,
            lanes: 2,
            seeds: config.search.seeds_per_size,
            park_after: cfg.park_after,
            variant_cap_s: cfg.shape_variant_s,
            limit: Some(t0 + Duration::from_secs(60)),
            extras: vec![vec![], vec![]],
            extra_share: cfg.template_share,
            first_only: false,
            refine: Duration::from_secs(60),
            untimed_endgame: false,
        },
        &|| std::mem::take(&mut *commands.lock().unwrap()),
        &|ev| match ev {
            EngineEvent::Command { id, applied, message } => {
                answers.lock().unwrap().push((id.to_string(), applied, message.to_string()))
            }
            EngineEvent::Better { block, layouts } => better.lock().unwrap().push((block, layouts.len())),
            EngineEvent::Status(_) => *statuses.lock().unwrap() += 1,
            EngineEvent::Say(l) => lines.lock().unwrap().push(l.to_string()),
            EngineEvent::Search { .. } => {}
        },
    );
    let took = t0.elapsed().as_secs_f64();
    for l in lines.lock().unwrap().iter() {
        eprintln!("  {l}");
    }
    let answers = answers.into_inner().unwrap();
    eprintln!("answers {answers:?}; {took:.1} s; better {:?}", better.lock().unwrap());
    assert_eq!(answers.len(), 3);
    assert!(answers[0].1 && answers[0].2 == "lanes: 1", "{:?}", answers[0]);
    assert!(!answers[1].1 && answers[1].2.contains("no block 9"), "{:?}", answers[1]);
    assert!(answers[2].1 && answers[2].2.starts_with("limit: "), "{:?}", answers[2]);
    assert!(!outcome.stopped && outcome.gave_up.is_empty());
    assert!(outcome.layouts.iter().all(|ls| !ls.is_empty()), "every block has a layout");
    // Block 1's best and its shape variant's (or the best again); block 2's resumed one.
    assert_eq!(outcome.layouts[0].len(), 2);
    assert!(outcome.layouts[0][0].success && outcome.layouts[1][0].success);
    assert!(better.lock().unwrap().iter().any(|&(b, _)| b == 0), "block 1's first layout was reported");
    assert!(*statuses.lock().unwrap() >= 2);
    // The limit (20 s) holds once both blocks have a layout; block 1's first may run past it.
    let first = lines.lock().unwrap().iter().any(|l| l.contains("every block has a layout"));
    assert!(first);
}
