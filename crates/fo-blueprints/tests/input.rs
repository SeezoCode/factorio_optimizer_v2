//! Reading blueprints: strings, JSON, factorio.school records, files; books, their index paths and picking one.

mod common;

use common::*;
use fo_blueprints::input::{list_lines, path_str};
use fo_blueprints::{decode, pick, read_input, walk};
use serde_json::{json, Value};

fn gears() -> Value {
    blueprint(
        "Gears 1/s",
        vec![
            machine("assembling-machine-2", "iron-gear-wheel", 0, 0),
            belt(0, 4, E),
            belt(1, 4, E),
            belt(2, 4, E),
            inserter("inserter", 1, 3, S),
            inserter("inserter", 1, -1, S),
            chest(1, -2),
        ],
    )
}

/// A book: gears at index 0, a book at index 3 holding circuits at index 5 and red science without an index (its
/// place, 1), and an upgrade planner (no blueprint).
fn book() -> Value {
    json!({"blueprint_book": {"label": "Science", "blueprints": [
        {"index": 0, "blueprint": gears()},
        {"index": 3, "blueprint_book": {"label": "inner", "blueprints": [
            {"index": 5, "blueprint": blueprint("Circuits", vec![machine("assembling-machine-1", "electronic-circuit", 0, 0)])},
            {"blueprint": blueprint("Red science", vec![machine("assembling-machine-1", "automation-science-pack", 0, 0)])},
        ]}},
        {"index": 2, "upgrade_planner": {"label": "upgrades"}},
    ]}})
}

#[test]
fn a_book_walked_in_order_with_index_paths() {
    let b = book();
    let all = walk(&b);
    let paths: Vec<String> = all.iter().map(|x| path_str(&x.path)).collect();
    assert_eq!(paths, vec!["0", "3/5", "3/1"]);
    assert_eq!(path_str(&walk(&wrap(gears()))[0].path), "-");
}

#[test]
fn picking_by_path_or_label() {
    let b = book();
    let label = |p: &str| pick(&b, Some(p)).unwrap().blueprint["label"].as_str().unwrap().to_string();
    assert_eq!(label("3/5"), "Circuits");
    assert_eq!(label("0"), "Gears 1/s");
    assert_eq!(label("RED"), "Red science");
    let err = |p: Option<&str>| pick(&b, p).unwrap_err().to_string();
    assert_eq!(err(Some("9")), "nothing in the book matches \"9\"");
    assert_eq!(err(Some("blue")), "nothing in the book matches \"blue\"");
    assert_eq!(err(None), "a book of 3 blueprints: use --list, then --pick");
    // A lone blueprint needs no pick; an empty book has nothing to pick (analyze.py failed with an IndexError).
    assert_eq!(pick(&wrap(gears()), None).unwrap().blueprint["label"], "Gears 1/s");
    let empty = json!({"blueprint_book": {"label": "empty", "blueprints": []}});
    assert_eq!(pick(&empty, None).unwrap_err().to_string(), "no blueprint in it");
}

#[test]
fn the_list() {
    let lines = list_lines(&book());
    assert_eq!(lines[0], "Science: 3 blueprints");
    assert_eq!(lines[1], format!("  0        2.0      7 ents  {:50}  1 iron-gear-wheel", "Gears 1/s"));
    assert_eq!(lines[2], format!("  3/5      2.0      1 ents  {:50}  1 electronic-circuit", "Circuits"));
    assert_eq!(lines.len(), 4);
}

#[test]
fn every_form_of_a_blueprint_decodes_to_the_same() {
    let obj = wrap(gears());
    let s = encode(&obj);
    assert_eq!(decode(&s).unwrap(), obj);
    assert_eq!(decode(&format!("  {s}\n")).unwrap(), obj);
    assert_eq!(decode(&obj.to_string()).unwrap(), obj);
    // A factorio.school record, as the fetch cache keeps it.
    let rec = json!({"title": "t", "numberOfFavorites": 3, "blueprintString": s});
    assert_eq!(decode(&rec.to_string()).unwrap(), obj);
    assert!(decode("0notbase64!").is_err());
}

#[test]
fn reading_the_argument() {
    let dir = scratch("read-input");
    let f = dir.join("best_output_string.txt");
    let s = encode(&wrap(gears()));
    std::fs::write(&f, &s).unwrap();
    assert_eq!(read_input(f.to_str().unwrap()).unwrap(), s);
    assert_eq!(read_input(&s).unwrap(), s);
    // A mistyped file name is said to be one (analyze.py took it for a blueprint string: "Incorrect padding").
    let e = read_input("runs/red/best_output_strng.txt").unwrap_err().to_string();
    assert_eq!(e, "runs/red/best_output_strng.txt: no such file, and not a blueprint string or JSON");
}
