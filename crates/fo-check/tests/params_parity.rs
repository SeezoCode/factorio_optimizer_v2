//! Parity with verify.py of what a check sends to the game: the params table, the lines printed on the way, the mods
//! enabled and the blueprint built (tagged for --circuit and --flow-mod), for every run folder at every level and with
//! loose option sets (tests/golden/check/params_<run>.json.gz, from tests/golden/check/dump.py).
//!
//! Values compare exactly (an int is not a float, floats bit for bit); objects compare by key, since the game reads
//! the table into Lua tables. Whether the keys also come in verify.py's order is counted apart: the maps verify.py
//! fills from sets come in name order here.

mod common;

use common::*;
use fo_check::inputs::CheckInputs;
use fo_check::mods::mods_for;
use fo_check::options::Options;
use fo_check::params::build_params;
use fo_check::py::dumps_tight;
use fo_check::tag::decode;
use serde_json::{Map, Value};
use std::path::Path;

/// {"$ref": id} values put back from the golden's "values".
fn resolve(params: &Value, values: &Map<String, Value>) -> Value {
    match params {
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| {
                    let v = match v.get("$ref").and_then(|r| r.as_str()) {
                        Some(r) if v.as_object().is_some_and(|m| m.len() == 1) => values[r].clone(),
                        _ => v.clone(),
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        v => v.clone(),
    }
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default()
}

/// The checks of one case; its faults are pushed to [fails]. Returns whether the keys came in verify.py's order.
fn check_case(
    folder: &Path,
    c: &Value,
    values: &Map<String, Value>,
    pairs: &[(String, &str)],
    label: &str,
    fails: &mut Vec<String>,
) -> bool {
    let flags: Vec<String> = strs(&c["flags"]).iter().map(|f| expand(f, pairs)).collect();
    let mut args = vec![folder.display().to_string()];
    args.extend(flags);
    let want_err = c["error"].as_str();
    let o = match Options::parse_args(&args) {
        Ok((_, o)) => o,
        Err(e) => {
            let got = format!("argparse: verify.py: error: {e}");
            if want_err != Some(got.as_str()) {
                fails.push(format!("{label}: options: {got}, golden {want_err:?}"));
            }
            return true;
        }
    };
    let inputs =
        CheckInputs::load(folder, o.job.as_deref().map(Path::new), o.ports.as_deref().map(Path::new)).expect("inputs");
    let env = env();
    let p = match build_params(&inputs, &o, &env) {
        Err(e) => {
            let got = replace_text(&format!("{e:#}"), pairs);
            if want_err != Some(got.as_str()) {
                fails.push(format!("{label}: error {got:?}, golden {want_err:?}"));
            }
            return true;
        }
        Ok(p) => p,
    };
    if let Some(e) = want_err {
        fails.push(format!("{label}: no error, golden {e:?}"));
        return true;
    }
    if env.user_dir.join("mods").is_dir() {
        match mods_for(&o.mods, o.no_space_age, inputs.job.as_ref(), &env) {
            Ok(sel) if sel.enabled == strs(&c["mods"]) => {}
            Ok(sel) => fails.push(format!("{label}: mods {:?}, golden {:?}", sel.enabled, strs(&c["mods"]))),
            Err(e) => fails.push(format!("{label}: mods: {e:#}")),
        }
    }
    let mut got = p.params.clone();
    replace_paths(&mut got, pairs);
    let want = resolve(&c["params"], values);
    let keys = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    if keys(&got) != keys(&want) {
        fails.push(format!("{label}: keys {:?}\n   golden {:?}", keys(&got), keys(&want)));
    }
    if let Some(d) = first_diff(&got, &want, "params") {
        fails.push(format!("{label}: {d}"));
    }
    let lines: Vec<String> = p.lines.iter().map(|l| replace_text(l, pairs)).collect();
    let want_lines = strs(&c["lines"]);
    if lines != want_lines {
        let i = lines.iter().zip(&want_lines).position(|(a, b)| a != b).unwrap_or(lines.len().min(want_lines.len()));
        fails.push(format!(
            "{label}: line {i}: {:?}\n   golden {:?} ({} lines, golden {})",
            lines.get(i),
            want_lines.get(i),
            lines.len(),
            want_lines.len()
        ));
    }
    match c["bp"].as_str() {
        None if p.blueprint != inputs.blueprint => fails.push(format!("{label}: the blueprint changed, golden not")),
        None => {}
        Some(h) => {
            let mut bp = decode(&p.blueprint).expect("blueprint");
            // A base game job (no data file) is tagged with the built-in game data here: its makers of targets carry
            // "target", which verify.py never gave them (it looked for data/recipes.json, not there then). Without
            // those, the rest is verify.py's.
            let base_game = inputs.job.as_ref().is_none_or(|j| j.get("data").is_none_or(|d| d.is_null()));
            if base_game {
                let n = strip_targets(&mut bp);
                if n == 0 {
                    fails.push(format!("{label}: no maker of a target tagged as such"));
                }
            }
            let got = sha256(&dumps_tight(&bp));
            if got != h {
                fails.push(format!("{label}: blueprint hash {got}, golden {h}"));
            }
        }
    }
    let mut order = vec![];
    order_diffs(&got, &want, "params", &mut order);
    if !order.is_empty() {
        // (Only maps verify.py fills from sets may come in another order.)
        let at: std::collections::BTreeSet<String> =
            order.iter().map(|p| p.split('.').take(2).collect::<Vec<_>>().join(".")).collect();
        eprintln!("{label}: keys in another order at {}", at.into_iter().collect::<Vec<_>>().join(", "));
    }
    order.is_empty()
}

#[test]
fn params_match_verify_py() {
    let (mut runs, mut cases, mut in_order, mut errors) = (0, 0, 0, 0);
    let mut fails: Vec<String> = vec![];
    for g in goldens("params_") {
        let gold = golden(&g).expect("golden");
        let name = gold["run"].as_str().expect("run");
        let layout = gold["layout"].as_str().expect("layout");
        let Some(folder) = run_folder(name, layout) else {
            eprintln!("{name}: skipped (its run folder is missing)");
            continue;
        };
        runs += 1;
        let tmp = scratch(name);
        std::fs::write(tmp.join(format!("meter_{name}.json")), gold["meter_caps"].to_string()).expect("meter caps");
        let out = if layout == "rust" { folder.join("check") } else { folder.clone() };
        let pairs = vec![
            (out.display().to_string(), "<RUN>"),
            (tmp.display().to_string(), "<TMP>"),
            (root().display().to_string(), "<REPO>"),
        ];
        let values = gold["values"].as_object().cloned().unwrap_or_default();
        for c in gold["cases"].as_array().expect("cases") {
            cases += 1;
            errors += usize::from(!c["error"].is_null());
            let label = format!("{name} {}", c["case"].as_str().unwrap_or_default());
            if check_case(&folder, c, &values, &pairs, &label, &mut fails) {
                in_order += 1;
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
    eprintln!(
        "params: {runs} run folders, {cases} cases ({errors} errors expected), {} match, {in_order} with every key in \
         verify.py's order",
        cases - fails.len().min(cases)
    );
    assert!(
        fails.is_empty(),
        "{} faults:\n{}",
        fails.len(),
        fails.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}
