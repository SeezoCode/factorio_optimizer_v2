//! The analysis tools (shortfall, stall, why, pipes, starve, chains, nets): parity with the Python scripts on the
//! reports of tests/golden/check/analysis (the game check of runs/t3 and runs/van_chem with --dump; what the scripts
//! printed for them is tests/golden/check/analysis.json.gz, from dump.py), the output folder in either layout, and the
//! scripts' bugs on small hand-made reports.

mod common;

use common::*;
use fo_check::analysis::starve::StarveArgs;
use fo_check::analysis::{chains, nets, pipes, shortfall, stall, starve, why, CheckOut, GameData};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.path().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// The run folder of an analysis report with the report put where the check writes it (gzipped as committed): a Rust
/// run folder's check/, or beside the Kotlin version's files.
fn run_with_report(name: &str, scratch_dir: &Path) -> PathBuf {
    let run = scratch_dir.join(name);
    copy_dir(&root().join("tests/golden/check/runs").join(name), &run);
    let out = if fo_check::inputs::is_rust_run(&run) { run.join("check") } else { run.clone() };
    std::fs::create_dir_all(&out).unwrap();
    std::fs::copy(
        root().join("tests/golden/check/analysis").join(format!("{name}_report.json.gz")),
        out.join("verify_report.json.gz"),
    )
    .unwrap();
    run
}

/// fo-check's output for one golden case (the tool and its arguments as fo-check takes them).
fn run_case(out: &CheckOut, data: &GameData, case: &[String]) -> anyhow::Result<String> {
    let args = &case[1..];
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].clone());
    let positional: Vec<&String> = args
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with("--") && (*i == 0 || !["--share", "--item"].contains(&args[i - 1].as_str())))
        .map(|(_, a)| a)
        .collect();
    Ok(match case[0].as_str() {
        "shortfall" => {
            let targets = match positional.first() {
                Some(t) => vec![t.to_string()],
                None => out.targets(),
            };
            shortfall::shortfall(out, data, &targets, 8)
        }
        "stall" => stall::stall(out, data, 25),
        "pipes" => pipes::pipes(out),
        "why" => why::why(out, data, positional[0], 8),
        "starve" => starve::starve(
            out,
            data,
            &StarveArgs {
                item: value("--item"),
                slow: flag("--slow"),
                share: value("--share").map_or(0.9, |s| s.parse().unwrap()),
            },
        )?,
        "chains" => chains::chains(out, data, positional[0], flag("--all"))?,
        "nets" => nets::nets(out, data, positional[0]),
        t => panic!("no tool {t}"),
    })
}

fn sorted_lines(t: &str) -> Vec<&str> {
    let mut l: Vec<&str> = t.lines().collect();
    l.sort();
    l
}

