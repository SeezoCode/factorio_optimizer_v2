//! Port of tools/factorio-verify/verify.py main() from reading the inputs to launching the game: the `params` table the
//! check's script (mods/factorio-optimizer-verify/control.lua `start`) gets with /verify_start, and the blueprint it
//! builds (tagged as tag.py tagged it, tag.rs, for --circuit and --flow-mod).
//!
//! The table's keys come in verify.py's order; maps verify.py filled from sets (whose order Python leaves to string
//! hashes, so it changes from run to run) are in name order here. The lines verify.py prints on the way are returned
//! with it.

use crate::inputs::{CheckInputs, GameEnv};
use crate::options::Options;
use crate::py::{base, fmt_g, fsum, hash_base, py_max, py_min, repr_f64, repr_value, truthy, PyNum};
use crate::tag;
use anyhow::{anyhow, bail, Context, Result};
use indexmap::{IndexMap, IndexSet};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::Path;

/// What a check sends to the game.
#[derive(Clone, Debug)]
pub struct Prepared {
    /// The params table for /verify_start, in verify.py's key order.
    pub params: Value,
    /// The blueprint string to build: the test copy, tagged for --circuit and --flow-mod.
    pub blueprint: String,
    /// The lines verify.py prints while putting the table together.
    pub lines: Vec<String>,
    /// The options as verify.py leaves them (--flow sets --pull, --relief-exits --relief, --virtual-bots
    /// --belt-pull, a meter caps file --meter...).
    pub options: Options,
}

type Params = IndexMap<String, Value>;

fn arr(v: Option<&Value>) -> &[Value] {
    v.and_then(|v| v.as_array()).map_or(&[], |a| a.as_slice())
}

fn entries(v: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    v.and_then(|v| v.as_object()).into_iter().flat_map(|o| o.iter())
}

fn sget<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn num(v: &Value) -> f64 {
    PyNum::of(v).f()
}

fn fnum(v: Option<&Value>, default: f64) -> f64 {
    v.map_or(default, num)
}

fn f(x: f64) -> Value {
    crate::py::float_value(x)
}

/// `{**m.get("demand", {}), **m.get("fluidDemand", {})}`: demand first, a fluid demand of the same name in its place.
pub(crate) fn merged_demand(m: &Value) -> IndexMap<String, Value> {
    let mut out = IndexMap::new();
    for (k, v) in entries(m.get("demand")).chain(entries(m.get("fluidDemand"))) {
        out.insert(k.clone(), v.clone());
    }
    out
}

/// max(cur, new) as Python picks: the new value only when it is greater.
fn vmax(cur: &Value, new: &Value) -> Value {
    if num(new) > num(cur) {
        new.clone()
    } else {
        cur.clone()
    }
}

fn trues<'a, I: IntoIterator<Item = &'a String>>(it: I) -> Value {
    Value::Object(it.into_iter().map(|k| (k.clone(), Value::Bool(true))).collect())
}

/// recipe -> item -> max over the plan's machines of that recipe of the per-machine rate (items only, or items and
/// fluids).
fn max_rates(machines: &[Value], fluids: bool) -> Value {
    let mut rates: IndexMap<String, IndexMap<String, Value>> = IndexMap::new();
    for m in machines {
        let rn = base(sget(m, "recipe")).to_string();
        let ds: Vec<(String, Value)> = if fluids {
            merged_demand(m).into_iter().collect()
        } else {
            entries(m.get("demand")).map(|(k, v)| (k.clone(), v.clone())).collect()
        };
        // (A recipe gets its map at its first demand, as defaultdict(dict) does: none for a machine without.)
        for (item, rate) in ds {
            let r = rates.entry(rn.clone()).or_default();
            let g = hash_base(&item).to_string();
            let cur = r.get(&g).cloned().unwrap_or(f(0.0));
            r.insert(g, vmax(&cur, &rate));
        }
    }
    Value::Object(rates.into_iter().map(|(k, v)| (k, Value::Object(v.into_iter().collect()))).collect())
}

/// recipe -> max over its machines of their planned crafts per second.
fn max_crafts(machines: &[Value]) -> IndexMap<String, Value> {
    let mut crafts: IndexMap<String, Value> = IndexMap::new();
    for m in machines {
        let rn = base(sget(m, "recipe")).to_string();
        let cur = crafts.get(&rn).cloned().unwrap_or(f(0.0));
        let c = m.get("crafts").cloned().unwrap_or(f(0.0));
        crafts.insert(rn, vmax(&cur, &c));
    }
    crafts
}

fn to_obj(m: IndexMap<String, Value>) -> Value {
    Value::Object(m.into_iter().collect())
}

/// os.path.abspath: absolute and without "." and ".." steps.
fn abspath(p: &str) -> String {
    let path = Path::new(p);
    let abs =
        if path.is_absolute() { path.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(path) };
    let mut parts: Vec<String> = vec![];
    for c in abs.components() {
        match c {
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            _ => {}
        }
    }
    format!("/{}", parts.join("/"))
}

/// Python's `float(s)`.
fn py_float(s: &str) -> Result<f64> {
    s.trim().replace('_', "").parse::<f64>().map_err(|_| anyhow!("could not convert string to float: '{s}'"))
}

/// The recipes and their products' names, from a game data file (what tag.py needs to find the makers of targets).
pub fn recipe_products(text: &str) -> Result<tag::Recipes> {
    #[derive(serde::Deserialize)]
    struct Data {
        recipes: IndexMap<String, RecipeEntry>,
    }
    #[derive(serde::Deserialize)]
    struct RecipeEntry {
        #[serde(default)]
        products: Value,
    }
    let d: Data = serde_json::from_str(text).context("the game data's recipes")?;
    Ok(d.recipes
        .into_iter()
        .map(|(k, r)| {
            let names: Vec<String> = match &r.products {
                Value::Array(a) => a.iter().map(|p| sget(p, "name").to_string()).collect(),
                // (Lua writes an empty list as {}; a dict's keys would be iterated, as Python does.)
                Value::Object(o) => o.keys().cloned().collect(),
                _ => vec![],
            };
            (k, names)
        })
        .collect())
}

/// The recipes of the job's data file for tagging: the built-in game data (recipes.json) when the job names none;
/// none when the file is not found. (verify.py looked for `data/recipes.json`, not there then, so a base game
/// job's makers of targets were never tagged as such.)
fn job_recipes(job: Option<&Value>, env: &GameEnv) -> Result<tag::Recipes> {
    let name = job.and_then(|j| j.get("data")).filter(|d| truthy(d)).and_then(|d| d.as_str()).unwrap_or("recipes.json");
    match crate::inputs::data_text(name, &env.repo) {
        Some(text) => recipe_products(&text).with_context(|| name.to_string()),
        None => Ok(IndexMap::new()),
    }
}

