//! Parity with the Kotlin version's validator. The golden files come from tests/golden/src/ValidateDump.java
//! (tests/golden/make.sh): layouts the Kotlin search made (trials of jobs at a few sizes and seeds) and whole factories
//! (blueprints in solves/) and a hand-made blueprint of edge cases (tests/golden/blueprints/validator_edges.json, with
//! and without manual piping), each with the spec it was validated against and the errors found, then broken on purpose
//! by seeded edits (entities deleted, turned, moved, renamed, refiltered, given other recipes; wires cut; demand and
//! ports changed) and validated again.
//!
//! What is compared: the error list of every layout and every edit of it, exactly and in order; the inserter rates
//! the spec gives and the job's beacon.
//!
//! Known difference: with rates checked, the Kotlin validator fails on a machine whose recipe it knows nothing about
//! (an inserter between two machines, one unknown); this one leaves that pair out. Blueprint cases are dumped without
//! rate checks for that reason.
//!
//! Error lists that differ on purpose (split producers reported in machine order, not Java's hash order) pass while
//! they are the blessed ones (common::Blessed, tests/golden/blessed/validate_parity.json).
//!
//! FO_VALIDATE_FILTER=<text> runs only the cases whose file name contains it. Pyanodon factories (tens of thousands
//! of entities) run in `py_validation_matches_kotlin` (`--ignored`). Game data loads set process-wide tables, so cases
//! run one after another.

mod common;
use common::root;
use fo_core::config::RunConfiguration;
use fo_core::data::game_constants as gc;
use fo_core::data::load_root_data;
use fo_core::emit::{decode_blueprint, to_layout, Blueprint};
use fo_core::geom::{CircuitCondition, Dir, Kind, Layout, PlacedEntity, Tile};
use fo_core::plan::model::inserter_rate;
use fo_core::plan::{beacon_spec, prepare, BeaconSpec};
use fo_core::validate::*;
use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::time::Instant;

fn read_gz(path: &std::path::Path) -> Value {
    let f = std::fs::File::open(path).expect("golden file");
    let mut s = String::new();
    flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    serde_json::from_str(&s).expect("json")
}

const KINDS: [Kind; 19] = [
    Kind::Machine,
    Kind::Belt,
    Kind::UgIn,
    Kind::UgOut,
    Kind::Splitter,
    Kind::Inserter,
    Kind::Chest,
    Kind::Pole,
    Kind::InfinityPipe,
    Kind::InfinityChest,
    Kind::Pipe,
    Kind::PipeUg,
    Kind::Tank,
    Kind::Beacon,
    Kind::LoaderIn,
    Kind::LoaderOut,
    Kind::HeatPipe,
    Kind::Valve,
    Kind::Roboport,
];

fn kind(s: &str) -> Kind {
    *KINDS.iter().find(|k| k.name() == s).unwrap_or_else(|| panic!("kind {}", s))
}
fn int(v: &Value) -> i32 {
    v.as_i64().expect("int") as i32
}
fn num(v: &Value) -> f64 {
    v.as_f64().expect("number")
}
fn string(v: &Value) -> Option<String> {
    v.as_str().map(|s| s.to_string())
}
fn tile(v: &Value) -> Tile {
    Tile::new(int(&v[0]), int(&v[1]))
}
fn strs(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| a.iter().map(|s| s.as_str().unwrap().to_string()).collect())
}
fn cond(v: &Value) -> Option<CircuitCondition> {
    if v.is_null() {
        return None;
    }
    Some(CircuitCondition::new(
        v["signal"].as_str().unwrap(),
        v["comparator"].as_str().unwrap(),
        int(&v["constant"]),
        v["fluid"].as_bool().unwrap(),
    ))
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(|x| x.as_bool()).unwrap_or(false)
}
fn get<'v>(v: &'v Value, k: &str) -> &'v Value {
    v.get(k).unwrap_or(&Value::Null)
}