/// Every case of analysis.json.gz: the same text as the script printed. starve's lines within a machine came in the
/// order of Python's sets (string hashes), so its text is compared as a set of lines.
#[test]
fn the_tools_print_what_the_scripts_printed() {
    let golden = golden("analysis.json.gz").expect("tests/golden/check/analysis.json.gz");
    let dir = scratch("analysis-parity");
    let mut outs: std::collections::HashMap<String, (CheckOut, GameData)> = Default::default();
    let (mut same, mut failed) = (0, vec![]);
    for g in golden.as_array().unwrap() {
        let run = g["run"].as_str().unwrap();
        let case: Vec<String> = serde_json::from_value(g["case"].clone()).unwrap();
        assert_eq!(g["code"], 0, "{run} {case:?}: the script failed: {}", g["error"]);
        let (out, data) = outs.entry(run.to_string()).or_insert_with(|| {
            let folder = run_with_report(run, &dir);
            let out = CheckOut::load(&folder).unwrap();
            let data = GameData::for_out(&out, None, &root()).unwrap();
            (out, data)
        });
        let got = run_case(out, data, &case).unwrap();
        let want = g["out"].as_str().unwrap();
        let agree = if case[0] == "starve" { sorted_lines(&got) == sorted_lines(want) } else { got == want };
        if agree {
            same += 1;
        } else {
            failed.push(format!("{run} {}:\n--- script\n{want}--- fo-check\n{got}", case.join(" ")));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "{} of {} cases differ:\n{}", failed.len(), same + failed.len(), failed.join("\n"));
    assert!(same > 100, "only {same} cases");
}

/// The output folder in either layout: a Rust run folder (or its check/), verify.py's out folder, the report file; the
/// plan the factory was built from, the job and blocks.json come along, gzipped files too.
#[test]
fn output_folders_in_either_layout() {
    let dir = scratch("analysis-layouts");
    let run = run_with_report("t3", &dir);
    for p in [run.clone(), run.join("check"), run.join("check/verify_report.json.gz")] {
        let out = CheckOut::load(&p).unwrap();
        assert_eq!(out.dir, run.join("check"), "{}", p.display());
        assert_eq!(out.targets(), ["automation-science-pack", "logistic-science-pack"]);
        assert!(out.plan.is_some() && out.blocks.is_none());
        assert_eq!(out.run_name(), "t3");
    }
    // A factory of blocks' run folder: the rebalanced plan wins, blocks.json is emit's.
    std::fs::create_dir_all(run.join("split")).unwrap();
    std::fs::write(run.join("split/plan_rebalanced.json"), r#"{"machines": [{"recipe": "x", "crafts": 1}]}"#).unwrap();
    std::fs::write(run.join("emit/blocks.json"), r#"[{"block": 1, "x": 0, "y": 0, "w": 9, "h": 9}]"#).unwrap();
    let out = CheckOut::load(&run).unwrap();
    assert_eq!(out.plan.unwrap()["machines"][0]["recipe"], "x");
    assert_eq!(out.blocks.unwrap()[0]["block"], 1);

    let kotlin = run_with_report("van_chem", &dir);
    std::fs::write(kotlin.join("plan_rebalanced.json"), r#"{"machines": []}"#).unwrap();
    let out = CheckOut::load(&kotlin).unwrap();
    assert_eq!((out.dir.clone(), out.run_name()), (kotlin.clone(), "van_chem".to_string()));
    assert_eq!(out.plan.as_ref().unwrap()["machines"], json!([]));
    assert_eq!(out.targets(), ["chemical-science-pack"]);
    // A running check's folder (no report yet) still has its plan and job; a folder with neither is an error.
    let running = CheckOut::without_report(&dir.join("t3").join("emit")).unwrap();
    assert!(running.report.is_null());
    let bare = dir.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    let e = CheckOut::load(&bare).unwrap_err().to_string();
    assert!(e.contains("no verify_report.json"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

// --- The scripts' bugs, on hand-made reports. ---

/// A small game: plates to gears to packs (packs take steam of 165 degrees or more), a recycler that gives back what
/// it takes, a lucky gear press (2 to 4 gears half the time), and a chemical plant that makes water of steam.
fn data() -> GameData {
    GameData::parse(
        &json!({
            "recipes": {
                "gear": {"name": "gear", "energy": 0.5,
                         "ingredients": [{"type": "item", "name": "plate", "amount": 2}],
                         "products": [{"type": "item", "name": "gear", "amount": 1}]},
                "gear-lucky": {"name": "gear-lucky", "energy": 0.5,
                               "ingredients": [{"type": "item", "name": "plate", "amount": 2}],
                               "products": [{"type": "item", "name": "gear", "amount_min": 2, "amount_max": 4,
                                             "probability": 0.5}]},
                "gear-recycle": {"name": "gear-recycle", "energy": 1,
                                 "ingredients": [{"type": "item", "name": "gear", "amount": 1}],
                                 "products": [{"type": "item", "name": "gear", "amount": 1}]},
                "pack": {"name": "pack", "energy": 5,
                         "ingredients": [{"type": "item", "name": "gear", "amount": 1},
                                         {"type": "fluid", "name": "steam", "amount": 10, "minimum_temperature": 165}],
                         "products": [{"type": "item", "name": "pack", "amount": 1}]},
                "condense": {"name": "condense", "energy": 1,
                             "ingredients": [{"type": "fluid", "name": "steam", "amount": 10, "temperature": 500}],
                             "products": [{"type": "fluid", "name": "water", "amount": 10}]}
            },
            "entities": {"assembling-machine-2": {"tile_width": 3}}
        })
        .to_string(),
    )
    .unwrap()
}

/// An output folder of verify.py's layout with [report], [plan] (as plan.json) and [built] (as plan_rebalanced.json,
/// when given).
fn kotlin_out(name: &str, report: &Value, plan: &Value, built: Option<&Value>) -> (PathBuf, CheckOut) {
    let d = scratch(name);
    std::fs::create_dir_all(d.join("resume")).unwrap();
    std::fs::write(d.join("verify_report.json"), report.to_string()).unwrap();
    std::fs::write(d.join("plan.json"), plan.to_string()).unwrap();
    if let Some(b) = built {
        std::fs::write(d.join("plan_rebalanced.json"), b.to_string()).unwrap();
    }
    std::fs::write(d.join("resume/job.json"), json!({"targets": [{"name": "pack", "amount": 1}]}).to_string()).unwrap();
    let out = CheckOut::load(&d).unwrap();
    (d, out)
}

fn machine(recipe: &str, x: f64, y: f64, status: &str, crafts: i64) -> Value {
    json!({"name": "assembling-machine-2", "recipe": recipe, "x": x, "y": y, "status": status, "usual_status": status,
           "statuses": {status: 60}, "crafts": crafts, "speed": 1, "input": {}, "output": {}})
}

/// shortfall.py divided plan.json's crafts by plan.json's machine count: in a factory of blocks the blocks' rebalanced
/// plan has the machines built (here two gear machines where plan.json had one), so each was "planned" twice its share.
/// And it counted steam of any temperature as held.
#[test]
fn shortfall_plans_each_machine_by_the_built_plan_and_reads_temperatures() {
    let mut pack = machine("pack", 10.5, 1.5, "fluid_ingredient_shortage", 3);
    pack["input"] = json!({"gear": 4});
    pack["fluids"] = json!([{"io": "input", "name": "steam", "amount": 200, "temperature": 150}]);
    let mut gears = vec![];
    for x in [1.5, 4.5] {
        let mut g = machine("gear", x, 1.5, "item_ingredient_shortage", 30);
        g["statuses"] = json!({"working": 30, "item_ingredient_shortage": 90});
        gears.push(g);
    }
    let report = json!({"measured_s": 60, "machines": [pack, gears[0], gears[1]]});
    let plan = json!({"machines": [{"recipe": "gear", "crafts": 1.0}, {"recipe": "pack", "crafts": 0.1}]});
    let built = json!({"machines": [{"recipe": "gear", "crafts": 0.5}, {"recipe": "gear", "crafts": 0.5},
                                    {"recipe": "pack", "crafts": 0.1}]});
    let (d, out) = kotlin_out("shortfall-built", &report, &plan, Some(&built));
    // (Its steam is at 150 degrees, the packs take 165 or more: none held. The script counted 200 and saw no shortage.)
    let text = shortfall::shortfall(&out, &data(), &out.targets(), 8);
    assert_eq!(
        text,
        "pack <- pack                               (10.5,1.5) fluid_ingredient_shortage     3 of    6.0 planned  [fluid_ingredient_shortage 100%]\n\
         \x20   short: steam 0/10\n\
         \x20   steam: no machine makes it (an input)\n"
    );
    let text = shortfall::shortfall(&out, &data(), &["gear".to_string()], 8);
    assert!(
        text.contains(
            "(1.5,1.5) item_ingredient_shortage     30 of   30.0 planned  [item_ingredient_shortage 75%, working 25%]"
        ),
        "{text}"
    );
    // Without the rebalanced plan: plan.json's (one gear machine planned at 1.0 a second, 60 crafts while measured).
    std::fs::remove_file(d.join("plan_rebalanced.json")).unwrap();
    let out = CheckOut::load(&d).unwrap();
    let text = shortfall::shortfall(&out, &data(), &["gear".to_string()], 8);
    assert!(
        text.contains(
            "(1.5,1.5) item_ingredient_shortage     30 of   60.0 planned  [item_ingredient_shortage 75%, working 25%]"
        ),
        "{text}"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// stall.py and why.py looked recipes up by their full name (a quality made the machine vanish) and took only a
/// minimum or maximum temperature; why.py stopped with a TypeError on a recipe the data does not have.
#[test]
fn stall_and_why_find_recipes_with_quality_and_exact_temperatures() {
    let mut cond = machine("condense@normal", 1.5, 1.5, "fluid_ingredient_shortage", 0);
    cond["fluids"] = json!([{"io": "input", "name": "steam", "amount": 50, "temperature": 165}]);
    let maker = machine("gear", 5.5, 1.5, "working", 10);
    let report = json!({"measured_s": 60, "machines": [cond, maker]});
    let (d, out) = kotlin_out("stall-quality", &report, &json!({"machines": []}), None);
    let text = stall::stall(&out, &data(), 25);
    assert_eq!(
        text,
        "1 of 2 machines crafted while measured\n  [steam]                            1 waiting (condense@normal) | makers 0 made 0 {}\n"
    );
    // (The script printed nothing: no machine's recipe is "condense" before its quality.)
    let text = why::why(&out, &data(), "condense", 8);
    assert_eq!(
        text,
        "condense@normal @(1.5,1.5) fluid_ingredient_shortage crafts 0\n  waits [steam]: 0 makers, made 0\n"
    );
    assert_eq!(why::why(&out, &data(), "unknown", 8), "recipe unknown is not in the game data\n");
    assert_eq!(why::why(&out, &data(), "pack", 8), "no machine runs recipe pack\n");
    let _ = std::fs::remove_dir_all(&d);
}

/// pipes.py: a fluid box on a pipe of another fluid, and an input no pipe reaches.
#[test]
fn pipes_finds_mixed_and_unreached_boxes() {
    let mut pack = machine("pack", 1.5, 1.5, "fluid_ingredient_shortage", 0);
    pack["fluids"] =
        json!([{"io": "input", "name": "steam", "amount": 0, "conns": [{"x": 3.5, "y": 1.5, "linked": true}]}]);
    let mut cond = machine("condense", 6.5, 1.5, "fluid_ingredient_shortage", 0);
    cond["fluids"] = json!([{"io": "input", "name": "steam", "amount": 0, "conns": [{"x": 4.5, "y": 1.5}]},
                            {"io": "output", "name": "water", "amount": 0, "conns": [{"x": 8.5, "y": 1.5, "linked": true}]},
                            {"io": "input", "name": "steam", "amount": 0, "conns": []}]);
    let report = json!({"measured_s": 60, "machines": [pack, cond],
                        "dump_pipes": [{"x": 3.5, "y": 1.5, "n": "pipe", "f": "water", "a": 10},
                                       {"x": 8.5, "y": 1.5, "n": "pipe", "f": "water", "a": 10}]});
    let (d, out) = kotlin_out("pipes", &report, &json!({"machines": []}), None);
    assert_eq!(
        pipes::pipes(&out),
        "3 fluid boxes checked\n\
         1 joined to a pipe of another fluid:\n\
         \x20 pack @(1.5,1.5) input steam joins a pipe of water at (3.5,1.5)\n\
         1 empty inputs with no pipe:\n\
         \x20 condense @(6.5,1.5) input steam: no pipe on any of [(4.5, 1.5)]\n"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// A dumped factory: a gear machine (standing full) drops gears on a belt running east to a pack machine
/// (pack@normal, a quality) that starves; a recycler takes gears off the same belt on the way, gives them back to
/// nothing and stands full; a second gear machine hands gears to the pack machine by two inserters; the pack machine
/// takes from the belt by two inserters.
fn starving_factory() -> Value {
    let belt = |x: f64, gears: i64| json!({"n": "transport-belt", "x": x, "y": 4.5, "d": 4, "lanes": [{"gear": gears}, {}], "net": 7});
    let ins = |x: f64, y: f64, p: (f64, f64), d: (f64, f64)| {
        json!({"n": "inserter", "x": x, "y": y, "px": p.0, "py": p.1, "dx": d.0, "dy": d.1, "s": "waiting_for_source_items",
               "moved": true, "worked": true})
    };
    let mut press = machine("gear-lucky", 1.5, 1.5, "full_output", 60);
    press["output"] = json!({"gear": 50});
    press["drops"] = json!([7]);
    let mut recycler = machine("gear-recycle", 4.5, 1.5, "full_output", 30);
    recycler["feeds"] = json!([7]);
    let mut pack = machine("pack@normal", 5.5, 7.5, "item_ingredient_shortage", 0);
    pack["feeds"] = json!([7]);
    let side = machine("gear", 9.5, 7.5, "working", 10);
    json!({
        "measured_s": 60,
        "machines": [press, recycler, pack, side],
        "dump_belts": [belt(1.5, 1), belt(2.5, 1), belt(3.5, 0), belt(4.5, 1), belt(5.5, 0)],
        "dump_inserters": [
            ins(1.5, 3.5, (1.5, 2.5), (1.5, 4.5)),   // press -> belt
            ins(3.5, 3.5, (3.5, 4.5), (3.5, 2.5)),   // belt -> recycler
            ins(5.5, 5.5, (5.5, 4.5), (5.5, 6.5)),   // belt -> pack
            ins(4.5, 5.5, (5.2, 4.7), (4.5, 6.5)),   // belt (the same tile) -> pack
            ins(7.5, 6.5, (8.5, 6.5), (6.5, 6.5)),   // side gear machine -> pack
            ins(7.5, 7.5, (8.5, 7.5), (6.5, 7.5))    // side gear machine -> pack
        ],
        "outputs": [], "inputs": []
    })
}

/// starve.py: it left the pack machine out (pack@normal is not a recipe name), listed the side gear machine twice
/// (two inserters), counted the belt tile two inserters take from as two feed belts, listed the press standing full
/// twice (once as a maker, once more at the end, its `seen` set being the takers') and never the recycler, which takes
/// gears too and stands full.
#[test]
fn starve_lists_each_maker_feed_belt_and_full_machine_once() {
    let (d, out) = kotlin_out("starve", &starving_factory(), &json!({"machines": []}), None);
    let text = starve::starve(&out, &data(), &StarveArgs { item: None, slow: false, share: 0.9 }).unwrap();
    assert_eq!(
        text,
        "\n\
         pack@normal@(5.5,7.5): crafted 0 (busiest pack@normal: 0), item_ingredient_shortage, holds {}; short of gear\n\
         \x20 gear: direct from gear@(9.5,7.5) (working, crafted 10)\n\
         \x20 gear: 5 belt pieces upstream of its 1 feed belt(s), 3 gear on them\n\
         \x20   made by gear-lucky@(1.5,1.5): full_output, crafted 60, output {'gear': 50}, inserter waiting_for_source_items\n\
         \x20   also taken by gear-recycle@(4.5,1.5): full_output, crafted 30, holds 0\n\
         \x20   gear-recycle@(4.5,1.5) stands with full output; its output never reaches this machine\n"
    );
    let only =
        starve::starve(&out, &data(), &StarveArgs { item: Some("plate".into()), slow: false, share: 0.9 }).unwrap();
    assert_eq!(only, "no machine is short of an ingredient\n");
    // Without the dump there is nothing to trace.
    let mut bare = starving_factory();
    bare.as_object_mut().unwrap().remove("dump_belts");
    let (d2, out2) = kotlin_out("starve-bare", &bare, &json!({"machines": []}), None);
    let e = starve::starve(&out2, &data(), &StarveArgs::default()).unwrap_err().to_string();
    assert!(e.contains("--dump"), "{e}");
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::remove_dir_all(&d2);
}

/// chains.py stopped with KeyError on a product given as a range (the lucky press's 2 to 4 gears) and counted every
/// product at its full amount whatever its chance (here 1.5 gears a craft on average, not 3); it averaged plan.json's
/// machines rather than the built plan's, and missed a recipe with a quality in its name.
#[test]
fn chains_counts_ranges_and_chances_and_the_built_plan() {
    let plan = json!({"machines": [{"recipe": "pack@normal", "crafts": 1.0}]});
    let built =
        json!({"machines": [{"recipe": "pack@normal", "crafts": 0.25}, {"recipe": "gear-recycle", "crafts": 0.5}]});
    let (d, out) = kotlin_out("chains", &starving_factory(), &plan, Some(&built));
    let text = chains::chains(&out, &data(), "gear", false).unwrap();
    assert_eq!(
        text,
        "\n\
         network of 1 producers, 2 consumers; blocks {None: 3}\n\
         \x20 made 1.50/s of 3.00/s at full speed; taken 0.50/s, planned 0.75/s\n\
         \x20 made by gear-lucky           block None x1      1.50/s of    3.00/s  full_output 1\n\
         \x20 gear-recycle                 block None x1   took    0.50/s  planned    0.50/s    100%\n\
         \x20 pack@normal                  block None x1   took    0.00/s  planned    0.25/s      0%  1 starving\n"
    );
    assert_eq!(
        chains::chains(&out, &data(), "plate", false).unwrap(),
        "no network of plate has a consumer starving for it (--all lists them all)\n"
    );
    let _ = std::fs::remove_dir_all(&d);
}

/// nets.py counted every product in full: the lucky press makes 1.5 gears a craft on average.
#[test]
fn nets_counts_a_products_chance() {
    let mut report = starving_factory();
    report["outputs"] = json!([{"x": 6.5, "y": 4.5, "net": 7, "per_s": {"gear": 0.25}}]);
    let (d, out) = kotlin_out("nets", &report, &json!({"machines": []}), None);
    let text = nets::nets(&out, &data(), "gear");
    assert!(text.starts_with("net 7: 3 on 3 belts\n"), "{text}");
    assert!(text.contains("  maker  gear-lucky                     (1.5,1.5) full_output                 60 crafts (1.500/s)  holds 50\n"), "{text}");
    assert!(text.contains("  user   pack@normal                    (5.5,7.5) item_ingredient_shortage     0 crafts (0.000/s)  holds 0 of 1 a craft\n"), "{text}");
    assert!(text.contains("  sink     (6.5,4.5) gear 0.250/s\n"), "{text}");
    let _ = std::fs::remove_dir_all(&d);
}