/// Builds the params table as verify.py main() does, from the inputs and the options.
pub fn build_params(inputs: &CheckInputs, opts: &Options, env: &GameEnv) -> Result<Prepared> {
    let mut a = opts.clone();
    let mut lines: Vec<String> = vec![];
    let mut say = |s: String| lines.push(s);
    let job = inputs.job.as_ref();
    let ports = inputs.ports.as_ref().filter(|p| truthy(p));
    let plan = inputs.plan.as_ref();
    let machines = plan.map(|p| arr(p.get("machines"))).unwrap_or(&[]);
    let terminals = plan.map(|p| arr(p.get("terminals"))).unwrap_or(&[]);
    let mut bp = inputs.blueprint.clone();
    let targets: BTreeSet<String> = inputs.targets();
    let targets_sorted: Vec<Value> = targets.iter().map(|t| Value::from(t.as_str())).collect();
    let empty = Value::Object(Map::new());
    let research = job.and_then(|j| j.get("research")).unwrap_or(&empty);

    let mut params: Params = IndexMap::new();
    params.insert("warmup_s".into(), a.warmup.to_value());
    params.insert("measure_s".into(), a.measure.to_value());
    params.insert("speed".into(), a.speed.to_value());
    if a.history_s > 0.0 {
        params.insert("history_s".into(), json!(a.history_s));
    }
    params.insert("inserter_capacity".into(), research.get("inserter_capacity").cloned().unwrap_or(json!(0)));
    params.insert(
        "productivity".into(),
        research.get("productivity").filter(|p| truthy(p)).cloned().unwrap_or(Value::Null),
    );
    params.insert("belt_stack_size".into(), job.and_then(|j| j.get("belt_stack_size")).cloned().unwrap_or(json!(1)));
    let outputs = ports.map(|p| arr(p.get("outputs"))).unwrap_or(&[]);
    let port_inputs = ports.map(|p| arr(p.get("inputs"))).unwrap_or(&[]);
    let is_fluid = |o: &Value| o.get("fluid").is_some_and(truthy);
    if !a.uncapped && ports.is_some() {
        // Every item output at its planned rate: the belt backs up, so the block's own users of a by-product take
        // first (Py's moss gets its coarse back; uncapped, the moving belt took 2 of its 15 out of the factory) and a
        // machine with several products runs at its planned rate. Not the overflows (0/s, plan.overflowItems): they
        // take only what is left over.
        // Items the factory also uses (plan.json consumers), and the 0/s overflows, leave only what their users leave:
        // the mod opens their sinks only while the belt into them is backed up, and does not hold them to a rate.
        let used: HashSet<&str> =
            terminals.iter().filter(|t| sget(t, "role") == "CONSUMER").map(|t| sget(t, "item")).collect();
        let overflow: BTreeSet<&str> = outputs
            .iter()
            .filter(|o| {
                let item = sget(o, "item");
                !is_fluid(o) && !targets.contains(item) && (fnum(o.get("rate"), 0.0) <= 1e-12 || used.contains(item))
            })
            .map(|o| hash_base(sget(o, "item")))
            .collect();
        if !overflow.is_empty() {
            params.insert("overflow".into(), overflow.iter().map(|s| Value::from(*s)).collect());
            // Where they are, so their sinks start closed (by item alone, the first ones through would leave).
            params.insert(
                "overflow_at".into(),
                outputs
                    .iter()
                    .filter(|o| !is_fluid(o) && overflow.contains(hash_base(sget(o, "item"))))
                    .map(|o| json!([f(num(&o["x"]) + 0.5), f(num(&o["y"]) + 0.5)]))
                    .collect(),
            );
        }
        // Mixed belts (leftovers, plan.mixed) always leave: their sinks are never held back as overflows, whatever
        // they carry.
        let mixed_at: Vec<Value> = outputs
            .iter()
            .filter(|o| sget(o, "item").starts_with("mixed-"))
            .map(|o| json!([f(num(&o["x"]) + 0.5), f(num(&o["y"]) + 0.5)]))
            .collect();
        if !mixed_at.is_empty() {
            params.insert("mixed_at".into(), Value::Array(mixed_at));
        }
        let mut rates: IndexMap<String, f64> = IndexMap::new();
        for o in outputs {
            let item = hash_base(sget(o, "item"));
            if !is_fluid(o) && fnum(o.get("rate"), 0.0) > 1e-12 && !overflow.contains(item) {
                *rates.entry(item.to_string()).or_insert(0.0) += num(&o["rate"]);
            }
        }
        params.insert("sink_rates".into(), Value::Object(rates.into_iter().map(|(k, v)| (k, f(v))).collect()));
    }
    let raw_inputs = |cap: f64| -> Vec<Value> {
        port_inputs
            .iter()
            .filter(|i| !is_fluid(i) && fnum(i.get("rate"), 0.0) > 0.0)
            .map(|i| {
                let rate = if cap.is_nan() { i["rate"].clone() } else { f(num(&i["rate"]) * cap) };
                json!([f(num(&i["x"]) + 0.5), f(num(&i["y"]) + 0.5), hash_base(sget(i, "item")), rate])
            })
            .collect()
    };
    if let (Some(cap), Some(_)) = (a.input_cap.filter(|c| *c != 0.0), ports) {
        let ip = raw_inputs(cap);
        say(format!("input-cap: {} raw input belts given at most {} times their planned rate", ip.len(), fmt_g(cap)));
        params.insert("input_ports".into(), Value::Array(ip));
    }
    if ports.is_some() {
        // (Each raw input belt's planned rate, for the circuit's share_sources: a raw input is a maker of its item in
        // the plan shares.)
        params.insert("source_rates".into(), Value::Array(raw_inputs(f64::NAN)));
    }
    if a.dump {
        params.insert("dump".into(), json!(true));
    }
    if a.prime_all {
        params.insert("prime_all".into(), json!(true));
    }
    if a.prime_full {
        params.insert("prime_all".into(), json!(true));
        params.insert("prime_full".into(), json!(true));
    }
    if let Some(pl) = a.provider_level {
        params.insert("provider_level".into(), f(pl));
        say(format!(
            "provider-level: a maker's exit to its provider chest closes above {} stacks in the network, where it also feeds a user itself",
            fmt_g(pl)
        ));
    }
    if a.overflow_last {
        params.insert("overflow_last".into(), json!(true));
        say("overflow-last: a machine's exit to an overflow chest works only once it has stood full for a minute"
            .into());
    }
    if a.seed_through {
        params.insert("seed_through".into(), json!(true));
        say("seed-through: loop starters are handed out while measuring too, counted by the hour".into());
    }
    if let Some(w) = a.void_wait {
        params.insert("void_wait".into(), json!(w));
    }
    // Each recipe's planned intake per machine (items), fuel included: what a burner without fuel waits for, and what
    // a warm start puts in its fuel slot.
    if plan.is_some() {
        params.insert("demand_of".into(), max_rates(machines, false));
    }
    if a.flow {
        a.pull = !a.no_pull;
        params.insert("flow".into(), json!(true));
        if plan.is_some() {
            params.insert("flow_rates".into(), max_rates(machines, true));
        }
        say("flow: quotas on what each machine takes, production by demand, overflows keep what users wait for".into());
    }
    if let Some(x) = a.pull_ahead.filter(|x| *x != 0.0) {
        params.insert("pull_ahead".into(), f(x));
    }
    if a.flow || a.pull || a.flow_mod {
        params.insert("pull_stock".into(), a.pull_stock.map_or(json!(1), f));
    }
    if a.cap_slow {
        params.insert("cap_slow".into(), json!(true));
    }
    if a.cap_fill {
        params.insert("cap_fill".into(), json!(true));
    }
    if let Some(x) = a.quota_window.filter(|x| *x != 0.0) {
        params.insert("quota_window".into(), f(x));
    }
    if let Some(x) = a.quota_factor.filter(|x| *x != 0.0) {
        params.insert("quota_factor".into(), f(x));
    }
    if a.pull {
        params.insert("pull".into(), json!(true));
        params.insert("pull_wanted".into(), Value::Array(targets_sorted.clone()));
        say("pull: a machine runs only while a user of one of its products waits for it".into());
    }
    params.insert("targets".into(), Value::Array(targets_sorted.clone()));
    // Robot links (blocks.bot_links): their chests, so flow control treats each item's provider and requester belts
    // as one; the check puts logistic robots into the roboports.
    if let Some(bots) = ports.and_then(|p| p.get("bots")).filter(|b| truthy(b)) {
        params.insert("bots".into(), bots.clone());
        params.insert("robots_per_roboport".into(), json!(a.robots));
    }
    if !a.debug_at.is_empty() {
        params.insert("debug_at".into(), json!(a.debug_at));
    }
    let nz = |x: Option<f64>| x.is_some_and(|v| v != 0.0);
    if nz(a.side_cap)
        || nz(a.rate_cap)
        || nz(a.meter)
        || a.meter_file.as_deref().is_some_and(|s| !s.is_empty())
        || a.relief_main
        || nz(a.duty)
    {
        if let Some(own) = plan {
            meters(&mut a, &mut params, &mut say, own, machines, terminals, &targets)?;
        }
    }
    if let Some(r) = a.robot.clone().filter(|r| !r.is_empty()) {
        params.insert("robot".into(), json!(r));
    }
    if a.requester_demand {
        params.insert("requester_demand".into(), json!(true));
    }
    if a.virtual_pumps {
        params.insert("virtual_pumps".into(), json!(true));
    }
    if a.request_need {
        params.insert("request_need".into(), json!(true));
        say("request-need: requester chests ask only while their machine is short of a craft's worth".into());
    }
    if let Some(x) = a.request_trip.filter(|x| *x != 0.0) {
        params.insert("request_trip".into(), f(x));
        say(format!("request-trip: and at least {} robot trips' worth of their link's flow", fmt_g(x)));
    }
    if let Some(s) = a.vb_share.clone().filter(|s| !s.is_empty()) {
        params.insert("vb_share".into(), json!(s));
        say("vb-share: the smallest planned user of an item is served first".into());
    }
    if a.vb_fluids {
        params.insert("vb_fluids".into(), json!(true));
        say("vb-fluids: fluids move like the items, from makers' outputs to a stock and on to machines in need".into());
    }
    if let Some(n) = a.provider_slots.filter(|n| *n != 0) {
        params.insert("provider_slots".into(), json!(n));
    }
    if a.no_quotas {
        params.insert("no_quotas".into(), json!(true));
    }
    if a.fluid_gates {
        params.insert("fluid_gates".into(), json!(true));
    }
    if let Some(k) = a.overflow_keep {
        params.insert("overflow_keep".into(), f(k));
    }
    if a.relief_exits {
        a.relief = true; // (fluids, and machines with no room for the parts, stay with the script's relief)
    }
    if a.relief {
        params.insert("relief".into(), json!(true));
        say("relief: a product blocking a machine is taken out while another used product of it still leaves".into());
    }
    if a.dead_end {
        params.insert("dead_end".into(), json!(true));
    }
    if a.pull_built {
        params.insert("pull_built".into(), json!(true));
        say("pull-built: demand deciders and enable conditions built in the game".into());
    }
    if a.self_exit_built {
        params.insert("self_exit_built".into(), json!(true));
        say("self-exit-built: an exit carrying an item a machine gives back works only while that machine holds two crafts' worth (wired in the game)".into());
    }
    if a.relief_exits {
        params.insert("relief_exits".into(), json!(true));
        if a.exit_catalyst {
            params.insert("exit_catalyst".into(), json!(true));
        }
        if a.exit_catalyst_all {
            params.insert("exit_catalyst_all".into(), json!(true));
        }
        say("relief-exits: an inserter, a chest and deciders at each machine that needs them, built in the game".into());
    }
    if a.relief_demand {
        params.insert("relief_demand".into(), json!(true));
    }
    if ports.is_some() {
        // (Always: a target's port is never an overflow port, whatever else comes along its belt.)
        params.insert(
            "target_at".into(),
            outputs
                .iter()
                .filter(|o| !is_fluid(o) && targets.contains(hash_base(sget(o, "item"))))
                .map(|o| json!([f(num(&o["x"]) + 0.5), f(num(&o["y"]) + 0.5)]))
                .collect(),
        );
    }
    if a.relief_built {
        params.insert("relief_built".into(), json!(true));
        say("relief-built: deciders, wires and belt gates built in the game; the check gates no overflow port".into());
    }
    if a.relief_gate {
        params.insert("relief_gate".into(), json!(true));
        say("relief-gate: overflow ports of used items open only for a maker blocked by that item and wanted for another".into());
    }
    if a.void_full {
        params.insert("void_full".into(), json!(true));
    }
    if a.virtual_bots {
        params.insert("virtual_bots".into(), json!(true));
        if let Some(x) = a.vb_stock.filter(|x| *x != 0.0) {
            params.insert("vb_stock".into(), f(x));
        }
        a.belt_pull = true;
        say("virtual-bots: items are moved from makers' outputs to machines in need; output inserters stand".into());
    }
    if a.belt_pull {
        params.insert("belt_pull".into(), json!(true));
        say("belt-pull: output inserters work only while a user on their belt is below its stock".into());
        say("void-full: full machines have their surplus deleted (virtual sinks), counted".into());
    }
    if let Some(fs) = a.feed_short.clone().filter(|s| !s.is_empty()) {
        params.insert("feed_short".into(), json!(fs));
        if let Some(items) = a.feed_items.as_deref().filter(|s| !s.is_empty()) {
            let names: Vec<String> = items.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
            params.insert("feed_items".into(), trues(names.iter()));
        }
        if let Some(s) = a.feed_stop {
            params.insert("feed_stop".into(), f(s));
        }
        if plan.is_some() {
            params.insert("feed_rates".into(), max_rates(machines, true));
            params.insert("feed_crafts".into(), to_obj(max_crafts(machines)));
        }
    }
    if let Some(g) = a.governor {
        if plan.is_some() {
            let per = max_crafts(machines);
            params.insert("governor".into(), Value::Object(per.into_iter().filter(|(_, v)| num(v) > 0.0).collect()));
            params.insert("governor_factor".into(), f(g));
            say(format!(
                "governor: a machine ahead of {}x its planned crafts waits while another is short of its ingredients",
                fmt_g(g)
            ));
        }
    }
    // Production loops the planner found (plan.json "seeds"): their machines get a few crafts' worth to start with.
    if let Some(pj) = plan {
        seeds(&a, &mut params, &mut say, pj, machines)?;
    }
    if a.circuit {
        if a.flow_mod || a.pull_built {
            bail!("--circuit runs the factory by flow combinators: leave out --flow-mod and --pull-built");
        }
        let Some(pj) = plan.filter(|_| inputs.out.is_some()) else {
            bail!("--circuit needs a run's out folder (plan.json, ports.json) to tag the blueprint from");
        };
        let recipes = job_recipes(job, env)?;
        let mut bp_obj = tag::decode(&bp)?;
        let (tagged, _ends) = tag::tag(&mut bp_obj, pj, ports.unwrap_or(&empty), &targets, &recipes, a.loop_deep);
        bp = tag::encode(&bp_obj);
        let mut cset: IndexMap<String, Value> = IndexMap::new();
        for kv in a.circuit_set.split(',').filter(|s| !s.is_empty()) {
            let (k, v) =
                kv.split_once('=').ok_or_else(|| anyhow!("not enough values to unpack (expected 2, got 1)"))?;
            let low = v.trim().to_lowercase();
            let val = if low == "true" || low == "false" { json!(low == "true") } else { f(py_float(v)?) };
            cset.insert(k.trim().to_string(), val);
        }
        let shown = if cset.is_empty() { "default settings".to_string() } else { repr_value(&to_obj(cset.clone())) };
        params.insert("circuit".into(), json!({ "settings": to_obj(cset) }));
        say(format!("circuit: {tagged} machines tagged with the plan; flow combinators run them ({shown})"));
    }
    if a.flow_mod {
        if a.flow || a.pull {
            bail!(
                "--flow-mod runs the factory-flow mod instead of the check's own --flow/--pull: pass one or the other"
            );
        }
        let Some(pj) = plan.filter(|_| inputs.out.is_some()) else {
            bail!("--flow-mod needs a run's out folder (plan.json, ports.json) to tag the blueprint from");
        };
        let recipes = job_recipes(job, env)?;
        let mut bp_obj = tag::decode(&bp)?;
        let (tagged, ends) = tag::tag(&mut bp_obj, pj, ports.unwrap_or(&empty), &targets, &recipes, a.loop_deep);
        if let Some(wb) = a.with_built.clone().filter(|s| !s.is_empty()) {
            with_built(&mut bp_obj, &wb, &a, &mut params, &mut say)?;
        }
        bp = tag::encode(&bp_obj);
        params.insert("raise_built".into(), json!(true));
        // The mod's settings as the check's options give them.
        let mut ms: IndexMap<String, Value> = IndexMap::new();
        if let Some(x) = a.pull_ahead.filter(|x| *x != 0.0) {
            ms.insert("factory-flow-pull-ahead".into(), f(x));
        }
        if let Some(x) = a.pull_stock {
            ms.insert("factory-flow-stock".into(), f(x));
        }
        if let Some(x) = a.quota_window.filter(|x| *x != 0.0) {
            ms.insert("factory-flow-quota-window".into(), json!((x / 60.0).floor() as i64));
        }
        if let Some(x) = a.quota_factor.filter(|x| *x != 0.0) {
            ms.insert("factory-flow-quota-factor".into(), f(x));
        }
        if let Some(x) = a.side_cap.filter(|x| *x != 0.0) {
            ms.insert("factory-flow-side-cap".into(), f(x));
        }
        if let Some(x) = a.rate_cap.filter(|x| *x != 0.0) {
            ms.insert("factory-flow-rate-cap".into(), f(x));
        }
        // (The mod's own loop-first and share rules, in place of the check's.)
        let nz0 = |x: Option<f64>| x.filter(|v| *v != 0.0).unwrap_or(0.0);
        ms.insert("factory-flow-loop-first".into(), json!(nz(a.loop_first)));
        ms.insert("factory-flow-loop-strict".into(), json!(a.loop_strict));
        ms.insert("factory-flow-reserve".into(), json!(a.reserve.unwrap_or(0)));
        ms.insert("factory-flow-loop-stock".into(), f(nz0(a.loop_stock)));
        ms.insert("factory-flow-loop-keep".into(), f(nz0(a.loop_keep)));
        ms.insert("factory-flow-loop-keep-time".into(), f(nz0(a.loop_keep_time)));
        ms.insert("factory-flow-loop-share".into(), json!(a.loop_share));
        ms.insert("factory-flow-loop-fluids".into(), json!(a.loop_fluids));
        ms.insert("factory-flow-quota-catalyst".into(), json!(a.quota_catalyst));
        ms.insert("factory-flow-loop-dead-end".into(), json!(a.loop_dead_end));
        ms.insert("factory-flow-loop-short-on".into(), json!(a.loop_short_on));
        ms.insert("factory-flow-loop-short-reach".into(), json!(a.loop_short_reach));
        ms.insert("factory-flow-loop-fluid-strict".into(), json!(a.loop_fluid_strict));
        ms.insert("factory-flow-share-wait-on".into(), json!(a.share_wait_on));
        ms.insert("factory-flow-splitter-priority".into(), json!(a.splitter_priority));
        ms.insert("factory-flow-loop-budget".into(), json!(a.loop_budget));
        ms.insert("factory-flow-shares".into(), json!(nz(a.out_share)));
        ms.insert("factory-flow-slow-machines".into(), json!(a.cap_slow));
        ms.insert("factory-flow-cap-fill".into(), json!(a.cap_fill));
        a.loop_first = None;
        a.out_share = None;
        if a.mod_defaults {
            ms.clear();
        }
        if !ms.is_empty() {
            params.insert("mod_settings".into(), to_obj(ms));
        }
        // (Loop carriers as --flow puts them in: a player fills a new loop by hand.)
        params.insert("bootstrap".into(), json!(true));
        say(format!(
            "flow mod: {tagged} machines and {ends} overflow belts tagged; the factory-flow mod controls them, the check puts in loop carriers as a player would"
        ));
    }
    if let Some(kit) = a.carrier_kit.clone().filter(|s| !s.is_empty()) {
        params.insert("carrier_kit".into(), json!(kit));
        if let Some(k) = a.kit_after {
            params.insert("kit_after_s".into(), f(k));
            say(format!(
                "kit-after: the kit hands in after a machine stood {} s short of a carrier (not 120)",
                fmt_g(k)
            ));
        }
        // (The kit hands in where --flow's or --bootstrap's shortage records show a starved carrier user: without
        // either, as at the built level (L1), it never handed in anything. Py logistic science's water-barrel fillers
        // stood with water and no empty barrels, the mukmoux calves without water barrels, and no barrel came back.)
        if !(a.flow || a.flow_mod) {
            params.insert("bootstrap".into(), json!(true));
        }
        // (No overflow takes a carrier: --void-full, --relief and --relief-exits leave them in the machine.)
        let mut ve: Map<String, Value> = Map::new();
        for c in arr(params.get("seed_carriers")) {
            ve.insert(c.as_str().unwrap_or_default().to_string(), json!(true));
        }
        for (k, v) in entries(params.get("void_except")) {
            ve.insert(k.clone(), v.clone());
        }
        let names: Vec<&str> = ve.keys().map(String::as_str).collect::<BTreeSet<_>>().into_iter().collect();
        let names = if names.is_empty() { "any (the plan names no carriers)".to_string() } else { names.join(", ") };
        say(format!(
            "carrier-kit: empty carriers only, {}; no overflow takes {names}",
            if kit == "warmup" { "during the warm-up" } else { "counted through the run" }
        ));
        params.insert("void_except".into(), Value::Object(ve));
    }
    if let Some(k) = a.belt_hold.filter(|x| *x != 0.0) {
        params.insert("belt_hold".into(), f(k));
        say(format!(
            "belt-hold: an inserter onto a belt works only while that belt holds less than {} crafts' worth of the item (wired in the game)",
            fmt_g(k)
        ));
    }
    if let Some(s) = a.out_share.filter(|x| *x != 0.0) {
        params.insert("out_share".into(), f(s));
        params.insert("out_share_mode".into(), json!(a.out_share_mode));
        say(format!(
            "out-share: a maker's inserters onto several belt networks carry each network's planned share (within {} times), mode {}",
            fmt_g(s),
            a.out_share_mode
        ));
    }
    // (--reserve-built without --loop-first: the membership only; without --flow loop-first holds nothing back.)
    let mut window: Option<Value> = a.loop_first.filter(|x| *x != 0.0).map(f);
    let reserve_built = a.reserve_built.filter(|x| *x != 0);
    if reserve_built.is_some() && window.is_none() {
        window = Some(json!(1800));
    }
    if reserve_built.is_some() && a.reserve.is_none_or(|r| r == 0) {
        a.reserve = Some(4);
    }
    if let Some(window) = window {
        if plan.is_none() {
            bail!("--loop-first needs the run's plan");
        }
        loop_first(&a, &mut params, &mut say, window, machines, port_inputs, &targets);
    }
    if a.flow && plan.is_some() {
        disposal(&mut params, &mut say, machines, &targets);
    }
    if a.real_voids {
        params.insert("real_voids".into(), json!(true));
        say("real-voids: fluid ports end in an overflow valve and Py's exhaust pipe or sinkhole".into());
    }
    if let Some(h) = a.seed_budget.filter(|x| *x != 0.0) {
        params.insert("seed_budget".into(), f(h));
        say(format!("seed-budget: each machine is handed at most {} hours of its planned use of a starter", fmt_g(h)));
    }
    let seed_kit = a.seed_kit.filter(|x| *x != 0.0);
    if let Some(n) = seed_kit {
        params.insert("seed_kit".into(), f(n));
        params.insert("seed_stop".into(), a.seed_stop.map_or(json!(30), f));
        say(format!("seed-kit: starters once, {} crafts' worth at each machine that takes one", fmt_g(n)));
    }
    if let Some(p) = a.export_built.as_deref().filter(|s| !s.is_empty()) {
        params.insert("export_built".into(), json!(abspath(p)));
    }
    if a.export_model.as_deref().is_some_and(|s| !s.is_empty()) || a.export_only {
        let p = match a.export_model.as_deref().filter(|s| !s.is_empty()) {
            Some(p) => p.to_string(),
            None => match &inputs.out {
                Some(o) => o.join("flow_sim_model.json").display().to_string(),
                None => "./flow_sim_model.json".into(),
            },
        };
        params.insert("export_model".into(), json!(abspath(&p)));
    }
    if let (Some(s), None) = (a.seed_stop, seed_kit) {
        params.insert("seed_stop".into(), f(s));
        say(format!("seed-stop: loop starters only in the first {} game seconds", fmt_g(s)));
    }
    if a.bootstrap {
        params.insert("bootstrap".into(), json!(true));
        say("bootstrap: starved loops get their carriers from the check, as from a player".into());
    }
    let params: Map<String, Value> = params.into_iter().filter(|(_, v)| !v.is_null()).collect();
    Ok(Prepared { params: Value::Object(params), blueprint: bp, lines, options: a })
}

