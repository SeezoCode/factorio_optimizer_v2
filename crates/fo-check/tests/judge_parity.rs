//! Parity of the verdict with verify.py: saved reports (solves/*/verify_report.json, local only, and the end-to-end
//! checks' reports in tests/golden/check/runs) judged again, the text compared line for line with what verify.py
//! printed for them (tests/golden/check/judge.json.gz, from tests/golden/check/dump.py).

mod common;

use common::*;
use fo_check::inputs::{is_rust_run, CheckInputs};
use fo_check::launch::judge_saved;
use fo_check::options::Options;
use serde_json::Value;
use std::path::PathBuf;

/// The run folder of a judged report, and the report: tests/golden/check/runs/<name>, else solves/<name>.
fn report_of(name: &str) -> Option<(PathBuf, PathBuf)> {
    for folder in [root().join("tests/golden/check/runs").join(name), solves().join(name)] {
        let rep = if is_rust_run(&folder) {
            folder.join("check/verify_report.json")
        } else {
            folder.join("verify_report.json")
        };
        if rep.exists() {
            return Some((folder, rep));
        }
    }
    None
}

#[test]
fn verdicts_match_verify_py() {
    let gold = golden("judge.json.gz").expect("tests/golden/check/judge.json.gz");
    let (mut judged, mut passed) = (0, 0);
    let mut fails: Vec<String> = vec![];
    for g in gold.as_array().expect("reports") {
        let name = g["name"].as_str().expect("name");
        let Some((folder, rep)) = report_of(name) else {
            eprintln!("{name}: skipped (its report is missing)");
            continue;
        };
        judged += 1;
        let mut args = vec![folder.display().to_string()];
        args.extend(g["flags"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_string)));
        let (_, o) = Options::parse_args(&args).expect("options");
        let inputs = CheckInputs::load(&folder, None, None).expect("inputs");
        let report: Value = serde_json::from_str(&std::fs::read_to_string(&rep).expect("report")).expect("report JSON");
        let v = judge_saved(&report, &inputs, &o);
        let out = inputs.out.clone().expect("out folder");
        let text = format!("{}{}", v.text, v.tail(Some(&out.join("verify_report.json").display().to_string())));
        let text = replace_text(&text, &[(out.display().to_string(), "<RUN>")]);
        let want = g["text"].as_str().expect("text");
        if v.passed != g["passed"].as_bool().unwrap_or(false) {
            fails.push(format!("{name}: passed {}, golden {}", v.passed, g["passed"]));
        }
        if text != want {
            let (a, b): (Vec<&str>, Vec<&str>) = (text.lines().collect(), want.lines().collect());
            let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            fails.push(format!(
                "{name}: line {i}:\n   {:?}\n   golden {:?} ({} lines, golden {})",
                a.get(i),
                b.get(i),
                a.len(),
                b.len()
            ));
        }
        passed += usize::from(v.passed);
    }
    eprintln!(
        "judge: {judged} reports judged ({passed} pass), {} with verify.py's text",
        judged - fails.len().min(judged)
    );
    if judged == 0 {
        eprintln!("judge: no saved report here (solves/, or FO_SOLVES): nothing compared");
    }
    assert!(fails.is_empty(), "{} faults:\n{}", fails.len(), fails.join("\n"));
}
