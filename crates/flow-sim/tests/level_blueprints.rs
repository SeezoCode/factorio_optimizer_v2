//! Help-level blueprints (flow_sim::model::parts): the blueprint of the check's test copy after its build at a level,
//! made from the layout, against the game's own blueprint of that copy and against what fo-check's merge_built makes
//! of it.
//!
//! tests/fixtures/model/<fixture>/built.txt is the check's --export-built of the fixture's blueprint under its
//! params.json (Factorio 2.1 headless, the check's export_only run: the copy right after the build, before the reserve
//! gates it sets later). Where that was another run than the model export's, its first unit number is run.json
//! "built_first_unit"; the cells' programs are compared with the fixture's model export (game.json.gz, run.json
//! "first_unit"), as the game's blueprint of a copy built by script has none (a blueprint made by script raises no
//! setup event, so the flow-combinator mod writes no tags). py_science_1_L1c (solves/py1_L1c with the params
//! fo-check's build_params gives it at L1c) has both from one run, and factory.txt, the run's own factory blueprint.

use flow_sim::model::parts::{self, LevelBlueprint};
use flow_sim::model::{self, Options, Protos};
use fo_check::tag::{merge_built, EXTRAS};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("repository root")
}

fn fixture_dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/model").join(name)
}

fn read_gz(p: &Path) -> Value {
    let mut s = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(p).expect("fixture")).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

fn data_text(name: &str) -> String {
    if name == "recipes.json" {
        fo_core::data::loader::read_resource_or_file("recipes.json").expect("built-in data")
    } else {
        std::fs::read_to_string(root().join(name)).expect("game data")
    }
}

struct Case {
    /// The fixture's blueprint (the test copy as the check gets it), its JSON.
    bp: Value,
    level: LevelBlueprint,
    /// The game's blueprint of the built copy, its JSON.
    built: Value,
    /// The game's model export of the copy (its cells' programs).
    game: Value,
}

fn case(name: &str) -> Case {
    let d = fixture_dir(name);
    let run: Value = serde_json::from_str(&std::fs::read_to_string(d.join("run.json")).unwrap()).unwrap();
    let text = std::fs::read_to_string(d.join("blueprint.txt")).unwrap().trim().to_string();
    let params: Value = serde_json::from_str(&std::fs::read_to_string(d.join("params.json")).unwrap()).unwrap();
    let data_text = data_text(run["data"].as_str().unwrap());
    let data = model::raw_root_data(&data_text).unwrap();
    let protos = Protos::built_in(&model::mods_of(&data_text)).unwrap();
    // (At the model export's first unit number: the cells' programs name belt networks by a belt's unit number.)
    let opts = Options {
        tick: run["tick"].as_u64().unwrap(),
        first_unit: run["first_unit"].as_u64().unwrap_or(Options::default().first_unit),
        reserve_gates: false,
    };
    let level = parts::level_blueprint(&Value::String(text.clone()), &data, &protos, &params, &opts).unwrap();
    // (Only parts standing on another entity, as the game has them too: see level_l1c_py_science_1.)
    assert!(level.warnings.iter().all(|w| w.contains(" stands on a ")), "{name}: {:?}", level.warnings);
    let built = fo_check::tag::decode(std::fs::read_to_string(d.join("built.txt")).unwrap().trim()).unwrap();
    Case {
        bp: model::blueprint_json(&Value::String(text)).unwrap(),
        level,
        built: built["blueprint"].clone(),
        game: read_gz(&d.join("game.json.gz")),
    }
}

/// An entity's place: its name and position in half tiles, shifted by (dx, dy).
type Key = (String, i64, i64);

fn key(e: &Value, dx: f64, dy: f64) -> Key {
    let h = |v: &Value, d: f64| ((v.as_f64().unwrap() - d) * 2.0).round() as i64;
    (e["name"].as_str().unwrap().to_string(), h(&e["position"]["x"], dx), h(&e["position"]["y"], dy))
}