fn entity(v: &Value) -> PlacedEntity {
    let mut e = PlacedEntity::new(
        v["n"].as_str().unwrap(),
        kind(v["k"].as_str().unwrap()),
        int(&v["x"]),
        int(&v["y"]),
        Dir::from_name(v["d"].as_str().unwrap()),
    );
    e.w = int(&v["w"]);
    e.h = int(&v["h"]);
    e.recipe = string(get(v, "recipe"));
    e.item = string(get(v, "item"));
    e.fluid = string(get(v, "fluid"));
    e.net = get(v, "net").as_i64().map(|x| x as i32);
    e.mirror = flag(v, "mirror");
    e.drain = flag(v, "drain");
    e.circuit = cond(get(v, "circuit"));
    e.modules = strs(get(v, "modules"));
    e.blacklist = strs(get(v, "blacklist"));
    e.whitelist = strs(get(v, "whitelist"));
    e.seeds = get(v, "seeds")
        .as_array()
        .map(|a| a.iter().map(|s| (s[0].as_str().unwrap().to_string(), int(&s[1]), int(&s[2]))).collect());
    e.keep_at_most = get(v, "keep_at_most").as_f64();
    e.read_belt = flag(v, "read_belt");
    e.read_contents = flag(v, "read_contents");
    e.request = get(v, "request").as_i64().map(|x| x as i32);
    e.bar = get(v, "bar").as_i64().map(|x| x as i32);
    e.logistic = cond(get(v, "logistic"));
    e
}

fn dmap(v: &Value) -> IndexMap<String, f64> {
    v.as_array()
        .map(|a| a.iter().map(|p| (p[0].as_str().unwrap().to_string(), num(&p[1]))).collect())
        .unwrap_or_default()
}
fn imap(v: &Value) -> IndexMap<String, i32> {
    v.as_array().unwrap().iter().map(|p| (p[0].as_str().unwrap().to_string(), int(&p[1]))).collect()
}

fn machine_spec(v: &Value) -> MachineSpec {
    MachineSpec {
        product: v["product"].as_str().unwrap().to_string(),
        ingredients: v["ingredients"].as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect(),
        output_rate: num(&v["output_rate"]),
        sink_rate: num(&v["sink_rate"]),
        demand: dmap(&v["demand"]),
        needs_fluid: string(&v["needs_fluid"]),
        fluid_in: imap(&v["fluid_in"]),
        fluid_out: imap(&v["fluid_out"]),
        products: dmap(&v["products"]),
        sinks: dmap(&v["sinks"]),
        beacon_need: int(&v["beacon_need"]),
        full_rates: dmap(&v["full_rates"]),
        fluid_demand: if v["fluid_demand"].is_null() { None } else { Some(dmap(&v["fluid_demand"])) },
        filter_aliases: v["filter_aliases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_str().unwrap().to_string(), p[1].as_str().unwrap().to_string()))
            .collect(),
        ..Default::default()
    }
}

fn source(v: &Value) -> SourceSpec {
    SourceSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        lane: int(&v["lane"]),
        port: int(&v["port"]),
        requester: v["requester"].as_bool().unwrap(),
        ..SourceSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}
fn output(v: &Value) -> OutputSpec {
    OutputSpec {
        fluid: v["fluid"].as_bool().unwrap(),
        port: int(&v["port"]),
        local: v["local"].as_bool().unwrap(),
        sink: if v["sink"].is_null() { None } else { Some(tile(&v["sink"])) },
        bot: v["bot"].as_bool().unwrap(),
        ..OutputSpec::new(tile(&v["tile"]), v["item"].as_str().unwrap(), num(&v["rate"]))
    }
}

/// What a layout is validated with that mutations change, as the dump's State.
#[derive(Clone)]
struct State {
    layout: Layout,
    machines: IndexMap<Tile, MachineSpec>,
    sources: Vec<SourceSpec>,
    outputs: Vec<OutputSpec>,
}

impl State {
    /// Applies one edit as ValidateDump.edit made it.
    fn apply(&mut self, op: &Value) {
        let l = &mut self.layout;
        match op["op"].as_str().unwrap() {
            "unwire" => {
                l.wires.remove(op["k"].as_u64().unwrap() as usize);
            }
            "uncircuit" => {
                l.circuit_wires.remove(op["k"].as_u64().unwrap() as usize);
            }
            "demand" => {
                let f = num(&op["factor"]);
                let m = self.machines.get_mut(&tile(&op["tile"])).expect("machine of a demand edit");
                for v in m.demand.values_mut() {
                    *v *= f;
                }
            }
            "drop_source" => {
                self.sources.remove(op["k"].as_u64().unwrap() as usize);
            }
            "source_rate" => self.sources[op["k"].as_u64().unwrap() as usize].rate *= num(&op["factor"]),
            "drop_output" => {
                self.outputs.remove(op["k"].as_u64().unwrap() as usize);
            }
            "output_rate" => self.outputs[op["k"].as_u64().unwrap() as usize].rate *= num(&op["factor"]),
            "delete" => {
                let i = op["i"].as_u64().unwrap() as usize;
                l.entities.remove(i);
                let shift = |x: usize| if x > i { x - 1 } else { x };
                l.wires = l.wires.iter().filter(|w| w.0 != i && w.1 != i).map(|w| (shift(w.0), shift(w.1))).collect();
                l.circuit_wires = l
                    .circuit_wires
                    .iter()
                    .filter(|w| w.0 != i && w.1 != i)
                    .map(|w| (shift(w.0), shift(w.1), w.2))
                    .collect();
            }
            "set" => {
                let e = &mut l.entities[op["i"].as_u64().unwrap() as usize];
                for (k, v) in op["fields"].as_object().unwrap() {
                    match k.as_str() {
                        "dir" => e.dir = Dir::from_name(v.as_str().unwrap()),
                        "w" => e.w = int(v),
                        "h" => e.h = int(v),
                        "x" => e.x = int(v),
                        "y" => e.y = int(v),
                        "name" => e.name = v.as_str().unwrap().to_string(),
                        "recipe" => e.recipe = string(v),
                        "item" => e.item = string(v),
                        "whitelist" => e.whitelist = strs(v),
                        "blacklist" => e.blacklist = strs(v),
                        "circuit" => e.circuit = cond(v),
                        other => panic!("field {}", other),
                    }
                }
            }
            other => panic!("op {}", other),
        }
    }
}

fn error_lines(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| format!("{} at ({},{}): {}", e[0].as_str().unwrap(), e[1], e[2], e[3].as_str().unwrap()))
        .collect()
}

