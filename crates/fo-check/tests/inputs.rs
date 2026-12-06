//! What a check reads from a run folder of either layout, or a bare blueprint file.

mod common;

use common::{root, scratch};
use fo_check::inputs::{find_file, is_rust_run, run_files, CheckInputs};
use std::path::Path;

fn runs() -> std::path::PathBuf {
    root().join("tests/golden/check/runs")
}

#[test]
fn both_run_folder_layouts() {
    // The Rust layout: job.json at the top, emit/, plan/; the check writes to check/.
    let rust = runs().join("t3");
    assert!(is_rust_run(&rust));
    let (bp, job, ports, plan, out) = run_files(&rust);
    assert_eq!(
        (bp, job, ports, plan, out),
        (
            rust.join("emit/test_output_string.txt"),
            rust.join("job.json"),
            rust.join("emit/ports.json"),
            rust.join("plan/plan.json"),
            rust.join("check")
        )
    );
    let i = CheckInputs::from_run_folder(&rust).unwrap();
    assert!(i.blueprint.starts_with('0') && !i.blueprint.ends_with('\n'));
    assert!(i.job.is_some() && i.ports.is_some() && i.plan.is_some());
    // The Kotlin version's out folder: resume/job.json, the rebalanced plan when there is one; the check writes there.
    let old = runs().join("van_t3");
    assert!(!is_rust_run(&old));
    let (bp, job, _, plan, out) = run_files(&old);
    assert_eq!(
        (bp, job, plan, out),
        (
            old.join("test_output_string.txt"),
            old.join("resume/job.json"),
            old.join("plan_rebalanced.json"),
            old.clone()
        )
    );
    let (_, _, _, plan, _) = run_files(&runs().join("van_rg"));
    assert_eq!(plan, runs().join("van_rg/plan.json"));
    let i = CheckInputs::from_run_folder(&old).unwrap();
    assert_eq!(i.targets().len(), 2);
}

#[test]
fn bare_blueprints_and_files_given_apart() {
    let dir = scratch("inputs");
    let bp = dir.join("bp.txt");
    std::fs::write(&bp, "  0eNabc\n").unwrap();
    let i = CheckInputs::load(&bp, None, None).unwrap();
    assert_eq!(i.blueprint, "0eNabc");
    assert!(i.job.is_none() && i.ports.is_none() && i.plan.is_none() && i.out.is_none());
    assert!(i.targets().is_empty());
    // --job and --ports win over the run folder's.
    let t3 = runs().join("t3");
    std::fs::write(dir.join("job.json"), r#"{"targets": [{"name": "x"}]}"#).unwrap();
    let i = CheckInputs::load(&t3, Some(&dir.join("job.json")), Some(Path::new("/no/ports.json"))).unwrap();
    assert_eq!(i.targets(), ["x".to_string()].into());
    assert!(i.ports.is_none(), "a missing file is no ports.json");
    // A run folder without its test copy (a run in test mode).
    std::fs::create_dir_all(dir.join("run/emit")).unwrap();
    std::fs::write(dir.join("run/job.json"), "{}").unwrap();
    let e = CheckInputs::from_run_folder(&dir.join("run")).unwrap_err().to_string();
    assert!(e.ends_with("emit/test_output_string.txt is missing: verify needs the test copy a run writes (not written in test mode)"), "{e}");
    assert!(CheckInputs::from_run_folder(&dir.join("nowhere")).is_err());
    std::fs::write(dir.join("job.json"), "{not json").unwrap();
    assert!(CheckInputs::load(&t3, Some(&dir.join("job.json")), None).is_err());
    // Files as given, else in the repository.
    assert_eq!(
        find_file("mods/factorio-optimizer-verify/info.json", &root()),
        Some(root().join("mods/factorio-optimizer-verify/info.json"))
    );
    assert_eq!(find_file("no/such.json", &root()), None);
    let _ = std::fs::remove_dir_all(&dir);
}