fn ents(bp: &Value) -> &[Value] {
    bp["entities"].as_array().map_or(&[], |a| a.as_slice())
}

fn wires(bp: &Value) -> &[Value] {
    bp.get("wires").and_then(|w| w.as_array()).map_or(&[], |a| a.as_slice())
}

/// What the comparison looks at in an entity: its direction and circuit settings.
fn looks(e: &Value) -> Value {
    json!({
        "direction": e.get("direction").cloned().unwrap_or(json!(0)),
        "control_behavior": e.get("control_behavior").cloned().unwrap_or(Value::Null),
        "use_filters": e.get("use_filters").cloned().unwrap_or(json!(false)),
    })
}

/// The shift that puts the built copy on the blueprint: the one under which a machine with the anchor's recipe and
/// most entities fall onto the blueprint's own (as merge_built finds it).
fn shift(bp: &Value, built: &Value) -> (f64, f64) {
    let anchor = ents(bp).iter().find(|e| e.get("recipe").is_some()).expect("a machine with a recipe");
    let mine: BTreeSet<Key> = ents(bp).iter().map(|e| key(e, 0.0, 0.0)).collect();
    let mut best: Option<(usize, f64, f64)> = None;
    for e in ents(built) {
        if e["name"] == anchor["name"] && e.get("recipe") == anchor.get("recipe") {
            let dx = e["position"]["x"].as_f64().unwrap() - anchor["position"]["x"].as_f64().unwrap();
            let dy = e["position"]["y"].as_f64().unwrap() - anchor["position"]["y"].as_f64().unwrap();
            let n = ents(built).iter().filter(|x| mine.contains(&key(x, dx, dy))).count();
            if best.is_none_or(|(b, _, _)| n > b) {
                best = Some((n, dx, dy));
            }
        }
    }
    let (_, dx, dy) = best.expect("the anchor in the built copy");
    (dx, dy)
}

/// A wire: its two ends (place, connector), the lesser first.
type Wire = ((Key, i64), (Key, i64));

/// A blueprint's entities by place, and its wires.
fn by_place(bp: &Value, dx: f64, dy: f64, skip: &BTreeSet<Key>) -> (BTreeMap<Key, Value>, BTreeSet<Wire>) {
    let mut at = BTreeMap::new();
    let mut of: BTreeMap<i64, Key> = BTreeMap::new();
    for e in ents(bp) {
        let k = key(e, dx, dy);
        if skip.contains(&k) {
            continue;
        }
        of.insert(e["entity_number"].as_i64().unwrap(), k.clone());
        assert!(at.insert(k.clone(), e.clone()).is_none(), "two entities at {k:?}");
    }
    let mut ws = BTreeSet::new();
    for w in wires(bp) {
        let n = |i: usize| w[i].as_i64().unwrap();
        if let (Some(a), Some(b)) = (of.get(&n(0)), of.get(&n(2))) {
            let (a, b) = ((a.clone(), n(1)), (b.clone(), n(3)));
            ws.insert(if a <= b { (a, b) } else { (b, a) });
        }
    }
    (at, ws)
}

/// The check's harness in the game's blueprint: its energy interfaces and the pole beside each.
fn harness(built: &Value, dx: f64, dy: f64) -> BTreeSet<Key> {
    let mut out = BTreeSet::new();
    for e in ents(built).iter().filter(|e| e["name"] == "electric-energy-interface") {
        let (x, y) = (e["position"]["x"].as_f64().unwrap(), e["position"]["y"].as_f64().unwrap());
        out.insert(key(e, dx, dy));
        out.insert(key(&json!({"name": "medium-electric-pole", "position": {"x": x + 1.5, "y": y - 0.5}}), dx, dy));
    }
    out
}

