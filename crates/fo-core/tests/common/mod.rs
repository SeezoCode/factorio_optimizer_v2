//! Shared by the parity tests: where the repository is, and the golden files the Kotlin version wrote.

#![allow(dead_code)]

use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

pub mod kotlin;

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
