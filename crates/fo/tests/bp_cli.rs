//! `fo bp ...` from the command line, on fo-blueprints' hand-made fixtures (no network, no game): the flags reach
//! the library, output goes where it should, and bad input is an error that names it.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../fo-blueprints/tests/fixtures")
}

/// An empty folder of the test's own.
fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fo-bp-cli").join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Runs fo in [dir] with the blueprint cache pointed at a folder that must stay empty (nothing may be fetched).
fn fo(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_fo"))
        .args(args)
        .current_dir(dir)
        .env("FACTORIO_BP_CACHE", dir.join("no-fetch"))
        .output()
        .unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout.clone()).unwrap()
}

fn gears() -> String {
    fixtures().join("benchmark/solves/gears/emit/best_output_string.txt").display().to_string()
}

fn book() -> String {
    fixtures().join("benchmark/cache/-FixtureBook01.json").display().to_string()
}

#[test]
fn analyze_text_list_pick_and_json() {
    let d = scratch("analyze");
    let out = ok(&fo(&d, &["bp", "analyze", &gears()]));
    assert!(out.contains("machines 1: 1 assembling-machine-2 [iron-gear-wheel]"), "{out}");
    assert!(out.contains("products/s supported:  iron-gear-wheel 1.5"), "{out}");
    assert!(out.contains("inputs/s: iron-plate 3"), "{out}");

    let out = ok(&fo(&d, &["bp", "analyze", &book(), "--list"]));
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines[0], "Fixture science book: 2 blueprints");
    assert!(lines[1].contains("Gears 1.5/s") && lines[2].contains("Circuits"), "{out}");

    // A book needs a pick; with one, --json gives the metrics.
    let o = fo(&d, &["bp", "analyze", &book()]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("use --list, then --pick"));
    let m: Value = serde_json::from_str(&ok(&fo(&d, &["bp", "analyze", &book(), "--pick", "1", "--json"]))).unwrap();
    assert_eq!(m["label"], "Circuits");
    assert_eq!(m["n_machines"], 2);

    // The map comes after the metrics.
    let out = ok(&fo(&d, &["bp", "analyze", &gears(), "--map"]));
    assert!(out.lines().count() > 14, "{out}");
    assert!(!d.join("no-fetch").exists());
}

#[test]
fn testcopy_writes_the_copy_and_what_it_fed() {
    let d = scratch("testcopy");
    let o = fo(&d, &["bp", "testcopy", &gears(), "--out", "t.txt"]);
    ok(&o);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("feed [iron-plate] at (0,4): loader"), "{err}");
    assert!(err.contains("sink [iron-gear-wheel] at (2,-2)"), "{err}");
    let copy = std::fs::read_to_string(d.join("t.txt")).unwrap();
    assert!(copy.starts_with('0'), "{copy}");
    let r: Value = serde_json::from_str(&std::fs::read_to_string(d.join("t_feeds.json")).unwrap()).unwrap();
    assert_eq!(r["feeds"][0]["items"][0], "iron-plate");
    assert_eq!(r["sinks"][0]["items"][0], "iron-gear-wheel");
    assert_eq!(r["planned"]["iron-gear-wheel"], 1.5);

    // Without --out the copy is printed.
    let out = ok(&fo(&d, &["bp", "testcopy", &gears()]));
    assert_eq!(out.trim(), copy.trim());
}

#[test]
fn benchmark_prints_the_tables_and_writes_json() {
    let d = scratch("benchmark");
    let b = fixtures().join("benchmark");
    let p = |s: &str| b.join(s).display().to_string();
    let verify = format!("r0={}", p("verify/r0"));
    let out = ok(&fo(
        &d,
        &["bp", "benchmark", &p("designs.json"), "--solves", &p("solves"), "--verify", &verify, "--cache", &p("cache")],
    ));
    assert!(out.contains("| gears |") && out.contains("| circ |"), "{out}");
    let o = fo(
        &d,
        &["bp", "benchmark", &p("designs.json"), "--solves", &p("solves"), "--cache", &p("cache"), "--json", "b.json"],
    );
    ok(&o);
    let rows: Value = serde_json::from_str(&std::fs::read_to_string(d.join("b.json")).unwrap()).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2);
    let o = fo(&d, &["bp", "benchmark", &p("designs.json"), "--solves", &p("solves"), "--verify", "nolabel"]);
    assert!(String::from_utf8_lossy(&o.stderr).contains("LABEL=DIR"));
}

#[test]
fn fetch_reads_the_cache_and_turns_down_bad_keys_offline() {
    let d = scratch("fetch");
    let cache = d.join("cache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::copy(book(), cache.join("-FixtureBook01.json")).unwrap();
    let c = cache.display().to_string();
    // Cached: no request. A key after `--`, or the page link.
    for key in [vec!["--", "-FixtureBook01"], vec!["https://www.factorio.school/view/-FixtureBook01"]] {
        let mut args = vec!["bp", "fetch", "get", "--cache", &c];
        args.extend(key);
        let out = ok(&fo(&d, &args));
        assert!(out.starts_with("-FixtureBook01    12 favs  Fixture science book"), "{out}");
    }
    assert!(!cache.join(".last_request").exists(), "nothing was requested");

    // A key that would leave the cache is an error before any request.
    let o = fo(&d, &["bp", "fetch", "get", "--cache", &c, "../../etc"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("is not a factorio.school blueprint key"));
    assert!(!cache.join(".last_request").exists());
}

#[test]
fn a_missing_file_is_named() {
    let d = scratch("missing");
    let o = fo(&d, &["bp", "analyze", "nope.txt"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("nope.txt: no such file"));
}