/// The level's blueprint is the game's blueprint of the built copy (but the check's harness), entity for entity:
/// the same entities at the same places with the same direction and circuit settings, and the same wires.
fn same_as_game(name: &str, c: &Case) -> (usize, usize) {
    let lbp = &c.level.blueprint["blueprint"];
    let (dx, dy) = shift(lbp, &c.built);
    let (game, gwires) = by_place(&c.built, dx, dy, &harness(&c.built, dx, dy));
    let (mine, mwires) = by_place(lbp, 0.0, 0.0, &BTreeSet::new());
    let only_game: Vec<&Key> = game.keys().filter(|k| !mine.contains_key(*k)).collect();
    let only_mine: Vec<&Key> = mine.keys().filter(|k| !game.contains_key(*k)).collect();
    assert!(
        only_game.is_empty() && only_mine.is_empty(),
        "{name}: only in the game's {only_game:?}, only in mine {only_mine:?}"
    );
    let mut bad = vec![];
    for (k, g) in &game {
        let (a, b) = (looks(g), looks(&mine[k]));
        if a != b {
            bad.push(format!("{k:?}\n  game {a}\n  mine {b}"));
        }
    }
    assert!(
        bad.is_empty(),
        "{name}: {} entities differ:\n{}",
        bad.len(),
        bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
    let only_game: Vec<_> = gwires.difference(&mwires).collect();
    let only_mine: Vec<_> = mwires.difference(&gwires).collect();
    assert!(
        only_game.is_empty() && only_mine.is_empty(),
        "{name}: wires only in the game's {only_game:?}\nonly in mine {only_mine:?}"
    );
    (game.len(), gwires.len())
}

/// merge_built's blueprint from the game's export: its parts (the kinds in EXTRAS and pipes) and the circuit settings
/// it carries over are the level's, and so are its wires.
fn same_as_merge(name: &str, c: &Case) -> usize {
    let mut merged = json!({ "blueprint": c.bp.clone() });
    let mut pipes: BTreeSet<String> = ents(&c.bp)
        .iter()
        .filter_map(|e| e["name"].as_str())
        .filter(|n| n.contains("pipe") && !n.contains("infinity"))
        .map(str::to_string)
        .collect();
    pipes.insert("pipe".into());
    merge_built(&mut merged, &json!({ "blueprint": c.built.clone() }), &pipes).unwrap();
    let merged = &merged["blueprint"];
    let lbp = &c.level.blueprint["blueprint"];
    let (theirs, twires) = by_place(merged, 0.0, 0.0, &BTreeSet::new());
    let (mine, mwires) = by_place(lbp, 0.0, 0.0, &BTreeSet::new());
    // (merge_built leaves out the helper poles and the cells, and so the wires to them: an entity wired to the check's
    // parts only through those keeps no settings there. Counted, not compared.)
    let only_through: BTreeSet<&Key> = mwires
        .iter()
        .flat_map(|(a, b)| [(a, b), (b, a)])
        .filter(|(a, b)| theirs.contains_key(&a.0) && !theirs.contains_key(&b.0))
        .map(|(a, _)| &a.0)
        .collect();
    let (orig, _) = by_place(&c.bp, 0.0, 0.0, &BTreeSet::new());
    // (merge_built keeps the infinity pipes a real void stands on: --with-built takes them away after.)
    let mut bad = vec![];
    let mut n = 0;
    let mut dropped = 0;
    for (k, t) in &theirs {
        match mine.get(k) {
            Some(m) if looks(m) == looks(t) => n += EXTRAS.contains(&k.0.as_str()) as usize,
            Some(_) if orig.get(k).is_some_and(|o| looks(o) == looks(t)) && only_through.contains(k) => dropped += 1,
            Some(m) => bad.push(format!("{k:?}\n  merged {}\n  mine   {}", looks(t), looks(m))),
            None if k.0 == "infinity-pipe" => {}
            None => bad.push(format!("{k:?} only merged")),
        }
    }
    if dropped > 0 {
        eprintln!("{name}: merge_built leaves out the settings of {dropped} entities wired only through a helper pole or cell");
    }
    for (k, m) in &mine {
        if EXTRAS.contains(&k.0.as_str()) && !theirs.contains_key(k) {
            bad.push(format!("{k:?} only mine ({})", looks(m)));
        }
    }
    assert!(
        bad.is_empty(),
        "{name}: {} differ from merge_built's:\n{}",
        bad.len(),
        bad.iter().take(8).cloned().collect::<Vec<_>>().join("\n")
    );
    // Its wires are the level's among the entities it has.
    let mwires: BTreeSet<_> =
        mwires.into_iter().filter(|(a, b)| theirs.contains_key(&a.0) && theirs.contains_key(&b.0)).collect();
    let only_merged: Vec<_> = twires.difference(&mwires).collect();
    let only_mine: Vec<_> = mwires.difference(&twires).collect();
    assert!(
        only_merged.is_empty() && only_mine.is_empty(),
        "{name}: wires only merged {only_merged:?}\nonly mine {only_mine:?}"
    );
    n
}

/// Each cell carries the program the check gave it (the model export's flow_cfg, at the same place).
fn cells_programmed(name: &str, c: &Case) -> usize {
    let lbp = &c.level.blueprint["blueprint"];
    // (The model export is in the game's frame: the cells' place shifted as the game's blueprint is.)
    let game_cfg: Vec<&Value> =
        c.game["entities"].as_array().unwrap().iter().filter(|e| e.get("flow_cfg").is_some()).collect();
    let cells: Vec<&Value> = ents(lbp).iter().filter(|e| e["name"] == "flow-combinator").collect();
    assert_eq!(cells.len(), game_cfg.len(), "{name}: cells");
    // (Numbers to a part in a billion: the check's arithmetic in Lua and the model's in Rust can differ in the last
    // digit, as the model's calibration allows.)
    fn close(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => {
                let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
                (x - y).abs() <= 1e-9 * x.abs().max(y.abs()).max(1.0)
            }
            (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| close(p, q)),
            (Value::Object(x), Value::Object(y)) => {
                x.len() == y.len() && x.iter().all(|(k, p)| y.get(k).is_some_and(|q| close(p, q)))
            }
            _ => a == b,
        }
    }
    let mut left: Vec<&Value> = game_cfg.iter().map(|g| &g["flow_cfg"]).collect();
    for e in &cells {
        let cfg = e.pointer("/tags/flow_combinator").unwrap_or_else(|| panic!("{name}: a cell without a program"));
        let Some(i) = left.iter().position(|g| close(g, cfg)) else {
            panic!("{name}: a cell's program the game's export has not: {cfg}");
        };
        left.remove(i);
    }
    cells.len()
}

