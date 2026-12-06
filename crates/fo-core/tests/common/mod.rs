//! Shared by the parity tests: where the repository is, and the golden files the Kotlin version wrote. The programs
//! that wrote them (tests/golden/src/*Dump.java, which the test files name, run by tests/golden/make.sh) were removed
//! with the Kotlin version on 2026-12-06; they are in the history up to commit a1f46bc. The goldens are regression
//! data now; where a test supports it, FO_BLESS=1 writes them anew from this version ([blessing]).

#![allow(dead_code)]

use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

pub mod kotlin;
pub mod templates;

pub fn root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

/// A gzipped JSON file from tests/golden.
pub fn golden(name: &str) -> Value {
    let f = std::fs::File::open(root().join("tests/golden").join(name)).expect("golden file");
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

/// FO_BLESS set: the tests write their goldens anew from this version's output instead of comparing (after a change
/// meant to alter them; the goldens are regression tests now, not Kotlin's word). Review `fo-core` test output's
/// difference summary first.
pub fn blessing() -> bool {
    std::env::var("FO_BLESS").is_ok()
}

/// Writes [v] as tests/golden/[name] (gzipped JSON).
pub fn bless(name: &str, v: &Value) {
    use std::io::Write;
    let f = std::fs::File::create(root().join("tests/golden").join(name)).expect("golden file");
    let mut z = flate2::write::GzEncoder::new(f, flate2::Compression::best());
    z.write_all(serde_json::to_string(v).expect("json").as_bytes()).expect("write");
    z.finish().expect("gzip");
}

/// Differences by kind: each path with its indices as [*], and how often.
pub fn summary(diffs: &[String]) -> String {
    let mut by: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for d in diffs {
        let path = d.split(": ").take(2).collect::<Vec<_>>().join(": ");
        let mut out = String::new();
        let mut in_idx = false;
        for c in path.chars() {
            match c {
                '[' => {
                    in_idx = true;
                    out.push_str("[*]");
                }
                ']' => in_idx = false,
                _ if in_idx => {}
                _ => out.push(c),
            }
        }
        *by.entry(out).or_default() += 1;
    }
    by.iter().map(|(k, n)| format!("  {n} x {k}")).collect::<Vec<_>>().join("\n")
}
