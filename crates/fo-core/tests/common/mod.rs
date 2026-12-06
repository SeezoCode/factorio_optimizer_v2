//! Shared by the parity tests: where the repository is, and the golden files the Kotlin version wrote. The programs
//! that wrote them (tests/golden/src/*Dump.java, which the test files name, run by tests/golden/make.sh) were removed
//! with the Kotlin version on 2026-12-06; they are in the history up to commit a1f46bc. The goldens are regression
//! data now; where a test supports it, FO_BLESS=1 writes them anew from this version ([blessing]), or records which
//! cases differ from them on purpose ([Blessed]).

#![allow(dead_code)]

use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

pub mod kotlin;
pub mod templates;

pub fn root() -> PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

/// A job file a golden names (relative to the repository): in place, or, once taken out of `jobs/` (2026-12-06), its
/// copy as it was under tests/golden/jobs_retired/ at the same relative path.
pub fn job_file(rel: &str) -> PathBuf {
    let here = root().join(rel);
    if here.exists() {
        return here;
    }
    let retired = root().join("tests/golden/jobs_retired").join(rel);
    assert!(retired.exists(), "{rel}: neither in place nor under tests/golden/jobs_retired");
    retired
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

/// A digest of text (64-bit FNV-1a, in hex): the same on every platform and toolchain.
#[derive(Clone)]
pub struct Digest(u64);

impl Default for Digest {
    fn default() -> Self {
        Digest(0xcbf2_9ce4_8422_2325)
    }
}

impl Digest {
    pub fn add(&mut self, text: &str) {
        for b in text.bytes() {
            self.0 = (self.0 ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
        // (A separator, so that "ab" + "c" and "a" + "bc" differ.)
        self.0 = (self.0 ^ 0xff).wrapping_mul(0x0100_0000_01b3);
    }
    /// Adds [v] as `{:?}` prints it.
    pub fn add_debug(&mut self, v: &dyn std::fmt::Debug) {
        self.add(&format!("{:?}", v));
    }
    pub fn hex(&self) -> String {
        format!("{:016x}", self.0)
    }
}

/// [Digest] of one value as `{:?}` prints it.
pub fn digest_of(v: &dyn std::fmt::Debug) -> String {
    let mut d = Digest::default();
    d.add_debug(v);
    d.hex()
}

/// Cases whose output differs from the Kotlin golden on purpose: a change meant to alter it, reviewed, then blessed.
/// tests/golden/blessed/<name>.json maps each such case to a [Digest] of this version's whole output for it. A case
/// that differs from the Kotlin golden passes while its output is still the blessed one; with FO_BLESS set
/// ([blessing]) the current outputs become the blessed ones (and cases that agree with Kotlin again drop out).
/// Review the Kotlin differences a run without FO_BLESS prints first.
pub struct Blessed {
    path: PathBuf,
    digests: std::collections::BTreeMap<String, String>,
    ran: std::collections::BTreeSet<String>,
    now: std::collections::BTreeMap<String, String>,
}

impl Blessed {
    pub fn load(name: &str) -> Blessed {
        let path = root().join("tests/golden/blessed").join(format!("{name}.json"));
        let digests = std::fs::read_to_string(&path)
            .map(|s| serde_json::from_str(&s).expect("blessed digests"))
            .unwrap_or_default();
        Blessed { path, digests, ran: Default::default(), now: Default::default() }
    }

    /// None when [case] agrees with Kotlin ([diff] none) or its output ([digest]) is the blessed one; else [diff],
    /// saying so. When blessing, [digest] becomes the case's blessed output.
    pub fn check(&mut self, case: &str, diff: Option<String>, digest: String) -> Option<String> {
        assert!(self.ran.insert(case.to_string()), "case {case} checked twice");
        let d = diff?;
        if blessing() {
            self.now.insert(case.to_string(), digest);
            return None;
        }
        match self.digests.get(case) {
            Some(b) if *b == digest => None,
            Some(_) => Some(format!("{d} (and not the blessed output: {})", self.path.display())),
            None => Some(format!("{d} (not blessed: FO_BLESS=1 after review)")),
        }
    }

    /// Writes the file when blessing: the cases that ran, as they are now, and the others as they were.
    pub fn save(&self) {
        if !blessing() {
            return;
        }
        let mut all = self.digests.clone();
        all.retain(|c, _| !self.ran.contains(c));
        all.extend(self.now.clone());
        std::fs::create_dir_all(self.path.parent().unwrap()).expect("tests/golden/blessed");
        std::fs::write(&self.path, serde_json::to_string_pretty(&all).expect("json") + "\n").expect("write");
        eprintln!("blessed {} case(s) in {}", self.now.len(), self.path.display());
    }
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