/// The block of --side-cap, --rate-cap, --meter, --meter-file, --relief-main and --duty (all read the plan).
#[allow(clippy::too_many_arguments)]
fn meters(
    a: &mut Options,
    params: &mut Params,
    say: &mut impl FnMut(String),
    own: &Value,
    machines: &[Value],
    terminals: &[Value],
    targets: &BTreeSet<String>,
) -> Result<()> {
    let mut purpose: IndexMap<String, BTreeSet<String>> = IndexMap::new();
    let mut crafts = max_crafts(machines);
    for m in machines {
        let rn = base(sget(m, "recipe")).to_string();
        let used: BTreeSet<String> = entries(m.get("products"))
            .map(|(k, _)| k)
            .filter(|k| !k.ends_with("#byproduct"))
            .map(|k| hash_base(k).to_string())
            .collect();
        let main = hash_base(sget(m, "product")).to_string();
        let p = purpose.entry(rn).or_default();
        if used.contains(&main) {
            p.insert(main);
        } else {
            p.extend(used);
        }
    }
    let nz = |x: Option<f64>| x.filter(|v| *v != 0.0);
    if let Some(s) = nz(a.side_cap) {
        params.insert("side_cap".into(), f(s));
        say(format!("side-cap: a machine wanted only for a side product runs at most {} times its plan", repr_f64(s)));
    }
    if let Some(r) = nz(a.rate_cap) {
        params.insert("rate_cap".into(), f(r));
        say(format!("rate-cap: no machine runs faster than {} times its plan", repr_f64(r)));
    }
    // (A plan the planner solved with a margin, plan.json "margin", carries its own meter rates and carriers:
    // --meter 1 --meter-start then needs no rate file.)
    let meter_file = a.meter_file.clone().filter(|s| !s.is_empty());
    let caps: Option<Value> = if let (Some(m), None) = (nz(a.meter), &meter_file) {
        if a.meter_start || nz(a.vb_buffer).is_some() || own.get("rings").is_some_and(truthy) {
            a.meter = Some(1.0);
            Some(json!({"ratio": vec![f(m); machines.len()], "exempt": own.get("rings").cloned().unwrap_or(json!([]))}))
        } else {
            None
        }
    } else if let Some(file) = &meter_file {
        let text = std::fs::read_to_string(file).with_context(|| file.clone())?;
        Some(serde_json::from_str(&text).with_context(|| file.clone())?)
    } else {
        None
    };
    if let Some(caps) = caps {
        let ratio: Vec<f64> = arr(caps.get("ratio")).iter().map(num).collect();
        crafts = IndexMap::new();
        for (m, r) in machines.iter().zip(&ratio) {
            let rn = base(sget(m, "recipe")).to_string();
            let cur = crafts.get(&rn).cloned().unwrap_or(f(0.0));
            // max(cur, crafts * ratio, 1e-9): the first of the largest.
            let c = f(fnum(m.get("crafts"), 0.0) * r);
            let best = vmax(&vmax(&cur, &c), &f(1e-9));
            crafts.insert(rn, best);
        }
        if nz(a.meter).is_none() {
            a.meter = Some(1.0);
        }
        let mut ve: Map<String, Value> = Map::new();
        for i in arr(caps.get("exempt")) {
            ve.insert(hash_base(i.as_str().unwrap_or_default()).to_string(), json!(true));
        }
        let n_except = ve.len();
        params.insert("void_except".into(), Value::Object(ve));
        // A start-up allowance per recipe: the crafts that give every user of its products one craft's worth.
        let mut per_out: IndexMap<usize, IndexMap<String, f64>> = IndexMap::new();
        let mut per_in: IndexMap<usize, IndexMap<String, f64>> = IndexMap::new();
        for t in terminals {
            let Some(mi) = t.get("machine").and_then(|m| m.as_u64()).map(|m| m as usize) else { continue };
            let pc = fnum(machines.get(mi).and_then(|m| m.get("crafts")), 0.0);
            if pc > 0.0 {
                let d = match sget(t, "role") {
                    "PRODUCER" => &mut per_out,
                    "CONSUMER" => &mut per_in,
                    _ => continue,
                };
                let e = d.entry(mi).or_default().entry(sget(t, "item").to_string()).or_insert(0.0);
                *e += num(&t["rate"]) / pc;
            }
        }
        // (One craft's worth for each user machine, added up: on a belt the first users stock up before the last sees
        // anything.)
        // (--meter-start-depth D: the users' own allowances count too, D levels down. A user that starts with crafts in
        // hand takes that much more from its makers at the start, and a fluid user fills a tank of two crafts besides:
        // Py chemical science's fusion reactor took 66,000 of the first 69,000 pressured water where its plan share
        // was 57,000, the heat exchanger behind it stood at a fifth of its rate for ten hours, and the steam chain
        // behind that paced the science packs.)
        let base_of = |mi: usize| base(sget(&machines[mi], "recipe")).to_string();
        let depth = a.meter_start_depth;
        let factor = a.meter_start_factor;
        let mut start: IndexMap<String, f64> = IndexMap::new();
        for _ in 0..depth.max(1) {
            let mut biggest: IndexMap<String, f64> = IndexMap::new();
            for (&mi, ins) in &per_in {
                if ratio.get(mi).copied().unwrap_or(0.0) > 0.0 {
                    let own_start = if depth > 1 { start.get(&base_of(mi)).copied().unwrap_or(0.0) } else { 0.0 };
                    for (item, amount) in ins {
                        *biggest.entry(item.clone()).or_insert(0.0) += amount * (factor + own_start);
                    }
                }
            }
            let mut nxt: IndexMap<String, f64> = IndexMap::new();
            for (&mi, outs) in &per_out {
                let rn = base_of(mi);
                let mut need = factor;
                for (item, p) in outs {
                    let b = biggest.get(item).copied().unwrap_or(0.0);
                    if *p > 0.0 && b > 0.0 {
                        need = py_max(need, b / p);
                    }
                }
                let cur = nxt.get(&rn).copied().unwrap_or(0.0);
                nxt.insert(rn, py_max(cur, (py_min(need, a.meter_start_max) + 0.999).trunc()));
            }
            start = nxt;
        }
        if let Some(buf) = nz(a.vb_buffer) {
            // A stock of every item in the network's storage: that many seconds of its use at the metered rates (never
            // less than four crafts of its biggest user).
            let mut use_: IndexMap<String, f64> = IndexMap::new();
            let mut single: IndexMap<String, f64> = IndexMap::new();
            for (&mi, ins) in &per_in {
                for (item, amount) in ins {
                    let g = hash_base(item).to_string();
                    let pc = fnum(machines[mi].get("crafts"), 0.0);
                    *use_.entry(g.clone()).or_insert(0.0) += amount * pc * ratio.get(mi).copied().unwrap_or(f64::NAN);
                    let s = single.entry(g).or_insert(0.0);
                    *s = py_max(*s, *amount);
                }
            }
            let caps: Map<String, Value> =
                use_.iter().map(|(g, u)| (g.clone(), f(py_max(u * buf, 4.0 * single[g])))).collect();
            say(format!(
                "vb-buffer: the storage holds up to {} s of each item's use ({} items)",
                crate::py::fixed(buf, 0),
                caps.len()
            ));
            params.insert("vb_caps".into(), Value::Object(caps));
        }
        if a.meter_start {
            // (verify.py's max() failed on a plan without users to start: none is 0 here.)
            let most = start.values().copied().reduce(py_max).unwrap_or(0.0);
            params.insert("meter_start".into(), Value::Object(start.iter().map(|(k, v)| (k.clone(), f(*v))).collect()));
            say(format!(
                "meter-start: each meter starts with its users' first batch in hand (up to {} crafts)",
                crate::py::fixed(most, 0)
            ));
        }
        say(format!(
            "meters at {}; {n_except} carriers kept out of the virtual sinks",
            match &meter_file {
                None => "the plan's own rates".to_string(),
                Some(file) => format!("rates with a margin from {file}"),
            }
        ));
    }
    if let Some(m) = nz(a.meter) {
        params.insert("meter".into(), f(m));
        if let Some(fill) = a.meter_fill.as_deref().filter(|s| !s.is_empty()) {
            let parts: Vec<f64> = fill.split(':').map(py_float).collect::<Result<_>>()?;
            let [k, h] = parts[..] else { bail!("--meter-fill takes K:H") };
            params.insert("meter_fill".into(), json!([f(k), f(h)]));
            say(format!("meter-fill: meters run {} times faster for the first {} game hours", fmt_g(k), fmt_g(h)));
        }
        if let Some(b) = nz(a.meter_bucket) {
            params.insert("meter_bucket".into(), f(b));
            say(format!(
                "meter-bucket: a waiting machine saves up to {} s of its planned rate",
                crate::py::fixed(b, 0)
            ));
        }
        say(format!("meter: every machine held to {} times its planned rate", repr_f64(m)));
    }
    let purpose_value = |p: &IndexMap<String, BTreeSet<String>>| -> Value {
        Value::Object(p.iter().map(|(r, ps)| (r.clone(), trues(ps.iter()))).collect())
    };
    if nz(a.side_cap).is_some() || nz(a.rate_cap).is_some() || a.relief_main {
        params.insert("purpose".into(), purpose_value(&purpose));
    }
    if a.relief_main {
        // What each recipe is planned for: its products the plan uses up (a planned surplus of at most a twentieth of
        // what is made of the item), or failing that the one with the least surplus. The plan's own "main product"
        // will not do: a slaughterhouse's is bones, and its brains are what the pack needs.
        let mut made: HashMap<String, f64> = HashMap::new();
        for m in machines {
            for (k, v) in entries(m.get("products")) {
                *made.entry(k.clone()).or_insert(0.0) += num(v);
            }
        }
        let surplus = own.get("outputs");
        let cons: HashSet<&str> =
            terminals.iter().filter(|t| sget(t, "role") == "CONSUMER").map(|t| sget(t, "item")).collect();
        let mut tight: IndexMap<String, BTreeSet<String>> = IndexMap::new();
        for m in machines {
            let rn = base(sget(m, "recipe")).to_string();
            let mut fr: IndexMap<String, f64> = IndexMap::new();
            for (k, _) in entries(m.get("products")) {
                let b = hash_base(k).to_string();
                if targets.contains(&b) {
                    fr.insert(b, 0.0);
                } else if cons.contains(k.as_str()) || cons.contains(b.as_str()) {
                    let mk = made.get(k).copied().unwrap_or(0.0);
                    let x = if mk > 0.0 { fnum(surplus.and_then(|s| s.get(k)), 0.0) / mk } else { 0.0 };
                    let cur = fr.get(&b).copied().unwrap_or(9.0);
                    fr.insert(b, py_min(cur, x));
                }
            }
            if !fr.is_empty() {
                let mut keep: BTreeSet<String> =
                    fr.iter().filter(|(_, v)| **v <= 0.05).map(|(k, _)| k.clone()).collect();
                if keep.is_empty() {
                    // min(fr, key=fr.get): the first of the least.
                    let mut best: Option<(&String, f64)> = None;
                    for (k, v) in &fr {
                        if best.is_none_or(|(_, b)| *v < b) {
                            best = Some((k, *v));
                        }
                    }
                    keep.insert(best.expect("not empty").0.clone());
                }
                tight.entry(rn).or_default().extend(keep);
            }
        }
        params.insert("purpose".into(), purpose_value(&tight));
        params.insert("relief_main".into(), json!(true));
        say(format!(
            "relief-main: {} products of {} recipes count as what their machines are wanted for",
            tight.values().map(|v| v.len()).sum::<usize>(),
            tight.len()
        ));
    }
    params.insert("plan_crafts".into(), to_obj(crafts));
    if let Some(d) = nz(a.duty) {
        params.insert("duty".into(), f(d));
        say(format!(
            "duty: every machine works the share of a clock's period that gives {} times its planned rate",
            repr_f64(d)
        ));
    }
    Ok(())
}

