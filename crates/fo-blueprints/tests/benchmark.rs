//! The benchmark tables from fixtures (tests/fixtures/benchmark): two hand-made community designs in a cached record
//! shaped like factorio.school's, the optimizer's layouts for their jobs (one in a run folder of `fo run`, one in an
//! old out folder) and in-game check logs.

mod common;

use anyhow::bail;
use common::*;
use fo_blueprints::benchmark::{measure_all, parse_verify, tables, Design, Sources};
use fo_blueprints::fetch::{Clock, Fetcher, Transport};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// No network in tests: every request fails.
struct Offline;

impl Transport for Offline {
    fn get(&self, url: &str, _: &str) -> anyhow::Result<Vec<u8>> {
        bail!("offline: {url}")
    }
}

struct NoClock;

impl Clock for NoClock {
    fn now(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
    fn sleep(&self, _: Duration) {}
}

/// The fixtures, copied where the test may write.
fn bench(name: &str) -> PathBuf {
    let d = scratch(name);
    copy_tree(&fixtures().join("benchmark"), &d);
    d
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let p = e.path();
        if p.is_dir() {
            copy_tree(&p, &to.join(e.file_name()));
        } else {
            std::fs::copy(&p, to.join(e.file_name())).unwrap();
        }
    }
}

fn designs(dir: &Path) -> Vec<Design> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("designs.json")).unwrap()).unwrap()
}

#[test]
fn the_tables() {
    let dir = bench("benchmark-tables");
    let fetcher = Fetcher { cache: dir.join("cache"), transport: Offline, clock: NoClock };
    let record = |k: &str| fetcher.get(k).map(|(_, r)| r);
    let src = Sources {
        solves: dir.join("solves"),
        verify: vec![("r0".into(), dir.join("verify/r0"))],
        bases: vec![dir.clone()],
        record: &record,
    };
    let rows = measure_all(&designs(&dir), data(), &src).unwrap();
    assert_eq!(rows[0].favorites, 12);
    let t = tables(&rows, &["r0".to_string()]);
    let url = "https://www.factorio.school/view/-FixtureBook01";
    let want = format!(
        "| design | made /s | community box = area | machines | beacons | belt tiles | inserters (DI) | poles \
         | solver box = area | machines | beacons | belt tiles | inserters (DI) | poles | solver ÷ community, area per item/s |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| [gears]({url}) Gears 1.5/s | iron-gear-wheel 1.5 | 3×7 = 21 | 1 | 0 | 3 | 2 (0) | 0 | 4×7 = 28 | 1 | 0 | 6 | 2 (0) | 1 | 1.33 |
| [circ]({url}) Circuits | circuit 0.667 | 7×3 = 21 | 2 | 0 | 0 | 1 (1) | 0 | 11×3 = 33 | 3 | 0 | 0 | 2 (2) | 0 | 1.05 |

| design | community in game: research r0 | solver in game |
|---|---|---|
| gears | iron-gear-wheel 1.20 ✗ | iron-gear-wheel 1.50 |
| circ | – | – |

| design | inserters per machine (C / S) | belt tiles per machine | undergrounds | splitters | direct insertion \
         | long-handed over a belt | belts with 2+ items | belts served from both sides |
|---|---|---|---|---|---|---|---|---|
| gears | 2.0 / 2.0 | 3.0 / 6.0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 | 0 / 0 |
| circ | 0.5 / 0.7 | 0.0 / 0.0 | 0 / 0 | 0 / 0 | 1 / 2 | 0 / 0 | 0 / 0 | 0 / 0 |"
    );
    assert_eq!(t, want);
    // The JSON has every metric.
    let j = serde_json::to_value(&rows).unwrap();
    assert_eq!(j[1]["solver"]["n_machines"], 3);
    assert_eq!(j[0]["verify"][0]["verdict"], "FAIL");
}

#[test]
fn without_solver_layouts_or_logs() {
    let dir = bench("benchmark-bare");
    std::fs::remove_dir_all(dir.join("solves")).unwrap();
    let fetcher = Fetcher { cache: dir.join("cache"), transport: Offline, clock: NoClock };
    let record = |k: &str| fetcher.get(k).map(|(_, r)| r);
    let src = Sources { solves: dir.join("solves"), verify: vec![], bases: vec![dir.clone()], record: &record };
    let rows = measure_all(&designs(&dir), data(), &src).unwrap();
    let t = tables(&rows, &[]);
    let lines: Vec<&str> = t.lines().collect();
    assert!(lines[2].ends_with("| 0 | – | | | | | | – |"), "{}", lines[2]);
    // (benchmark.py's header had a cell more than its separator without --verify.)
    assert_eq!(lines[5], "| design | solver in game |");
    assert_eq!(lines[6], "|---|---|");
    assert_eq!(lines[7], "| gears | – |");
    assert!(lines[12].ends_with("| 0 / – | 0 / – |"), "{}", lines[12]);
}

#[test]
fn a_missing_pick_or_record_is_named() {
    let dir = bench("benchmark-missing");
    let fetcher = Fetcher { cache: dir.join("cache"), transport: Offline, clock: NoClock };
    let record = |k: &str| fetcher.get(k).map(|(_, r)| r);
    let src = Sources { solves: dir.join("solves"), verify: vec![], bases: vec![dir.clone()], record: &record };
    let mut d = designs(&dir);
    d[0].pick = Some("7".into());
    let e = format!("{:#}", measure_all(&d[..1], data(), &src).unwrap_err());
    assert!(e.starts_with("design gears: pick \"7\": nothing in the book matches \"7\""), "{e}");
    d[0].key = "-NotCached".into();
    let e = format!("{:#}", measure_all(&d[..1], data(), &src).unwrap_err());
    assert!(e.contains("design gears: blueprint -NotCached") && e.contains("offline"), "{e}");
}

#[test]
fn check_logs() {
    let text = std::fs::read_to_string(fixtures().join("benchmark/verify/r0/gears.verify.log")).unwrap();
    let v = parse_verify(&text);
    assert_eq!(v.verdict, "FAIL");
    // Items named with a temperature or quality are read too.
    assert_eq!(v.outputs.get("iron-gear-wheel"), Some(&1.2));
    assert_eq!(v.outputs.get("steam#165"), Some(&2.0));
    assert!(!v.outputs.contains_key("iron-plate"), "inputs are not outputs");
    assert_eq!(v.reasons, "iron-gear-wheel: 1.2/s out, planned 1.5/s; 1 machine finished nothing");
    // Ports, an exponent, a total line and a mixed port.
    let v = parse_verify(
        "Outputs (per second):
  iron-plate                         at (3,0) east       1e-05  planned        1     0.0%
  iron-plate                         at (3,4) east         2.5  planned        1   250.0%
  total iron-plate                                         2.50001  planned  2  125.0%
  mixed-1                            at (0,9) south          3  planned        3   100.0%  [a 1, b 2]

PASS
",
    );
    assert_eq!(v.verdict, "PASS");
    assert_close(v.outputs["iron-plate"], 2.50001);
    assert_eq!(v.outputs.get("mixed-1"), Some(&3.0));
    assert_eq!(v.outputs.len(), 2);
    assert_eq!(parse_verify("no verdict here").verdict, "?");
}