/// The first place two error lists differ, with a little context.
fn first_difference(kotlin: &[String], rust: &[String]) -> String {
    let i = kotlin.iter().zip(rust).position(|(a, b)| a != b).unwrap_or(kotlin.len().min(rust.len()));
    let show = |l: &[String]| {
        l.iter().skip(i).take(3).map(|s| format!("\n      {}", s)).collect::<String>()
            + if l.len() > i + 3 { "\n      ..." } else { "" }
    };
    format!(
        "{} vs {} errors, first difference at {}:\n    kotlin:{}\n    rust:{}",
        kotlin.len(),
        rust.len(),
        i,
        show(kotlin),
        show(rust)
    )
}

/// The parts of a case's spec that come from its job (trials) or the game data alone (blueprints).
struct Base<'d> {
    data: &'d fo_core::data::data_model::RootData,
    config: Option<RunConfiguration>,
    beacon: Option<BeaconSpec>,
    spec: Value,
}

impl<'d> Base<'d> {
    fn spec<'s>(&'s self, st: &State) -> ValidationSpec<'s> {
        let s = &self.spec;
        let inserter: InserterRateFn<'s> = match &self.config {
            Some(c) => {
                let g = gc::game();
                Box::new(move |n: &str, fb: bool, tb: bool| inserter_rate(&g, n, c, fb, tb))
            }
            None => Box::new(default_inserter_rate),
        };
        ValidationSpec {
            machines: st.machines.iter().map(|(t, m)| (*t, m.clone())).collect(),
            sources: st.sources.clone(),
            outputs: st.outputs.clone(),
            pole_ring: int(&s["pole_ring"]),
            outside_allowed: s["outside_allowed"].as_array().unwrap().iter().map(tile).collect::<HashSet<Tile>>(),
            require_power: s["require_power"].as_bool().unwrap(),
            fluid_mode: s["fluid_mode"].as_str().unwrap().to_string(),
            check_rates: s["check_rates"].as_bool().unwrap(),
            split_tolerance: num(&s["split_tolerance"]),
            inserter_rate: inserter,
            recipe_info: Box::new(recipe_info_from(self.data)),
            beacon: self.beacon.clone(),
            heat: if s["heat"].is_null() {
                None
            } else {
                Some(HeatSpec {
                    ports: s["heat"]["ports"].as_array().unwrap().iter().map(tile).collect::<IndexSet<Tile>>(),
                    poles: s["heat"]["poles"].as_bool().unwrap(),
                })
            },
            belt_stack: int(&s["belt_stack"]),
            spoilage: s["spoilage"].as_bool().unwrap(),
        }
    }
}