/// |a - b| within a millionth (plan rates that are one for one).
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * py_max(a, b) + 1e-12
}

/// Items reached from [item] by one-for-one steps (a machine taking x at the rate it makes y).
pub(crate) fn reach(machines: &[Value], item: &str) -> HashSet<String> {
    let mut seen: HashSet<String> = HashSet::from([item.to_string()]);
    let mut todo = vec![item.to_string()];
    while let Some(x) = todo.pop() {
        for m in machines {
            let rx = m.get("demand").and_then(|d| d.get(&x)).or_else(|| m.get("fluidDemand").and_then(|d| d.get(&x)));
            let Some(rx) = rx.filter(|v| !v.is_null()) else { continue };
            for (y, ry) in entries(m.get("products")) {
                if !seen.contains(y) && same(num(rx), num(ry)) {
                    seen.insert(y.clone());
                    todo.push(y.clone());
                }
            }
        }
    }
    seen
}

/// Every item of the rings of [carriers]: items reached from a carrier that lead back round to it.
pub(crate) fn ring_items(machines: &[Value], carriers: &[String]) -> BTreeSet<String> {
    let mut memo: HashMap<String, HashSet<String>> = HashMap::new();
    let mut reach_of =
        |x: &str| -> HashSet<String> { memo.entry(x.to_string()).or_insert_with(|| reach(machines, x)).clone() };
    let mut out = BTreeSet::new();
    for c in carriers {
        for y in reach_of(c) {
            if reach_of(&y).contains(c) {
                out.insert(y);
            }
        }
    }
    out
}

