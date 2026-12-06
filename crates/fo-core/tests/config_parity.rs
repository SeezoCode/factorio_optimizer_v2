//! Parity with the Kotlin version: how job files and tuning are read. The golden file comes from
//! tests/golden/src/ConfigDump.java (tests/golden/make.sh): every job in the repository and the hand-made edge cases
//! in tests/golden/jobs_invalid, each as written back with every default filled in, or the error it was refused with.
//!
//! A job's checks (validate) must fail with the same message; a file that does not read as a job at all (unknown key,
//! wrong type, missing field) must fail too, with the JSON reader's own message, which differs between the versions.
//! Jobs load game data (process-wide tables) in turn, so everything runs in one test, in the golden file's order.
//!
//! A job file changed on purpose since (the campaign jobs without `search.stop_after`, 2026-12-06) differs from its
//! golden: tests/golden/blessed/config_parity.json holds such jobs as read now (common::Blessed). Jobs taken out of
//! `jobs/` (2026-12-06) are read from their copies under tests/golden/jobs_retired/, at the same relative path.

mod common;
use common::{digest_of, golden, job_file, root, Blessed};
use fo_core::config::{RunConfiguration, Tuning};
use fo_core::util::json::to_value;
use fo_core::util::jsoncmp::diff;
use serde_json::{json, Map, Value};

fn check(what: &str, expected: &Value, actual: &Value, failures: &mut Vec<String>) {
    for d in diff(expected, actual, 0.0, 10) {
        failures.push(format!("{}: {}", what, d));
    }
}

/// Tuning settings the Kotlin version did not have (section, key, default): added to its dumps before comparing, so a
/// new setting is declared here and every other value is still compared.
const RUST_ONLY_TUNING: &[(&str, &str, i64)] =
    &[("planner", "fixed_charge_rounds", 3), ("planner", "fixed_charge_searches", 4)];

fn with_rust_only(kotlin: &Value) -> Value {
    let mut t = kotlin.clone();
    for &(section, key, default) in RUST_ONLY_TUNING {
        t[section][key] = json!(default);
    }
    t
}

#[test]
fn jobs_and_tuning_read_as_in_kotlin() {
    std::env::set_current_dir(root()).expect("cd to the repository");
    let g = golden("config.json.gz");
    let mut failures = Vec::new();

    check("built-in tuning", &with_rust_only(&g["tuning_builtin"]), &to_value(&Tuning::default()), &mut failures);
    check("tuning.json", &with_rust_only(&g["tuning_defaults"]), &to_value(&Tuning::defaults()), &mut failures);
    let place = Tuning::defaults().place;
    let qs: Vec<f64> = (0..=80).map(|k| place.q(k)).collect();
    check("q(k)", &g["q"], &json!(qs), &mut failures);

    for case in g["overrides"].as_array().unwrap() {
        let text = case[0].as_str().unwrap();
        let o: Map<String, Value> = serde_json::from_str(text).unwrap();
        let ours = Tuning::default().with_overrides(Some(&o));
        match (&case[1].get("ok"), ours) {
            (Some(exp), Ok(t)) => {
                check(&format!("override {}", text), &with_rust_only(exp), &to_value(&t), &mut failures)
            }
            (None, Err(e)) => {
                let theirs = case[1]["error"].as_str().unwrap();
                let prefix = "Bad tuning override (keys and layout as in tuning.json): ";
                if !(theirs.starts_with(prefix) && e.to_string().starts_with(prefix)) {
                    failures.push(format!("override {}: {} vs {}", text, theirs, e));
                }
            }
            (Some(_), Err(e)) => failures.push(format!("override {}: refused: {}", text, e)),
            (None, Ok(_)) => failures.push(format!("override {}: accepted, Kotlin refused it", text)),
        }
    }

    let jobs = g["jobs"].as_array().unwrap();
    assert!(jobs.len() > 90, "golden jobs: {}", jobs.len());
    let mut blessed = Blessed::load("config_parity");
    let mut read = 0;
    for case in jobs {
        let file = case[0].as_str().unwrap();
        let exp = &case[1];
        match (exp.get("ok"), RunConfiguration::load(&job_file(file).to_string_lossy())) {
            (Some(job), Ok(c)) => {
                read += 1;
                let mut differs = Vec::new();
                let ours = to_value(&c);
                check(file, job, &ours, &mut differs);
                let weave = c.weave().map(|t| json!([t.key, t.throughput]));
                check(&format!("{} weave", file), &exp["weave"], &json!(weave), &mut differs);
                check(
                    &format!("{} module quality", file),
                    &exp["module_quality"],
                    &json!(c.module_quality()),
                    &mut differs,
                );
                let rr: Vec<Value> = c.reserved_rects(40, 30).iter().map(|r| json!([r.x, r.y, r.w, r.h])).collect();
                check(&format!("{} reserved", file), &exp["reserved"], &json!(rr), &mut differs);
                check(&format!("{} B14", file), &exp["b14"], &json!(c.trick("B14")), &mut differs);
                let all = json!([ours, weave, c.module_quality(), rr, c.trick("B14")]).to_string();
                let d = (!differs.is_empty()).then(|| differs.join("\n"));
                failures.extend(blessed.check(file, d, digest_of(&all)));
            }
            (None, Err(e)) => {
                let theirs = exp["error"].as_str().unwrap();
                let (kind, msg) = theirs.split_once(": ").unwrap();
                let ours = format!("{:#}", e);
                // Our checks: the same message. The JSON reader's own errors (also inside a tuning override): any error.
                let reader = "Bad tuning override (keys and layout as in tuning.json): ";
                let ours_differs = if msg.starts_with(reader) { !ours.starts_with(reader) } else { ours != msg };
                if (kind == "IllegalArgumentException" || kind == "IllegalStateException") && ours_differs {
                    failures.push(format!("{}: refused with '{}', Kotlin: '{}'", file, ours, msg));
                }
            }
            (Some(_), Err(e)) => failures.push(format!("{}: refused: {:#}", file, e)),
            (None, Ok(_)) => failures.push(format!("{}: accepted, Kotlin refused it: {}", file, exp["error"])),
        }
    }
    blessed.save();
    assert!(read > 60, "jobs read: {}", read);
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
}