#[derive(Default)]
struct Tally {
    layouts: usize,
    layouts_ok: usize,
    mutations: usize,
    mutations_ok: usize,
    rust_secs: f64,
    kotlin_secs: f64,
    failures: Vec<String>,
    /// Layouts and edits whose errors differ from Kotlin's on purpose.
    blessed: Option<common::Blessed>,
}

fn run_trial(name: &str, base: &Base, t: &Value, layout: Layout, tally: &mut Tally) {
    let what = match t["kind"].as_str().unwrap() {
        "trial" => {
            format!("{} {}x{} seed {} ({})", name, t["size"], t["size"], t["seed"], t["stage"].as_str().unwrap_or(""))
        }
        _ => name.to_string(),
    };
    let st = State {
        layout,
        machines: base.spec["machines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (tile(&p[0]), machine_spec(&p[1])))
            .collect(),
        sources: base.spec["sources"].as_array().unwrap().iter().map(source).collect(),
        outputs: base.spec["outputs"].as_array().unwrap().iter().map(output).collect(),
    };
    // The spec's inserter rates.
    {
        let spec = base.spec(&st);
        for r in base.spec["inserter_rates"].as_array().unwrap() {
            let (n, fb, tb, want) =
                (r[0].as_str().unwrap(), r[1].as_bool().unwrap(), r[2].as_bool().unwrap(), num(&r[3]));
            let got = (spec.inserter_rate)(n, fb, tb);
            if (got - want).abs() > 1e-9 * want.abs().max(1.0) {
                tally
                    .failures
                    .push(format!("{}: inserter rate of {} ({}, {}) is {}, Kotlin's {}", what, n, fb, tb, got, want));
            }
        }
    }
    let check = |st: &State, kotlin: &Value, label: &str, case: &str, tally: &mut Tally| -> bool {
        let spec = base.spec(st);
        let t0 = Instant::now();
        let errs = validate(&st.layout, &spec);
        if label == "as made" {
            tally.rust_secs += t0.elapsed().as_secs_f64();
        }
        let ours: Vec<String> = errs.iter().map(|e| e.to_string()).collect();
        let theirs = error_lines(kotlin);
        let d = (ours != theirs).then(|| first_difference(&theirs, &ours));
        let d = match tally.blessed.as_mut() {
            Some(b) => b.check(&format!("{} {}", what, case), d, common::digest_of(&ours)),
            None => d,
        };
        match d {
            Some(d) => {
                tally.failures.push(format!("{} {}: {}", what, label, d));
                false
            }
            None => true,
        }
    };
    tally.layouts += 1;
    tally.kotlin_secs += t["seconds"].as_f64().unwrap_or(0.0);
    let n_err = t["errors"].as_array().unwrap().len();
    if check(&st, &t["errors"], "as made", "as made", tally) {
        tally.layouts_ok += 1;
    }
    let mut ok = 0;
    let muts = t["mutations"].as_array().unwrap();
    for (k, m) in muts.iter().enumerate() {
        let mut s2 = st.clone();
        for op in m["ops"].as_array().unwrap() {
            s2.apply(op);
        }
        let ops: Vec<String> = m["ops"].as_array().unwrap().iter().map(|o| o.to_string()).collect();
        if check(&s2, &m["errors"], &format!("edit {} {}", k, ops.join(" ")), &format!("edit {}", k), tally) {
            ok += 1;
        }
    }
    tally.mutations += muts.len();
    tally.mutations_ok += ok;
    eprintln!("  {}: {} errors, {}/{} edits agree", what, n_err, ok, muts.len());
}

fn run_file(path: &std::path::Path, tally: &mut Tally) {
    let g = read_gz(path);
    let name = g["name"].as_str().unwrap().to_string();
    let data_file = g["data"].as_str().unwrap().to_string();
    let base_data = load_root_data(&data_file).expect("game data");
    if g["kind"] == "trial" {
        let text = std::fs::read_to_string(g["file"].as_str().unwrap()).expect("job file");
        let config0 = RunConfiguration::parse(&text).expect("job");
        let (data, config) = prepare(&base_data, &config0);
        let beacon = beacon_spec(&data, &config).expect("beacon");
        for t in g["trials"].as_array().unwrap() {
            let spec = t["spec"].clone();
            let theirs = &spec["beacon"];
            let ours = beacon.as_ref().map(|b| {
                serde_json::json!({"name": b.name, "size": b.size, "supply": b.supply, "effectivity": b.effectivity,
                    "slots": b.slots, "modules": b.modules})
            });
            if ours.clone().unwrap_or(Value::Null) != *theirs {
                tally.failures.push(format!("{}: beacon {:?} vs Kotlin's {}", name, ours, theirs));
            }
            let base = Base { data: &data, config: Some(config.clone()), beacon: beacon.clone(), spec };
            let l = &t["layout"];
            let layout = Layout {
                circuit_wires: l["circuit_wires"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| (w[0].as_u64().unwrap() as usize, w[1].as_u64().unwrap() as usize, int(&w[2])))
                    .collect(),
                wires: l["wires"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|w| (w[0].as_u64().unwrap() as usize, w[1].as_u64().unwrap() as usize))
                    .collect(),
                ..Layout::new(
                    int(&l["w"]),
                    int(&l["h"]),
                    l["entities"].as_array().unwrap().iter().map(entity).collect(),
                )
            };
            run_trial(&name, &base, t, layout, tally);
        }
    } else {
        let t = &g["trials"][0];
        let file = g["file"].as_str().unwrap();
        let text = std::fs::read_to_string(file).expect("blueprint file");
        let bp =
            if file.ends_with(".json") { Blueprint::from_json(text.trim()) } else { decode_blueprint(text.trim()) };
        let l0 = to_layout(&bp.expect("blueprint"), 1, 1).expect("layout");
        let (mut w, mut h) = (1, 1);
        for e in &l0.entities {
            w = w.max(e.x + e.w);
            h = h.max(e.y + e.h);
        }
        if (w, h) != (int(&t["w"]), int(&t["h"])) {
            tally.failures.push(format!("{}: box {}x{} vs Kotlin's {}x{}", name, w, h, t["w"], t["h"]));
        }
        let layout = Layout { w, h, ..l0 };
        let base = Base { data: &base_data, config: None, beacon: None, spec: t["spec"].clone() };
        run_trial(&name, &base, t, layout, tally);
    }
}

fn run(py: bool) {
    std::env::set_current_dir(root()).expect("cd to the repository");
    let filter = std::env::var("FO_VALIDATE_FILTER").unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir("tests/golden/validate")
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    files.retain(|p| {
        let s = p.file_name().unwrap().to_string_lossy().to_string();
        s.ends_with(".json.gz") && s.contains(&filter) && s.starts_with("py_") == py
    });
    files.sort();
    assert!(py || files.len() >= 20 || !filter.is_empty(), "golden layouts missing from tests/golden/validate");
    // Deep belt chains: the rate walk recurses (as the Kotlin version did).
    let tally = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            let name = if py { "validate_parity_py" } else { "validate_parity" };
            let mut tally = Tally { blessed: Some(common::Blessed::load(name)), ..Tally::default() };
            for f in &files {
                eprintln!("{}", f.file_name().unwrap().to_string_lossy());
                run_file(f, &mut tally);
            }
            tally.blessed.as_ref().unwrap().save();
            tally
        })
        .unwrap()
        .join()
        .expect("parity run");
    eprintln!(
        "{}/{} layouts and {}/{} edits agree or are blessed; validation {:.2}s vs Kotlin's {:.2}s (layouts as made)",
        tally.layouts_ok, tally.layouts, tally.mutations_ok, tally.mutations, tally.rust_secs, tally.kotlin_secs
    );
    let shown: Vec<&String> = tally.failures.iter().take(40).collect();
    assert!(
        tally.failures.is_empty(),
        "{} failures (first {}):\n{}",
        tally.failures.len(),
        shown.len(),
        shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn validation_matches_kotlin() {
    run(false);
}

#[test]
#[ignore]
fn py_validation_matches_kotlin() {
    run(true);
}