fn seeds(a: &Options, params: &mut Params, say: &mut impl FnMut(String), pj: &Value, machines: &[Value]) -> Result<()> {
    let mut raw: Vec<String> =
        arr(pj.get("seeds")).iter().map(|s| s.as_str().unwrap_or_default().to_string()).collect();
    // (--seed-add: more starters than the planner chose, e.g. a ring's fluids as name#temperature. Chemical science's
    // hot-air ring got hot bricks only, and its stone-brick belt locked full before any outlet gas came.)
    if let Some(add) = a.seed_add.as_deref().filter(|s| !s.is_empty()) {
        raw.extend(add.split(',').filter(|x| !x.is_empty()).map(str::to_string));
    }
    let seeds: BTreeSet<&str> = raw.iter().map(|s| hash_base(s)).collect();
    if seeds.is_empty() {
        return Ok(());
    }
    params.insert("seeds".into(), seeds.iter().map(|s| Value::from(*s)).collect());
    // Fluids seeded at a temperature (name#t: Py's outlet gas ring at 1000) are poured in at that temperature.
    let mut temps: IndexMap<String, Vec<Value>> = IndexMap::new();
    for s in &raw {
        let (name, t) = s.split_once('#').unwrap_or((s.as_str(), ""));
        let digits = t.replacen('.', "", 1);
        if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
            temps.entry(name.to_string()).or_default().push(f(py_float(t)?));
        }
    }
    if !temps.is_empty() {
        params
            .insert("seed_temps".into(), Value::Object(temps.into_iter().map(|(k, v)| (k, Value::Array(v))).collect()));
    }
    let carrier_names: Vec<String> = match pj.get("seedCarriers") {
        Some(c) => arr(Some(c)).iter().map(|s| s.as_str().unwrap_or_default().to_string()).collect(),
        None => {
            // An older plan: a seed that comes back round to itself through one-for-one steps (plan.loopCarriers).
            raw.iter().filter(|x| one_for_one(machines, x)).cloned().collect()
        }
    };
    // And every item on their rings (one-for-one steps from them): Py's heat bricks are seeded as the warm ones, and
    // the stone bricks the same ring passes on got a warm start's two crafts' worth on top (Py science 2: 74 bricks in
    // a two-machine ring, both outputs full, each machine waiting for the other).
    // (Only items that lead back round to it: rates that merely happen to match took in brains and cages.)
    let ring = ring_items(machines, &carrier_names);
    let carriers: BTreeSet<&str> = ring.iter().map(|s| hash_base(s)).collect();
    // Each recipe's planned use of each seed per machine: top-ups keep within it (with room to start up).
    // (Every ingredient: catalysts are topped up too, within the same cap.)
    let seed_rates = max_rates(machines, true);
    if truthy(&seed_rates) {
        params.insert("seed_rates".into(), seed_rates);
    }
    if !carriers.is_empty() {
        params.insert("seed_carriers".into(), carriers.iter().map(|s| Value::from(*s)).collect());
    }
    say(format!("seeding production loops with {}", raw.join(", ")));
    Ok(())
}

