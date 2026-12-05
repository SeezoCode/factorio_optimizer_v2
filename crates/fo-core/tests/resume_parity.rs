//! The Kotlin version's resume files (blocks/Resume.kt) read and written back by blocks::resume: every
//! solves/*/resume folder of the repository's runs (local, not in git, hence ignored by default). Each split.json and
//! block_<n>.json must come back the same JSON (sets of sides compared as sets).

mod common;
use common::root;
use fo_core::blocks::{block_from_json, block_json, split_from_json, split_json};
use serde_json::Value;

/// [v] with every "touches" entry sorted (the Kotlin version wrote its sets in hash order).
fn normal(mut v: Value) -> Value {
    if let Some(ts) = v.get_mut("touches").and_then(|t| t.as_array_mut()) {
        for t in ts {
            if let Some(a) = t.as_array_mut() {
                a.sort_by(|x, y| x.as_str().cmp(&y.as_str()));
            }
        }
    }
    v
}

fn first_diff(path: &str, a: &Value, b: &Value) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for k in x.keys().chain(y.keys()) {
                let (p, q) = (x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null));
                if let Some(d) = first_diff(&format!("{path}.{k}"), p, q) {
                    return Some(d);
                }
            }
            None
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path}: {} vs {} entries", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (p, q))| first_diff(&format!("{path}[{i}]"), p, q))
        }
        (Value::Number(x), Value::Number(y)) if x.as_f64() == y.as_f64() => None,
        _ if a == b => None,
        _ => Some(format!("{path}: Kotlin {a} vs {b}")),
    }
}

#[test]
#[ignore]
fn resume_files_round_trip() {
    let mut dirs: Vec<_> = std::fs::read_dir(root().join("solves"))
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path().join("resume")).filter(|p| p.join("split.json").exists()).collect())
        .unwrap_or_default();
    dirs.sort();
    let (mut splits, mut blocks, mut bad) = (0, 0, vec![]);
    let mut seen = std::collections::HashSet::new();
    for d in &dirs {
        let text = std::fs::read_to_string(d.join("split.json")).unwrap();
        // (Many runs share a split: each distinct file once.)
        if !seen.insert(text.len()) {
            continue;
        }
        let kotlin: Value = serde_json::from_str(&text).unwrap();
        match split_from_json(&text).and_then(|s| split_json(&s)) {
            Err(e) => bad.push(format!("{}: split: {e:#}", d.display())),
            Ok(ours) => {
                if let Some(diff) = first_diff("split", &normal(kotlin), &normal(serde_json::from_str(&ours).unwrap())) {
                    bad.push(format!("{}: {diff}", d.display()));
                }
            }
        }
        splits += 1;
        for b in 0.. {
            let f = d.join(format!("block_{}.json", b + 1));
            let Ok(text) = std::fs::read_to_string(&f) else { break };
            let kotlin: Value = serde_json::from_str(&text).unwrap();
            match block_from_json(&text).and_then(|ls| block_json(&ls)) {
                Err(e) => bad.push(format!("{}: {e:#}", f.display())),
                Ok(ours) => {
                    if let Some(diff) = first_diff("block", &kotlin, &serde_json::from_str(&ours).unwrap()) {
                        bad.push(format!("{}: {diff}", f.display()));
                    }
                }
            }
            blocks += 1;
        }
    }
    eprintln!("{splits} splits, {blocks} block files, {} differ", bad.len());
    for b in bad.iter().take(20) {
        eprintln!("  {b}");
    }
    assert!(bad.is_empty());
}
