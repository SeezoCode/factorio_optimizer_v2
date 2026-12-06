//! Machine column templates in a run, phase by phase as fo-run runs them (Kotlin FactoryTest's "a two-ingredient
//! recipe is kept in a block of its own and offered as a column", and a single box's search starting from one): the
//! split keeps the column's recipe in a block of its own, the blocks phase is offered the template and keeps it as
//! the block's best, the stitch builds a valid factory with it; a one-box job's search starts from its template and
//! looks for smaller boxes.

use fo_run::phases::blocks::load_block;
use fo_run::{run_phase, Phase, PhaseOptions, RunDir};
use serde_json::{json, Value};
use std::path::PathBuf;

/// A new run folder [name] for [job] under the test's scratch folder (any earlier one removed).
fn new_run(name: &str, job: &Value) -> RunDir {
    let parent = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("templates_run");
    let _ = std::fs::remove_dir_all(parent.join(name));
    std::fs::create_dir_all(&parent).expect("scratch folder");
    RunDir::create(&parent, name, &job.to_string(), None).expect("run folder")
}

/// The Kotlin tests' handTuning (machines at full speed, no duos), as a job's tuning section.
fn hand_tuning() -> Value {
    json!({"planner": {"max_utilization": 1.0}, "place": {"duos": false}})
}

/// Runs [phase] (two threads, [limit_s] if given); it has to end done.
fn phase(run: &RunDir, phase: Phase, limit_s: Option<f64>) {
    let o = run_phase(run, phase, PhaseOptions { limit_s, threads: Some(2), ..Default::default() }).expect("the phase");
    assert_eq!(o.state, "done", "{phase}: {}\n{}", o.summary, log_of(run, phase));
}

fn log_of(run: &RunDir, phase: Phase) -> String {
    std::fs::read_to_string(run.dir(phase).join("log.txt")).unwrap_or_default()
}

#[test]
fn a_blocks_run_keeps_a_column_in_a_block_of_its_own_and_uses_its_template() {
    let job = json!({
        "targets": [{"name": "automation-science-pack", "amount": 1.5}],
        "machines": ["assembling-machine-3"],
        "raw_resources": ["iron-plate", "copper-plate"],
        "sources": [{"name": "iron-plate", "edge": "west"}, {"name": "copper-plate", "edge": "west"}],
        "outputs": [{"name": "automation-science-pack", "edge": "east"}],
        "blocks": {"max_machines": 6, "size_by": "machines"},
        "search": {"time_budget_s": 60, "seeds_per_size": 2, "threads": 2, "seed": 7},
        "tuning": hand_tuning(),
    });
    let run = new_run("red_science_column", &job);
    phase(&run, Phase::Plan, None);
    assert!(run.blocks_run().unwrap(), "a factory of blocks");
    phase(&run, Phase::Split, None);
    // Red science (copper and gears, a lane each) fits a column: the split keeps it apart.
    let split = log_of(&run, Phase::Split);
    assert!(split.contains("templates: machine columns kept in blocks of their own: automation-science-pack"), "{split}");

    phase(&run, Phase::Blocks, Some(30.0));
    let blocks = log_of(&run, Phase::Blocks);
    let offered = blocks.lines().find(|l| {
        l.contains(": template ")
            && l.contains("(template: machine column of ")
            && l.contains(" assembling-machine-3 (automation-science-pack)")
    });
    assert!(offered.is_some(), "no column offered:\n{blocks}");
    // The column (ten wide) is smaller than what the search finds for six assemblers: it is the block's best.
    let dir = run.dir(Phase::Blocks);
    let n = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name().to_string_lossy().into_owned();
            name.starts_with("block_") && name.ends_with(".json")
        })
        .count();
    assert!(n >= 2, "{n} blocks saved");
    let bests: Vec<_> = (0..n).map(|b| load_block(&dir, b).unwrap().into_iter().next().expect("a layout")).collect();
    // Each block's layouts keep their notes in the saved file (then "resumed": read back): the column's says so.
    let column = bests
        .iter()
        .position(|t| t.notes.first().is_some_and(|s| s.starts_with("template: machine column")))
        .unwrap_or_else(|| panic!("no block's best is the column: {:?}", bests.iter().map(|t| &t.notes).collect::<Vec<_>>()));
    assert_eq!(bests[column].notes.last().map(String::as_str), Some("resumed"));
    // Saved again, a layout's notes do not gather a "resumed" each time.
    let again = fo_core::blocks::resume::block_from_json(&fo_core::blocks::resume::block_json(&[&bests[column]]).unwrap()).unwrap();
    assert_eq!(again[0].notes, bests[column].notes);

    // The stitch builds a valid factory of the blocks as saved, the column among them.
    phase(&run, Phase::Stitch, Some(20.0));
    let rows: Value =
        serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Stitch).join("result/blocks.json")).unwrap()).unwrap();
    let row = &rows.as_array().unwrap()[column];
    let t = &bests[column];
    let (w, h) = (row["w"].as_i64().unwrap() as i32, row["h"].as_i64().unwrap() as i32);
    assert!((w, h) == (t.w, t.h) || (w, h) == (t.h, t.w), "the column's block is {w} x {h}, its template {} x {}", t.w, t.h);
}

#[test]
fn a_one_box_search_starts_from_its_template() {
    let job = json!({
        "targets": [{"name": "iron-plate", "amount": 12.5}],
        "sources": [{"name": "iron-ore", "edge": "west"}],
        "outputs": [{"name": "iron-plate", "edge": "east"}],
        "search": {"time_budget_s": 60, "seeds_per_size": 2, "threads": 2, "seed": 7},
        "tuning": hand_tuning(),
    });
    let run = new_run("furnace_column", &job);
    phase(&run, Phase::Plan, None);
    assert!(!run.blocks_run().unwrap(), "one box");
    phase(&run, Phase::Search, Some(15.0));
    let log = log_of(&run, Phase::Search);
    // Twenty stone furnaces: a column ten wide.
    let start = log.lines().find(|l| l.contains("template: machine column of 20 ") && l.contains("; searching smaller boxes"));
    assert!(start.is_some(), "the search did not start from a template:\n{log}");
    let best: Value = serde_json::from_str(&std::fs::read_to_string(run.dir(Phase::Search).join("best.json")).unwrap()).unwrap();
    let b = &best.as_array().unwrap()[0];
    let (w, h) = (b["w"].as_i64().unwrap(), b["h"].as_i64().unwrap());
    // (The template, or a smaller layout the search found.)
    assert!(w.min(h) <= 10 && w * h <= 10 * 34, "{w} x {h}");
}