/// An older plan's loop carriers: does [item] come back round to itself through one-for-one steps?
fn one_for_one(machines: &[Value], item: &str) -> bool {
    let mut seen: HashSet<String> = HashSet::from([item.to_string()]);
    let mut todo = vec![item.to_string()];
    while let Some(x) = todo.pop() {
        for m in machines {
            let rx = m.get("demand").and_then(|d| d.get(&x)).or_else(|| m.get("fluidDemand").and_then(|d| d.get(&x)));
            let Some(rx) = rx.filter(|v| !v.is_null()) else { continue };
            for (y, ry) in entries(m.get("products")) {
                if *y != x && same(num(rx), num(ry)) {
                    if y == item {
                        return true;
                    }
                    if !seen.contains(y) {
                        seen.insert(y.clone());
                        todo.push(y.clone());
                    }
                }
            }
        }
    }
    false
}

/// --with-built: the player's blueprint. The overflow exits and fluid voids an earlier run built from real parts,
/// merged in (tag.py --built does the same for the blueprint itself). The test copy's infinity pipes where a real void
/// now stands go; the check only empties the exits' chests, as a player would.
fn with_built(
    bp_obj: &mut Value,
    file: &str,
    a: &Options,
    params: &mut Params,
    say: &mut impl FnMut(String),
) -> Result<()> {
    // (verify.py merged the built copy first and refused the options after.)
    if a.relief_exits || a.real_voids {
        bail!("--with-built brings the exits and voids with the blueprint: leave out --relief-exits and --real-voids");
    }
    let ents = arr(bp_obj["blueprint"].get("entities"));
    let mut pipes: BTreeSet<String> = ents
        .iter()
        .map(|e| sget(e, "name"))
        .filter(|n| n.contains("pipe") && !n.contains("infinity"))
        .map(str::to_string)
        .collect();
    pipes.insert("pipe".into());
    let built_text = std::fs::read_to_string(file).with_context(|| file.to_string())?;
    let added = tag::merge_built(bp_obj, &tag::decode(&built_text)?, &pipes)?;
    let key = |e: &Value| -> (u64, u64) {
        let p = &e["position"];
        let r = |v: &Value| (crate::py::round_py(num(v), 2) + 0.0).to_bits();
        (r(&p["x"]), r(&p["y"]))
    };
    let ents = arr(bp_obj["blueprint"].get("entities"));
    let new_at: HashSet<(u64, u64)> = ents.iter().filter(|e| sget(e, "name") != "infinity-pipe").map(key).collect();
    let gone: Vec<&Value> =
        ents.iter().filter(|e| sget(e, "name") == "infinity-pipe" && new_at.contains(&key(e))).collect();
    let n_gone = gone.len();
    let dead: HashSet<i64> = gone.iter().filter_map(|e| e.get("entity_number").and_then(|n| n.as_i64())).collect();
    let kept: Vec<Value> = ents
        .iter()
        .filter(|e| !e.get("entity_number").and_then(|n| n.as_i64()).is_some_and(|n| dead.contains(&n)))
        .cloned()
        .collect();
    let wires: Vec<Value> = arr(bp_obj["blueprint"].get("wires"))
        .iter()
        .filter(|w| {
            let at = |i: usize| w.get(i).and_then(|n| n.as_i64());
            !at(0).is_some_and(|n| dead.contains(&n)) && !at(2).is_some_and(|n| dead.contains(&n))
        })
        .cloned()
        .collect();
    bp_obj["blueprint"]["entities"] = Value::Array(kept);
    bp_obj["blueprint"]["wires"] = Value::Array(wires);
    params.insert("bp_exits".into(), json!(true));
    params.insert("relief".into(), json!(true));
    let mut sorted: Vec<(&String, &i64)> = added.iter().collect();
    sorted.sort();
    say(format!(
        "with-built: {} from {file}; {n_gone} of the test copy's infinity pipes replaced by real voids",
        sorted.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", ")
    ));
    Ok(())
}

/// A recipe's items in and out (base names).
struct Rec {
    ins: BTreeSet<String>,
    outs: BTreeSet<String>,
}