fn check(name: &str) -> Case {
    let c = case(name);
    let (n, w) = same_as_game(name, &c);
    let extras = same_as_merge(name, &c);
    let cells = cells_programmed(name, &c);
    eprintln!(
        "{name}: {n} entities and {w} wires as the game's; {extras} of merge_built's parts; {cells} cells; parts {:?}",
        c.level.added
    );
    c
}

#[test]
fn level_l1c_vanilla_t3() {
    let c = check("vanilla_t3_L1c");
    assert!(c.level.added.get("flow-combinator").is_some_and(|&n| n > 0));
}

#[test]
fn level_l1c_py_automation() {
    let c = check("py_automation_L1c");
    assert!(c.level.added.get("flow-combinator").is_some_and(|&n| n > 0));
}

#[test]
fn level_l1_vanilla_t3() {
    let c = check("vanilla_t3_L1");
    assert!(c.level.added.get("decider-combinator").is_some_and(|&n| n > 0));
}

#[test]
fn level_l1_py_automation() {
    check("py_automation_L1");
}

#[test]
fn level_l1_py_science_1() {
    let c = check("py_science_1_L1");
    assert!(c.level.added.get("steel-chest").is_some_and(|&n| n > 0));
    assert!(c.level.warnings.is_empty(), "{:?}", c.level.warnings);
}

