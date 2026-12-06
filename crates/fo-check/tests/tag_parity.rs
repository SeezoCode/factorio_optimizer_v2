//! Parity with tag.py: run folders' blueprints tagged for the factory-flow mod (with the game data's recipes, a deeper
//! loop search, the test copy) and with the parts of the check's built copy merged in (--built, --merge-only), the
//! decoded blueprint compared by hash and each entity's tags one by one (tests/golden/check/tag.json.gz, from
//! tests/golden/check/dump.py).

mod common;

use common::*;
use fo_check::py::dumps_tight;
use fo_check::tag::{decode, recipes_for, tag_run, TagArgs};
use serde_json::{json, Value};

/// The tagged entities as dump.py lists them: [entity_number, name, tags].
fn tag_rows(bp: &Value) -> Value {
    Value::Array(
        bp["blueprint"]["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|e| e.get("tags").is_some_and(|t| !t.is_null()))
            .map(|e| json!([e["entity_number"], e["name"], e["tags"]]))
            .collect(),
    )
}

fn flag<'a>(flags: &'a [String], name: &str) -> Option<&'a str> {
    flags.iter().position(|f| f == name).and_then(|i| flags.get(i + 1)).map(String::as_str)
}

#[test]
fn tags_match_tag_py() {
    let gold = golden("tag.json.gz").expect("tests/golden/check/tag.json.gz");
    let (mut cases, mut with_built, mut fixed, mut failed) = (0, 0, 0, 0);
    let mut fails: Vec<String> = vec![];
    let tmp = scratch("tag");
    for g in gold.as_array().expect("cases") {
        let case = g["case"].as_str().expect("case");
        let (name, layout) = (g["run"].as_str().expect("run"), g["layout"].as_str().expect("layout"));
        let Some(folder) = run_folder(name, layout) else {
            eprintln!("{case}: skipped (its run folder is missing)");
            continue;
        };
        cases += 1;
        let pairs = vec![(tmp.display().to_string(), "<TMP>"), (root().display().to_string(), "<REPO>")];
        let flags: Vec<String> =
            g["flags"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)).collect();
        let job_file = if layout == "rust" { folder.join("job.json") } else { folder.join("resume/job.json") };
        let job: Value = serde_json::from_str(&std::fs::read_to_string(job_file).expect("job")).expect("job JSON");
        let built = g["built"].as_str().map(|b| std::fs::read_to_string(expand(b, &pairs)).expect("built copy"));
        with_built += usize::from(built.is_some());
        let a = TagArgs {
            job: job.clone(),
            blueprint: flag(&flags, "--blueprint").map(str::to_string),
            recipes: flag(&flags, "--recipes").map(str::to_string),
            built,
            loop_deep: flag(&flags, "--loop-deep").map(|d| d.parse().expect("--loop-deep")),
            merge_only: flags.iter().any(|f| f == "--merge-only"),
            output: Some(tmp.join(format!("tag_{case}.txt"))),
        };
        // (tag.py ran in the repository, which a relative data file is read from.)
        let recipes = recipes_for(&job, a.recipes.as_deref(), &root()).expect("recipes");
        // A base game job (no data file, no --recipes) is tagged with the built-in game data here: its makers of
        // targets carry "target", which tag.py never gave them (it looked for data/recipes.json, not there then).
        // Without those, the rest is tag.py's.
        let base_game = job.get("data").is_none_or(|d| d.is_null()) && a.recipes.is_none();
        let failed_before = fails.len();
        match tag_run(&folder, &a, &recipes) {
            // tag.py refused a built copy that matched when two of its five samples were port parts (rs_rg): it is
            // merged here.
            Ok((t, _))
                if g["error"].as_str().is_some_and(|e| e.ends_with("the built copy does not match this blueprint")) =>
            {
                fixed += 1;
                let bp = decode(&t.blueprint).expect("tagged blueprint");
                let source = std::fs::read_to_string(
                    folder
                        .join(if layout == "rust" { "emit" } else { "" })
                        .join(a.blueprint.as_deref().unwrap_or("best_output_string.txt")),
                )
                .expect("blueprint");
                let n = |b: &Value| b["blueprint"]["entities"].as_array().map_or(0, |a| a.len());
                if n(&bp) < n(&decode(&source).expect("blueprint"))
                    || !t.lines.iter().any(|l| l.starts_with("added from"))
                {
                    fails.push(format!("{case}: the built copy was not merged: {:?}", t.lines));
                }
            }
            Err(e) => {
                // (tag.py's own errors are sys.exit messages: "SystemExit: <message>".)
                let got = format!("{e:#}");
                if !g["error"].as_str().is_some_and(|w| w.ends_with(&got)) {
                    fails.push(format!("{case}: {got}, golden {}", g["error"]));
                }
            }
            Ok((t, _)) => {
                let lines: Vec<String> = t.lines.iter().map(|l| replace_text(l, &pairs)).collect();
                let want: Vec<String> = g["lines"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.as_str().map(str::to_string))
                    .collect();
                if lines != want {
                    fails.push(format!("{case}: lines {lines:?}\n   golden {want:?}"));
                }
                let mut bp = decode(&t.blueprint).expect("tagged blueprint");
                if base_game && !a.merge_only && strip_targets(&mut bp) == 0 {
                    fails.push(format!("{case}: no maker of a target tagged as such"));
                }
                if let Some(d) = first_diff(&tag_rows(&bp), &g["tags"], "tags") {
                    fails.push(format!("{case}: {d}"));
                }
                let n = |k: &str| bp["blueprint"].get(k).and_then(|v| v.as_array()).map_or(0, |a| a.len());
                if (json!(n("entities")), json!(n("wires"))) != (g["entities"].clone(), g["wires"].clone()) {
                    fails.push(format!(
                        "{case}: {} entities and {} wires, golden {} and {}",
                        n("entities"),
                        n("wires"),
                        g["entities"],
                        g["wires"]
                    ));
                }
                let h = sha256(&dumps_tight(&bp));
                if Some(h.as_str()) != g["bp"].as_str() {
                    fails.push(format!("{case}: blueprint hash {h}, golden {}", g["bp"]));
                }
            }
        }
        failed += usize::from(fails.len() > failed_before);
    }
    let _ = std::fs::remove_dir_all(&tmp);
    eprintln!(
        "tag: {cases} cases ({with_built} with a built copy), {} as tag.py, {fixed} where tag.py failed",
        cases - failed - fixed
    );
    assert!(fails.is_empty(), "{} faults:\n{}", fails.len(), fails.join("\n"));
}