/// The recipe graph of the plan: recipes (in plan order) with their items in (items only) and out, and the makers of
/// each item.
fn recipe_graph(machines: &[Value]) -> (IndexMap<String, Rec>, IndexMap<String, IndexSet<String>>) {
    let mut recs: IndexMap<String, Rec> = IndexMap::new();
    for m in machines {
        let r = recs
            .entry(base(sget(m, "recipe")).to_string())
            .or_insert_with(|| Rec { ins: BTreeSet::new(), outs: BTreeSet::new() });
        r.ins.extend(entries(m.get("demand")).map(|(k, _)| base(k).to_string()));
        r.outs.extend(entries(m.get("products")).map(|(k, _)| base(k).to_string()));
    }
    let mut makers: IndexMap<String, IndexSet<String>> = IndexMap::new();
    for (n, r) in &recs {
        for o in &r.outs {
            makers.entry(o.clone()).or_default().insert(n.clone());
        }
    }
    (recs, makers)
}

/// A user's way back to a maker of the item, in recipes: 0 when it makes the item itself (a catalyst's farm), 1 when
/// what it makes goes straight into a maker, and so on; None when nothing it makes ever comes back. (A breadth-first
/// search: the first maker found is at the fewest steps, whatever order the neighbours come in.)
pub(crate) fn back(adj: &HashMap<String, BTreeSet<String>>, mks: &IndexSet<String>, start: &str) -> Option<i64> {
    if mks.contains(start) {
        return Some(0);
    }
    let mut seen: HashSet<&str> = HashSet::from([start]);
    let mut todo: VecDeque<(&str, i64)> = VecDeque::from([(start, 0)]);
    while let Some((v, d)) = todo.pop_front() {
        for w in adj.get(v).into_iter().flatten() {
            if mks.contains(w) {
                return Some(d + 1);
            }
            if seen.insert(w.as_str()) {
                todo.push_back((w.as_str(), d + 1));
            }
        }
    }
    None
}

/// Adds the edges maker -> user for the fluids each recipe takes.
fn fluid_edges(
    adj: &mut HashMap<String, BTreeSet<String>>,
    fin: &IndexMap<String, BTreeSet<String>>,
    makers: &IndexMap<String, IndexSet<String>>,
) {
    for (n, fs) in fin {
        for fl in fs {
            for mk in makers.get(fl).into_iter().flatten() {
                adj.entry(mk.clone()).or_default().insert(n.clone());
            }
        }
    }
}

fn fluid_inputs(machines: &[Value]) -> IndexMap<String, BTreeSet<String>> {
    let mut fin: IndexMap<String, BTreeSet<String>> = IndexMap::new();
    for m in machines {
        fin.entry(base(sget(m, "recipe")).to_string())
            .or_default()
            .extend(entries(m.get("fluidDemand")).map(|(k, _)| base(k).to_string()));
    }
    fin
}