/// Py science 1 at L1c (65 cells; inserters reading their hand, a wired belt with nothing set): two helper poles
/// stand on a pipe in the game's copy as in the level's blueprint, which says so (a blueprint holds both, the game
/// builds one of them from it).
#[test]
fn level_l1c_py_science_1() {
    let c = check("py_science_1_L1c");
    assert_eq!(c.level.added.get("flow-combinator"), Some(&65));
    let on: Vec<&String> = c.level.warnings.iter().filter(|w| w.contains("medium-electric-pole")).collect();
    assert_eq!(on.len(), 2, "{:?}", c.level.warnings);
}

/// The player's blueprint at a level (parts::onto_factory) on Py science 1 at L1c (factory.txt: the run's
/// best_output_string.txt): the factory's own entities with the level's settings, the parts, no feeds; where the test
/// copy had an output port's infinity pipe in place of the factory's overflow valve and the check built a real void,
/// its pipe end takes the valve's place (32 ports); the cells keep their programs; the wires are the level's but those
/// to a feed (none here).
#[test]
fn level_l1c_py_science_1_onto_the_factory() {
    let c = check("py_science_1_L1c");
    let text = std::fs::read_to_string(fixture_dir("py_science_1_L1c").join("factory.txt")).unwrap();
    let factory = model::blueprint_json(&Value::String(text.trim().to_string())).unwrap();
    let (bp, carried) = parts::onto_factory(&Value::String(text.trim().to_string()), &c.level, false).unwrap();
    let bp = &bp["blueprint"];
    assert_eq!(carried.added, c.level.added);
    assert_eq!(carried.replaced.get("py-overflow-valve"), Some(&32), "{:?}", carried.replaced);
    assert_eq!(carried.wires_left, 0);
    let n = |b: &Value| ents(b).len();
    let parts: usize = carried.added.values().sum();
    let replaced: usize = carried.replaced.values().sum();
    assert_eq!(n(bp), n(&factory) + parts - replaced);
    assert!(!ents(bp)
        .iter()
        .any(|e| e["name"].as_str().is_some_and(|s| s.contains("infinity") || s.contains("loader"))));
    // Each of the level's entities but the test copy's own (its feeds, and an underground pipe pair one fluid feed
    // runs through) is in it, with the same settings, and each wire between them.
    let (mine, mwires) = by_place(bp, 0.0, 0.0, &BTreeSet::new());
    let (level, lwires) = by_place(&c.level.blueprint["blueprint"], 0.0, 0.0, &BTreeSet::new());
    let (own, _) = by_place(&factory, 0.0, 0.0, &BTreeSet::new());
    let part = |e: &Value| c.level.parts.contains(&e["entity_number"].as_i64().unwrap());
    let test_only: BTreeSet<&Key> =
        level.iter().filter(|(k, e)| !part(e) && !own.contains_key(*k)).map(|(k, _)| k).collect();
    assert_eq!(test_only.iter().filter(|k| !k.0.contains("infinity") && !k.0.contains("loader")).count(), 2);
    for (k, e) in &level {
        if test_only.contains(k) {
            continue;
        }
        let m = mine.get(k).unwrap_or_else(|| panic!("{k:?} not in the factory's blueprint"));
        assert_eq!(looks(m), looks(e), "{k:?}");
        assert_eq!(
            m.get("tags").and_then(|t| t.get("flow_combinator")),
            e.get("tags").and_then(|t| t.get("flow_combinator"))
        );
    }
    let lwires: BTreeSet<Wire> =
        lwires.into_iter().filter(|(a, b)| !test_only.contains(&a.0) && !test_only.contains(&b.0)).collect();
    assert_eq!(mwires, lwires);
}
