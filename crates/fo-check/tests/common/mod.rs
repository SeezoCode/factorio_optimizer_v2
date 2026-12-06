//! What the parity tests share: the repository, the golden files tests/golden/check/dump.py wrote, the run folders
//! they were made from (the small ones in tests/golden/check/runs, Pyanodon factories in solves/, local only: a missing
//! one is skipped), and paths written as <RUN>, <TMP> and <REPO>. dump.py and the Python scripts it ran, which the test
//! files name, were removed on 2026-12-06; they are in the history up to commit a1f46bc.
#![allow(dead_code)]

use flate2::read::GzDecoder;
use fo_check::inputs::GameEnv;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// The repository root.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

/// tests/golden/check/<name>, read (gzipped JSON), if it is there.
pub fn golden(name: &str) -> Option<Value> {
    let p = root().join("tests/golden/check").join(name);
    let mut text = String::new();
    GzDecoder::new(std::fs::File::open(&p).ok()?).read_to_string(&mut text).expect("golden file");
    Some(serde_json::from_str(&text).expect("golden JSON"))
}

/// The golden files whose names start with [prefix].
pub fn goldens(prefix: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root().join("tests/golden/check"))
        .expect("tests/golden/check")
        .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
        .filter(|n| n.starts_with(prefix) && n.ends_with(".json.gz"))
        .collect();
    names.sort();
    names
}

/// The campaign's run folders (FO_SOLVES, else solves/ in the repository).
pub fn solves() -> PathBuf {
    std::env::var("FO_SOLVES").map(PathBuf::from).unwrap_or_else(|_| root().join("solves"))
}

/// Is the run folder there, with its test copy and plan?
pub fn present(folder: &Path, layout: &str) -> bool {
    if layout == "rust" {
        folder.join("emit/test_output_string.txt").exists() && folder.join("plan/plan.json").exists()
    } else {
        folder.join("test_output_string.txt").exists() && folder.join("plan.json").exists()
    }
}

/// The run folder a golden was made from: tests/golden/check/runs/<name>, else solves/<name>; None when missing.
pub fn run_folder(name: &str, layout: &str) -> Option<PathBuf> {
    let committed = root().join("tests/golden/check/runs").join(name);
    if present(&committed, layout) {
        return Some(committed);
    }
    let local = solves().join(name);
    present(&local, layout).then_some(local)
}

/// The game as the goldens saw it (FACTORIO, FACTORIO_USER_DIR, else the cloud container's folders), this repository.
pub fn env() -> GameEnv {
    let mut e = GameEnv::from_env();
    e.repo = root();
    e
}

/// A scratch folder of the test's own.
pub fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fo-check-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("scratch folder");
    d
}

/// Every string in [v] with the paths of [pairs] replaced by their names (in order).
pub fn replace_paths(v: &mut Value, pairs: &[(String, &str)]) {
    match v {
        Value::String(s) => *s = replace_text(s, pairs),
        Value::Array(a) => a.iter_mut().for_each(|x| replace_paths(x, pairs)),
        Value::Object(o) => o.values_mut().for_each(|x| replace_paths(x, pairs)),
        _ => {}
    }
}

/// [s] with the paths of [pairs] replaced by their names (in order).
pub fn replace_text(s: &str, pairs: &[(String, &str)]) -> String {
    let mut s = s.to_string();
    for (path, name) in pairs {
        s = s.replace(path.as_str(), name);
    }
    s
}

/// [s] with the names of [pairs] replaced by their paths.
pub fn expand(s: &str, pairs: &[(String, &str)]) -> String {
    let mut s = s.to_string();
    for (path, name) in pairs {
        s = s.replace(name, path);
    }
    s
}

pub fn sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The first difference between [a] and [b] (objects compared by key, whatever their order), as a path and the two
/// values.
pub fn first_diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => {
                        if let Some(d) = first_diff(v, w, &format!("{path}.{k}")) {
                            return Some(d);
                        }
                    }
                    None => return Some(format!("{path}.{k}: only in the Rust table")),
                }
            }
            y.keys().find(|k| !x.contains_key(*k)).map(|k| format!("{path}.{k}: only in the golden"))
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                return Some(format!("{path}: {} items, golden {}", x.len(), y.len()));
            }
            x.iter().zip(y).enumerate().find_map(|(i, (v, w))| first_diff(v, w, &format!("{path}[{i}]")))
        }
        _ if a == b => None,
        _ => Some(format!("{path}: {} vs golden {}", short(a), short(b))),
    }
}

/// The paths of objects whose keys come in another order than the golden's (equal values assumed).
pub fn order_diffs(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            if !x.keys().eq(y.keys()) {
                out.push(path.to_string());
            }
            for (k, v) in x {
                if let Some(w) = y.get(k) {
                    order_diffs(v, w, &format!("{path}.{k}"), out);
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                order_diffs(v, w, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

/// Takes the "target" flag out of every machine's flow tags; returns how many had it.
pub fn strip_targets(bp: &mut Value) -> usize {
    let mut n = 0;
    for e in bp["blueprint"]["entities"].as_array_mut().into_iter().flatten() {
        if let Some(flow) = e.pointer_mut("/tags/flow").and_then(|f| f.as_object_mut()) {
            n += usize::from(flow.shift_remove("target").is_some());
        }
    }
    n
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.chars().count() > 300 {
        format!("{}...", s.chars().take(300).collect::<String>())
    } else {
        s
    }
}