#[allow(clippy::too_many_arguments)]
fn loop_first(
    a: &Options,
    params: &mut Params,
    say: &mut impl FnMut(String),
    window: Value,
    machines: &[Value],
    port_inputs: &[Value],
    targets: &BTreeSet<String>,
) {
    let mut use_: HashMap<String, IndexMap<String, f64>> = HashMap::new();
    for m in machines {
        for (k, v) in entries(m.get("demand")) {
            *use_.entry(base(k).to_string()).or_default().entry(base(sget(m, "recipe")).to_string()).or_insert(0.0) +=
                num(v);
        }
    }
    let (recs, makers) = recipe_graph(machines);
    let mut adj: HashMap<String, BTreeSet<String>> = recs.keys().map(|n| (n.clone(), BTreeSet::new())).collect();
    for (n, r) in &recs {
        for i in &r.ins {
            for mk in makers.get(i).into_iter().flatten() {
                adj.get_mut(mk).expect("a recipe").insert(n.clone());
            }
        }
    }
    // Py logistic science is one loop of 53 recipes by way of ash, biomass and barrels, so "in the loop" says nothing:
    // the users within three steps are the item's own loop, the rest take what that leaves.
    let mut inside: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let mut outside: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (item, mks) in &makers {
        let ds: Vec<(&String, Option<i64>)> =
            recs.iter().filter(|(_, r)| r.ins.contains(item)).map(|(n, _)| (n, back(&adj, mks, n))).collect();
        // (--loop-tight: inside only at the fewest steps back. Chemical science's fish go into egg breeding (one step
        // back to the fish breeder) and into rendering for lard (two, by way of meat and fish food); within three steps
        // both counted as the loop, the renderer took the fish at 102% of plan, the egg breeder stood without fish,
        // and fish, eggs and the filtration media behind them all stopped by hour 4.)
        let near = ds.iter().filter_map(|(_, d)| d.filter(|d| *d <= 3)).min();
        // (--loop-deep D: an item none of whose users is within three steps, but one is within D, has as its loop the
        // users at the nearest distance. Logistic science's mukmoux loop goes bones, bonemeal, sap trees, saps,
        // mukmoux food, calves, mukmoux, caged mukmoux, the renderer and bones again: the bonemeal maker is four steps
        // back, the food makers six, so none of it was a loop item, no reserve stood past its users, and by hour 3.5
        // the 250 saps, 148 bones and 46 mukmoux that had passed them while they stood full lay in dead-end stretches
        // before outside users that were switched off, and the loop stood. The users at the nearest distance only:
        // with a step more, bones' loop took in the cottongut food and fungal substrate at the belt's dead end, its
        // last user stood at the end, and no gate went past the bonemeal maker.)
        // (Only where those users take at least half of what the plan uses of the item, and no maker of a target is
        // among the others: at eight steps coke, sand, lime and iron ore came to be loop items of one small user each,
        // and the logistic pack itself an outside user of its batteries.)
        let mut deep: Option<i64> = None;
        if let (None, Some(ld)) = (near, a.loop_deep.filter(|d| *d != 0)) {
            deep = ds.iter().filter_map(|(_, d)| d.filter(|d| *d <= ld)).min();
            if let Some(dd) = deep {
                let ins_: Vec<&String> =
                    ds.iter().filter(|(_, d)| d.is_some_and(|d| d <= dd)).map(|(n, _)| *n).collect();
                let u = use_.get(item);
                let tot = fsum(u.into_iter().flat_map(|u| u.values().copied()));
                let tot = if tot == 0.0 { 1.0 } else { tot };
                let part = fsum(ins_.iter().map(|n| u.and_then(|u| u.get(*n)).copied().unwrap_or(0.0)));
                let target_out = ds
                    .iter()
                    .filter(|(n, _)| !ins_.contains(n))
                    .any(|(n, _)| recs[*n].outs.iter().any(|o| targets.contains(o)));
                if part / tot < 0.5 || target_out {
                    deep = None;
                }
            }
        }
        for (n, d) in &ds {
            let ok = match deep {
                Some(dd) => d.is_some_and(|d| d <= dd),
                None => d.is_some_and(|d| d <= 3 && !(a.loop_tight && Some(d) > near)),
            };
            let side = if ok { &mut inside } else { &mut outside };
            side.entry(item.clone()).or_default().insert((*n).clone(), json!(true));
        }
    }
    // (--loop-fluids: fluid loops too, found over the graph with fluid inputs counted as well; items keep the
    // classification above. The margin layout's syngas goes round by way of refined syngas and oleochemicals, and the
    // plastic maker and four other users outside took it from the shared pipes until the loop stood.)
    let mut fluid_loops: Vec<String> = vec![];
    let fin = fluid_inputs(machines);
    if a.loop_fluids {
        fluid_edges(&mut adj, &fin, &makers);
        // (Not a fluid that an input pipe brings: it does not run out.)
        let raw_f: HashSet<&str> = port_inputs
            .iter()
            .filter(|i| i.get("fluid").is_some_and(truthy))
            .map(|i| hash_base(sget(i, "item")))
            .collect();
        let all_f: BTreeSet<&String> = fin.values().flatten().collect();
        for fl in all_f {
            let Some(mks) = makers.get(fl).filter(|m| !m.is_empty()) else { continue };
            if raw_f.contains(fl.as_str()) {
                continue;
            }
            let (mut ins_, mut outs_) = (Map::new(), Map::new());
            for (n, fs) in &fin {
                if fs.contains(fl) {
                    let d = back(&adj, mks, n);
                    let side = if d.is_some_and(|d| d <= 3) { &mut ins_ } else { &mut outs_ };
                    side.insert(n.clone(), json!(true));
                }
            }
            if !ins_.is_empty() && !outs_.is_empty() {
                inside.insert(fl.clone(), ins_);
                outside.insert(fl.clone(), outs_);
                fluid_loops.push(fl.clone());
            }
        }
    }
    let both: Vec<&String> = inside.keys().filter(|i| outside.contains_key(*i)).collect();
    let pick = |m: &BTreeMap<String, Map<String, Value>>| -> Value {
        Value::Object(both.iter().map(|i| ((*i).clone(), Value::Object(m[*i].clone()))).collect())
    };
    let mut lf: Map<String, Value> = Map::new();
    lf.insert("window".into(), window);
    lf.insert("inside".into(), pick(&inside));
    lf.insert("outside".into(), pick(&outside));
    params.insert("loop_first".into(), Value::Object(lf));
    // (--loop-budget: every item or fluid some user's output comes back to: its core users are those at the fewest
    // recipe steps back to a maker, every other user is outside and takes only from a stock that is not falling; see
    // control.lua. Fluids count whether or not --loop-fluids is on; raw inputs never.)
    if a.loop_budget {
        if !a.loop_fluids {
            fluid_edges(&mut adj, &fin, &makers);
        }
        let raw: HashSet<&str> = port_inputs.iter().map(|i| base(sget(i, "item"))).collect();
        let fluids_all: HashSet<&String> = fin.values().flatten().collect();
        let (mut b_in, mut b_out, mut b_fl) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
        for (item, mks) in &makers {
            if raw.contains(item.as_str()) {
                continue;
            }
            let users: BTreeSet<&String> = recs
                .iter()
                .filter(|(_, r)| r.ins.contains(item))
                .map(|(n, _)| n)
                .chain(fin.iter().filter(|(_, fs)| fs.contains(item)).map(|(n, _)| n))
                .collect();
            let ds: Vec<(&String, Option<i64>)> = users.iter().map(|n| (*n, back(&adj, mks, n))).collect();
            let Some(near) = ds.iter().filter_map(|(_, d)| d.filter(|d| *d <= 3)).min() else { continue };
            let ins_: Vec<&String> = ds.iter().filter(|(_, d)| *d == Some(near)).map(|(n, _)| *n).collect();
            let outs_: Vec<&String> = ds.iter().filter(|(n, _)| !ins_.contains(n)).map(|(n, _)| *n).collect();
            if !outs_.is_empty() {
                b_in.insert(item.clone(), trues(ins_));
                b_out.insert(item.clone(), trues(outs_));
                if fluids_all.contains(item) {
                    b_fl.insert(item.clone());
                }
            }
        }
        let n_out: usize = b_out.values().map(|v: &Value| v.as_object().map_or(0, |o| o.len())).sum();
        say(format!(
            "loop-budget: {} loop items ({} fluids), {n_out} outside users held to a stock that is not falling",
            b_out.len(),
            b_fl.len()
        ));
        params.insert(
            "loop_budget".into(),
            json!({"inside": Value::Object(b_in.into_iter().collect()), "outside": Value::Object(b_out.into_iter().collect()),
                   "fluid": trues(b_fl.iter())}),
        );
    }
    let lf = params.get_mut("loop_first").and_then(|v| v.as_object_mut()).expect("loop_first");
    if !fluid_loops.is_empty() {
        lf.insert("fluids".into(), json!(true));
        let mut fl = fluid_loops.clone();
        fl.sort();
        say(format!(
            "loop-fluids: {} fluids of production loops go to the loop's own users first ({})",
            fluid_loops.len(),
            fl.join(", ")
        ));
    }
    if a.loop_strict {
        lf.insert("strict".into(), json!(true));
    }
    if a.loop_quota {
        lf.insert("quota".into(), json!(true));
    }
    if let Some(x) = a.loop_stock.filter(|x| *x != 0.0) {
        lf.insert("stock".into(), f(x));
    }
    if let Some(x) = a.loop_keep.filter(|x| *x != 0.0) {
        lf.insert("keep".into(), f(x));
    }
    if let Some(x) = a.loop_keep_time.filter(|x| *x != 0.0) {
        lf.insert("keep_time".into(), f(x));
    }
    for (on, key) in [
        (a.loop_valves, "loop_valves"),
        (a.loop_port_catalyst, "loop_port_catalyst"),
        (a.quota_catalyst, "quota_catalyst"),
        (a.quota_fluid_net, "quota_fluid_net"),
        (a.loop_dead_end, "loop_dead_end"),
        (a.loop_short_on, "loop_short_on"),
        (a.loop_short_reach, "loop_short_reach"),
        (a.loop_fluid_strict, "loop_fluid_strict"),
        (a.seed_carrier_cut, "seed_carrier_cut"),
        (a.share_wait_on, "share_wait_on"),
        (a.splitter_priority, "splitter_priority"),
        (a.seed_own_wait, "seed_own_wait"),
        (a.relief_own_jam, "relief_own_jam"),
    ] {
        if on {
            params.insert(key.into(), json!(true));
        }
    }
    if let Some(x) = a.cap_fill_max.filter(|x| *x != 0.0) {
        params.insert("cap_fill_max".into(), f(x));
    }
    if a.reserve_gate_near {
        params.insert("reserve_gate_near".into(), json!(true));
    }
    if a.loop_share {
        params.insert("loop_share".into(), json!(true));
    }
    if let Some(r) = a.reserve.filter(|r| *r != 0) {
        params.insert("reserve".into(), json!(r));
    }
    if let Some(rb) = a.reserve_built.filter(|r| *r != 0) {
        params.insert("reserve_built".into(), json!(rb));
        say(format!(
            "reserve-built: gates past a loop's last user on each belt, from real parts (a sensor tile {} back reads its contents on a wire; the gate moves while it holds {rb} or more)",
            a.reserve.map_or("None".to_string(), |r| r.to_string())
        ));
    }
    if a.reserve_all {
        params.insert("reserve_all".into(), json!(true));
    }
    if a.reserve_items {
        params.insert("reserve_items".into(), json!(true));
    }
    if a.reserve_self {
        params.insert("reserve_self".into(), json!(true));
    }
    let shown: Vec<&str> = both.iter().take(12).map(|s| s.as_str()).collect();
    say(format!(
        "loop-first: {} items of production loops go to the loop's own users first ({}{})",
        both.len(),
        shown.join(", "),
        if both.len() > 12 { ", ..." } else { "" }
    ));
    // (Under the mod the loop membership is for the built reserve gates alone: as params.loop_first it also woke the
    // check's own loop rules (splitter priority, loop keep, dead ends) beside the mod's, and logistic's stone-brick
    // ring gridlocked at hour 2 in two runs of two (logi_L2f, logi_L2h), each of its three machines full of its
    // product, 59, 40 and 62 bricks both times; without --reserve-built it never did.)
    if a.flow_mod && a.reserve_built.is_some_and(|r| r != 0) {
        let lf = params.shift_remove("loop_first").expect("loop_first");
        params.insert("reserve_lf".into(), lf);
        say("reserve-built under the mod: the loop membership goes to the reserve gates only".into());
    }
}

/// Machines the plan has only to get rid of something (sinks.burn): every product goes to a burner or to other such
/// machines. They take their ingredients last.
fn disposal(params: &mut Params, say: &mut impl FnMut(String), machines: &[Value], targets: &BTreeSet<String>) {
    struct P {
        ins: BTreeSet<String>,
        outs: BTreeSet<String>,
        void: bool,
    }
    let mut precs: IndexMap<String, P> = IndexMap::new();
    for m in machines {
        let recipe = sget(m, "recipe");
        let r = precs.entry(base(recipe).to_string()).or_insert_with(|| P {
            ins: BTreeSet::new(),
            outs: BTreeSet::new(),
            void: false,
        });
        r.ins.extend(merged_demand(m).keys().map(|k| base(k).to_string()));
        r.outs.extend(entries(m.get("products")).map(|(k, _)| base(k).to_string()));
        r.void = r.void || recipe.contains("-pyvoid") || sget(m, "machine") == "py-burner";
    }
    if !precs.values().any(|r| r.void) {
        return;
    }
    let mut users: HashMap<&str, BTreeSet<&str>> = HashMap::new();
    for (n, r) in &precs {
        for i in &r.ins {
            users.entry(i.as_str()).or_default().insert(n.as_str());
        }
    }
    let mut done: BTreeSet<&str> = precs.iter().filter(|(_, r)| r.void).map(|(n, _)| n.as_str()).collect();
    let mut disposal: BTreeSet<&str> = BTreeSet::new();
    loop {
        let more: Vec<&str> = precs
            .iter()
            .filter(|(n, r)| {
                !done.contains(n.as_str())
                    && !r.outs.is_empty()
                    && !r.outs.iter().any(|o| targets.contains(o))
                    && r.outs.iter().all(|o| {
                        users.get(o.as_str()).into_iter().flatten().all(|u| *u == n.as_str() || done.contains(u))
                    })
            })
            .map(|(n, _)| n.as_str())
            .collect();
        if more.is_empty() {
            break;
        }
        disposal.extend(&more);
        done.extend(&more);
    }
    if !disposal.is_empty() {
        let names: Vec<String> = disposal.iter().map(|s| s.to_string()).collect();
        params.insert("disposal".into(), trues(names.iter()));
        say(format!(
            "disposal last: {} recipes that only feed burners take their ingredients last ({})",
            disposal.len(),
            names.join(", ")
        ));
    }
}
