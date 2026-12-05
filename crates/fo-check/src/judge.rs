//! Port of tools/factorio-verify/verify.py judge (and planned_crafts, planned_target_crafts, planned_use, fmt, and the
//! verdict lines at the end of main): the report the check's script wrote, judged against the plan. The text is the
//! one verify.py prints, word for word; the same findings come as data too.
//!
//! It passes when everything was built, every machine crafted (a spare one may idle when every output keeps its rate),
//! each output reached its planned rate (ports.json, within the tolerance) and no inserter stayed stuck holding an item
//! (waiting for room on a backed-up belt or in a machine that has enough does not count: surplus backs up). Belts that
//! never moved are listed but do not fail it: a belt's end past its last inserter stands still in a working factory
//! too.

use crate::options::Options;
use crate::py::{
    base, fixed, fmt_g, hash_base, ljust, py_max, py_sum, repr_value, rjust, str_opt, str_value, truthy, PyNum,
};
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;

/// Fluid voids (Py's exhaust pipe and sinkhole, built by --real-voids or from the player's blueprint) are machines to
/// the game, with no recipe and nothing to craft: not part of the factory's verdict.
pub const VOID_MACHINES: [&str; 2] = ["py-gas-vent", "py-sinkhole"];

/// What judging reads besides the report and the plan.
#[derive(Clone, Debug, Default)]
pub struct JudgeOptions {
    /// List every machine (else all when 40 or fewer, else the idle ones).
    pub machines: bool,
    /// Stuck belts to list.
    pub belts: i64,
    /// How far below plan an output may be.
    pub tolerance: f64,
    /// Output chests emptied without limit.
    pub uncapped: bool,
    /// The job's targets (a by-product below its plan is a note, not a fault).
    pub targets: BTreeSet<String>,
    /// plan.json "launched": item -> planned per second.
    pub launched: Map<String, Value>,
}

impl JudgeOptions {
    /// From the check's options, the job's targets and the plan's launched rates.
    pub fn new(o: &Options, targets: BTreeSet<String>, plan: Option<&Value>) -> JudgeOptions {
        JudgeOptions {
            machines: o.machines,
            belts: o.belts,
            tolerance: o.tolerance,
            uncapped: o.uncapped,
            targets,
            launched: plan.and_then(|p| p.get("launched")).and_then(|l| l.as_object()).cloned().unwrap_or_default(),
        }
    }
}

/// A port's rate against its plan.
#[derive(Clone, Debug, Serialize)]
pub struct PortRate {
    pub item: String,
    pub x: Value,
    pub y: Value,
    pub edge: String,
    pub got: f64,
    pub planned: f64,
    /// Whether a feed was found at the port (within 3.5 tiles).
    pub found: bool,
}

/// An item's total over its ports (or a launched item) against its plan.
#[derive(Clone, Debug, Serialize)]
pub struct Total {
    pub item: String,
    pub got: f64,
    pub planned: f64,
    /// Below plan by more than the tolerance.
    pub short: bool,
}

/// Machines of one recipe and kind.
#[derive(Clone, Debug, Serialize)]
pub struct MachineGroup {
    pub recipe: String,
    pub machine: String,
    pub n: usize,
    pub crafts_per_min: f64,
    pub idle: usize,
    /// The two most common statuses, with their counts.
    pub usual: Vec<(String, usize)>,
}

/// A machine that finished nothing while measured.
#[derive(Clone, Debug, Serialize)]
pub struct IdleMachine {
    pub name: String,
    pub recipe: Option<String>,
    pub x: Value,
    pub y: Value,
    pub status: String,
    pub usual_status: String,
}

/// The verdict: verify.py's text, the faults and notes, and the findings as data.
#[derive(Clone, Debug, Serialize)]
pub struct Verdict {
    /// What verify.py's judge() prints.
    pub text: String,
    pub fails: Vec<String>,
    pub notes: Vec<String>,
    pub passed: bool,
    pub outputs: Vec<PortRate>,
    pub inputs: Vec<PortRate>,
    pub output_totals: Vec<Total>,
    pub input_totals: Vec<Total>,
    pub launched: Vec<Total>,
    pub groups: Vec<MachineGroup>,
    /// Machines that finished nothing while measured (of those planned to craft at least once, when there is a plan).
    pub idle: Vec<IdleMachine>,
    /// Their count (dead_msg's), and whether that failed the check (else: spares, every output kept its rate).
    pub idle_fail: bool,
    pub inserters_stuck: usize,
    pub inserters_stuck_real: usize,
    pub belts_stuck: usize,
}

impl Verdict {
    /// The lines verify.py prints after judging: where the full report is (when [report_path] is given), then PASS,
    /// or FAIL and the faults.
    pub fn tail(&self, report_path: Option<&str>) -> String {
        let mut s = String::new();
        if let Some(p) = report_path {
            let _ = writeln!(s, "\nfull report: {p}");
        }
        if self.fails.is_empty() {
            s.push_str("\nPASS\n");
        } else {
            s.push_str("\nFAIL\n");
            for f in &self.fails {
                let _ = writeln!(s, "  - {f}");
            }
        }
        s
    }
}

/// verify.py fmt: three decimals at most, trailing zeros dropped; "0" for zero.
pub fn fmt(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    fixed(v, 3).trim_end_matches('0').trim_end_matches('.').to_string()
}

fn arr(v: Option<&Value>) -> &[Value] {
    v.and_then(|v| v.as_array()).map_or(&[], |a| a.as_slice())
}

fn entries(v: Option<&Value>) -> impl Iterator<Item = (&String, &Value)> {
    v.and_then(|v| v.as_object()).into_iter().flat_map(|o| o.iter())
}

fn sget<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

fn n(v: Option<&Value>) -> PyNum {
    v.map_or(PyNum::Int(0), PyNum::of)
}

fn f(v: Option<&Value>) -> f64 {
    n(v).f()
}

/// str() of a value that may be missing (Python's .get(k, 0)).
fn s0(v: Option<&Value>) -> String {
    v.map_or_else(|| "0".into(), str_value)
}

/// '%g' of a number value.
fn g(v: Option<&Value>) -> String {
    fmt_g(f(v))
}

/// The recipe's name without temperature, tag or quality.
fn recipe_base(m: &Value) -> String {
    base(m.get("recipe").and_then(|r| r.as_str()).unwrap_or("")).to_string()
}

/// Recipe -> planned crafts per second of one of its machines (the mean over the plan's machines).
pub fn planned_crafts(plan: Option<&Value>) -> IndexMap<String, f64> {
    let mut tot: IndexMap<String, f64> = IndexMap::new();
    let mut cnt: IndexMap<String, usize> = IndexMap::new();
    for m in plan.map(|p| arr(p.get("machines"))).unwrap_or(&[]) {
        let r = recipe_base(m);
        *tot.entry(r.clone()).or_insert(0.0) += m.get("crafts").map_or(0.0, |c| PyNum::of(c).f());
        *cnt.entry(r).or_insert(0) += 1;
    }
    tot.iter().map(|(r, t)| (r.clone(), t / cnt[r] as f64)).collect()
}

/// Recipe -> planned crafts per second of all its machines, for the recipes making one of the job's targets.
pub fn planned_target_crafts(plan: Option<&Value>, targets: &BTreeSet<String>) -> IndexMap<String, f64> {
    let mut tot: IndexMap<String, f64> = IndexMap::new();
    if targets.is_empty() {
        return tot;
    }
    for m in plan.map(|p| arr(p.get("machines"))).unwrap_or(&[]) {
        if entries(m.get("products")).any(|(k, _)| targets.contains(base(k))) {
            *tot.entry(recipe_base(m)).or_insert(0.0) += m.get("crafts").map_or(0.0, |c| PyNum::of(c).f());
        }
    }
    tot
}

/// Item or fluid -> planned use per second (plan.json demands), by the game's name.
pub fn planned_use(plan: Option<&Value>) -> IndexMap<String, f64> {
    let mut use_: IndexMap<String, f64> = IndexMap::new();
    for m in plan.map(|p| arr(p.get("machines"))).unwrap_or(&[]) {
        for (k, v) in crate::params::merged_demand(m) {
            *use_.entry(hash_base(&k).to_string()).or_insert(0.0) += PyNum::of(&v).f();
        }
    }
    use_
}

/// Python's sorted(d.items(), key=lambda kv: -kv[1]): largest first, ties in their order.
fn by_value_desc(v: Option<&Value>) -> Vec<(&String, &Value)> {
    let mut rows: Vec<(&String, &Value)> = entries(v).collect();
    rows.sort_by(|a, b| PyNum::of(b.1).f().partial_cmp(&PyNum::of(a.1).f()).unwrap_or(std::cmp::Ordering::Equal));
    rows
}

/// Python's sorted(d.items()): by key.
fn by_key(v: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut rows: Vec<(&String, &Value)> = v.iter().collect();
    rows.sort_by(|a, b| a.0.cmp(b.0));
    rows
}

/// Python's `xs[:k]` for a count that may be negative.
fn head<T>(xs: &[T], k: i64) -> &[T] {
    let len = xs.len() as i64;
    let end = if k < 0 { (len + k).max(0) } else { k.min(len) };
    &xs[..end as usize]
}

/// A feed the check measured: where, what per second, item or fluid.
struct Feed<'a> {
    x: f64,
    y: f64,
    xv: Option<&'a Value>,
    yv: Option<&'a Value>,
    per_s: Map<String, Value>,
    fluid: bool,
}

/// Judges [report] (with the job's targets, the plan's launch rates and the options in [o]) against [ports] and the
/// built [plan]: verify.py judge().
pub fn judge(report: &Value, ports: Option<&Value>, plan: Option<&Value>, o: &JudgeOptions) -> Verdict {
    let mut out = String::new();
    let mut p = |s: String| {
        out.push_str(&s);
        out.push('\n');
    };
    let ports = ports.filter(|p| truthy(p));
    let mut fails: Vec<String> = vec![];
    let mut notes: Vec<String> = vec![];
    let b = &report["build"];
    let missing = py_sum(entries(b.get("failed")).map(|(_, v)| PyNum::of(v)));
    p(format!(
        "\nBuild: {} of {} entities built ({} in the blueprint, {} tiles), {} modules inserted, {} electric networks powered",
        str_opt(b.get("revived")),
        str_opt(b.get("ghosts")),
        str_opt(b.get("blueprint_entities")),
        s0(b.get("tiles")),
        str_opt(b.get("modules_inserted")),
        str_opt(b.get("power_networks"))
    ));
    if !missing.is_zero() {
        fails.push(format!(
            "{} entities could not be built: {}",
            missing.str(),
            entries(b.get("failed")).map(|(k, c)| format!("{k} x{}", str_value(c))).collect::<Vec<_>>().join(", ")
        ));
    }
    if b.get("power_networks_unwired").is_some_and(truthy) {
        fails.push(format!(
            "{} electric networks could not be wired to power",
            str_opt(b.get("power_networks_unwired"))
        ));
    }
    let empty = Value::Object(Map::new());
    let rs = report.get("research").unwrap_or(&empty);
    p(format!(
        "Research: inserter stack size +{}, bulk inserter capacity +{}, belt stack size +{}",
        s0(rs.get("inserter_stack_size_bonus")),
        s0(rs.get("bulk_inserter_capacity_bonus")),
        s0(rs.get("belt_stack_size_bonus"))
    ));
    for w in arr(report.get("warnings")) {
        notes.push(str_value(w));
    }

    let machines: Vec<&Value> =
        arr(report.get("machines")).iter().filter(|m| !VOID_MACHINES.contains(&sget(m, "name"))).collect();
    let secs = n(report.get("measured_s"));
    p(format!(
        "\nMachines ({}), over {} s after a {} s warm-up:",
        machines.len(),
        fixed(secs.f(), 0),
        fixed(f(report.get("warmup_s")), 0)
    ));
    let mut groups: BTreeMap<(String, String), Vec<&Value>> = BTreeMap::new();
    for m in &machines {
        let recipe = m.get("recipe").filter(|r| truthy(r)).map_or_else(|| "(no recipe)".to_string(), str_value);
        groups.entry((recipe, sget(m, "name").to_string())).or_default().push(m);
    }
    p(format!(
        "  {} {} {} {} {}  usual status",
        ljust("recipe", 34),
        ljust("machine", 28),
        rjust("n", 4),
        rjust("crafts/min", 11),
        rjust("idle", 4)
    ));
    let crafts0 = |m: &Value| f(m.get("crafts")) == 0.0;
    let mut group_rows = vec![];
    for ((recipe, name), ms) in &groups {
        let idle = ms.iter().filter(|m| crafts0(m)).count();
        let mut counts: IndexMap<String, usize> = IndexMap::new();
        for m in ms {
            *counts.entry(str_opt(m.get("usual_status"))).or_insert(0) += 1;
        }
        let mut usual: Vec<(String, usize)> = counts.into_iter().collect();
        usual.sort_by_key(|u| std::cmp::Reverse(u.1));
        usual.truncate(2);
        let cpm = py_sum(ms.iter().map(|m| n(m.get("crafts_per_min")))).f();
        p(format!(
            "  {} {} {} {} {}  {}",
            ljust(recipe, 34),
            ljust(name, 28),
            rjust(&ms.len().to_string(), 4),
            rjust(&fixed(cpm, 1), 11),
            rjust(&idle.to_string(), 4),
            usual.iter().map(|(s, c)| format!("{s} x{c}")).collect::<Vec<_>>().join(", ")
        ));
        group_rows.push(MachineGroup {
            recipe: recipe.clone(),
            machine: name.clone(),
            n: ms.len(),
            crafts_per_min: cpm,
            idle,
            usual,
        });
    }
    let show_all = o.machines || machines.len() <= 40;
    let mut listed: Vec<&Value> =
        if show_all { machines.clone() } else { machines.iter().copied().filter(|m| crafts0(m)).collect() };
    if !listed.is_empty() {
        p(format!(
            "\n  {}  {} {} {} {} {}  status (usual)",
            rjust("at", 14),
            ljust("machine", 28),
            ljust("recipe", 34),
            rjust("crafts", 6),
            rjust("/min", 7),
            rjust("progress", 8)
        ));
        listed.sort_by(|a, b| {
            (f(a.get("y")), f(a.get("x")))
                .partial_cmp(&(f(b.get("y")), f(b.get("x"))))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for m in &listed {
            let recipe = m.get("recipe").filter(|r| truthy(r)).map_or_else(|| "-".to_string(), str_value);
            p(format!(
                "  {}  {} {} {} {} {}  {} ({})",
                rjust(&format!("({},{})", g(m.get("x")), g(m.get("y"))), 14),
                ljust(sget(m, "name"), 28),
                ljust(&recipe, 34),
                rjust(&str_opt(m.get("crafts")), 6),
                rjust(&fixed(f(m.get("crafts_per_min")), 2), 7),
                rjust(&fixed(f(m.get("progress")), 2), 8),
                str_opt(m.get("status")),
                str_opt(m.get("usual_status"))
            ));
        }
    }
    // Against the plan (plan.json: crafts per second of each machine, by recipe): a Py machine at 0.0001 crafts/s makes
    // nothing in 20 minutes as planned, so "finished nothing" counts only machines planned to craft at least once.
    let planned = planned_crafts(plan);
    let expected = |m: &Value| -> Option<f64> { planned.get(&recipe_base(m)).map(|c| c * secs.f()) };
    let (dead, dead_msg): (Vec<&Value>, Option<String>) = if !planned.is_empty() {
        let dead: Vec<&Value> =
            machines.iter().copied().filter(|m| crafts0(m) && expected(m).is_none_or(|e| e >= 1.0)).collect();
        let mut slow: Vec<&Value> = machines
            .iter()
            .copied()
            .filter(|m| {
                let c = f(m.get("crafts"));
                expected(m).is_some_and(|e| e >= 2.0 && 0.0 < c && c < 0.5 * e)
            })
            .collect();
        let quiet = machines.iter().filter(|m| crafts0(m)).count() - dead.len();
        let msg = (!dead.is_empty()).then(|| {
            format!(
                "{} machines finished nothing while measured, of those planned to craft at least once ({quiet} more were planned to craft less than once)",
                dead.len()
            )
        });
        if !slow.is_empty() {
            let ratio = |m: &Value| f(m.get("crafts")) / expected(m).unwrap_or(f64::NAN);
            slow.sort_by(|a, b| ratio(a).partial_cmp(&ratio(b)).unwrap_or(std::cmp::Ordering::Equal));
            notes.push(format!(
                "{} machines made under half their planned crafts: {}",
                slow.len(),
                slow.iter()
                    .take(12)
                    .map(|m| format!(
                        "{} {}/{}",
                        str_opt(m.get("recipe")),
                        str_opt(m.get("crafts")),
                        fixed(expected(m).unwrap_or(f64::NAN), 0)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        (dead, msg)
    } else {
        let dead: Vec<&Value> = machines.iter().copied().filter(|m| crafts0(m)).collect();
        let msg = (!dead.is_empty()).then(|| format!("{} machines finished nothing while measured", dead.len()));
        (dead, msg)
    };
    let no_recipe = machines.iter().filter(|m| !m.get("recipe").is_some_and(truthy)).count();
    if no_recipe > 0 {
        fails.push(format!("{no_recipe} machines have no recipe"));
    }

    if let Some(bt) = report.get("bots").filter(|b| truthy(b)) {
        p(format!(
            "\nRobots: {} {} in {} network(s) ({} idle); {} of {} requester chests empty, {} items waiting in {} providers{}",
            str_opt(bt.get("robots")),
            bt.get("robot").filter(|r| truthy(r)).map_or_else(String::new, str_value),
            str_opt(bt.get("networks")),
            str_opt(bt.get("robots_idle")),
            str_opt(bt.get("requesters_empty")),
            str_opt(bt.get("requesters")),
            str_opt(bt.get("items_in_providers")),
            str_opt(bt.get("providers")),
            if bt.get("chests_outside_networks").is_some_and(truthy) {
                format!("; {} chests outside any network", str_opt(bt.get("chests_outside_networks")))
            } else {
                String::new()
            }
        ));
        let pi = by_value_desc(bt.get("provider_items").filter(|x| truthy(x)));
        if !pi.is_empty() {
            p(format!(
                "  most held in providers: {}",
                pi.iter().take(15).map(|(k, v)| format!("{k} {}", str_value(v))).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    if let Some(boot) = report.get("bootstrapped").filter(|b| truthy(b)) {
        let bm = report.get("bootstrapped_measure").filter(|b| truthy(b));
        let rows: Vec<String> = by_value_desc(Some(boot))
            .iter()
            .map(|(k, v)| {
                let during = bm.and_then(|b| b.get(*k)).filter(|x| truthy(x));
                format!(
                    "{k} {}{}",
                    fmt(PyNum::of(v).f()),
                    during.map_or_else(String::new, |d| format!(" ({} while measured)", fmt(PyNum::of(d).f())))
                )
            })
            .collect();
        p(format!(
            "\nLoop carriers put in by the check (--flow, a loop starved for two minutes): {}{}",
            rows.join(", "),
            if bm.is_some() { "" } else { "; none while measured" }
        ));
    }
    if report.get("pumped").is_some_and(|v| !v.is_null()) {
        let pm = report.get("pumped_measure").filter(|x| truthy(x));
        let rows: Vec<String> = by_value_desc(pm)
            .iter()
            .take(25)
            .map(|(k, v)| format!("{k} {}", fmt(PyNum::of(v).f() / secs.f())))
            .collect();
        p(format!(
            "\nMoved by virtual pumps while measured, per second: {}",
            if rows.is_empty() { "nothing".to_string() } else { rows.join(", ") }
        ));
    }
    if let Some(orphan) = report.get("orphan_s").filter(|x| truthy(x)) {
        let raw: HashSet<&str> =
            ports.map(|pt| arr(pt.get("inputs"))).unwrap_or(&[]).iter().map(|i| hash_base(sget(i, "item"))).collect();
        let rows: Vec<(&String, &Value)> = by_value_desc(Some(orphan))
            .into_iter()
            .filter(|(k, _)| !raw.contains(k.split(" <- ").next().unwrap_or("")))
            .collect();
        p("\nDemand no maker hears (a machine short of an item on belts no maker of it drops onto), seconds over the run:"
            .into());
        for (k, v) in rows.iter().take(25) {
            p(format!("  {} {}", ljust(k, 70), rjust(&str_value(v), 8)));
        }
        if rows.is_empty() {
            p("  none".into());
        }
    }
    if report.get("voided").is_some_and(|v| !v.is_null()) {
        let rows = by_value_desc(report.get("voided_by").filter(|x| truthy(x)));
        p("\nDeleted by the check while measured (--void-full: surplus of full machines), per second:".into());
        for (k, v) in rows.iter().take(40) {
            p(format!("  {} {}", ljust(k, 70), rjust(&fmt(PyNum::of(v).f() / secs.f()), 10)));
        }
        if rows.is_empty() {
            p("  nothing".into());
        }
        notes.push(format!("virtual sinks: {} recipe/item pairs had surplus deleted (see above)", rows.len()));
    }
    if report.get("fed").is_some_and(|v| !v.is_null()) {
        let use_ = planned_use(plan);
        let rows = by_value_desc(report.get("fed_measure").filter(|x| truthy(x)));
        p("\nFed by the check while measured (the factory's own supply fell short), per second:".into());
        for (k, v) in rows.iter().take(40) {
            let nv = PyNum::of(v).f();
            let u = use_.get(hash_base(k.trim_matches(|c| c == '[' || c == ']'))).copied().unwrap_or(0.0);
            p(format!(
                "  {} {}  planned use {}{}",
                ljust(k, 40),
                rjust(&fmt(nv / secs.f()), 10),
                rjust(&fmt(u), 8),
                if u > 1e-12 { format!("  ({}%)", fixed(100.0 * nv / secs.f() / u, 0)) } else { String::new() }
            ));
        }
        if rows.is_empty() {
            p("  nothing".into());
        }
        notes.push(format!(
            "fed by the check: {} items (the layout ran with every machine supplied; see above)",
            rows.len()
        ));
    }

    let outs: Vec<Feed> = arr(report.get("outputs"))
        .iter()
        .map(|o| Feed {
            x: f(o.get("x")),
            y: f(o.get("y")),
            xv: o.get("x"),
            yv: o.get("y"),
            per_s: o.get("per_s").and_then(|x| x.as_object()).cloned().unwrap_or_default(),
            fluid: false,
        })
        .chain(arr(report.get("fluid_outputs")).iter().map(|d| {
            let mut per_s = Map::new();
            per_s.insert(str_opt(d.get("fluid")), d.get("per_s").cloned().unwrap_or(Value::Null));
            Feed { x: f(d.get("x")), y: f(d.get("y")), xv: d.get("x"), yv: d.get("y"), per_s, fluid: true }
        }))
        .collect();
    let ins: Vec<Feed> = arr(report.get("inputs"))
        .iter()
        .map(|i| Feed {
            x: f(i.get("x")),
            y: f(i.get("y")),
            xv: i.get("x"),
            yv: i.get("y"),
            per_s: i.get("per_s").and_then(|x| x.as_object()).cloned().unwrap_or_default(),
            fluid: false,
        })
        .collect();
    let mut port_rows: [Vec<PortRate>; 2] = [vec![], vec![]];
    let mut total_rows: [Vec<Total>; 2] = [vec![], vec![]];
    for (side_i, (title, side, feeds, check)) in
        [("Outputs", "outputs", &outs, true), ("Inputs taken", "inputs", &ins, false)].into_iter().enumerate()
    {
        p(format!("\n{title} (per second):"));
        let planned_ports = ports.map(|pt| arr(pt.get(side))).unwrap_or(&[]);
        let mut used: HashSet<usize> = HashSet::new();
        let mut totals: IndexMap<String, (f64, f64)> = IndexMap::new();
        for pp in planned_ports {
            let pfluid = pp.get("fluid").is_some_and(truthy);
            if pfluid && side == "inputs" {
                continue; // fluid inputs are infinity pipes, not measured
            }
            let item = sget(pp, "item");
            let (cx, cy) = (f(pp.get("x")) + 0.5, f(pp.get("y")) + 0.5);
            let near: Vec<(f64, usize)> = feeds
                .iter()
                .enumerate()
                .filter(|(i, fd)| fd.fluid == pfluid && !used.contains(i))
                .map(|(i, fd)| ((fd.x - cx).abs() + (fd.y - cy).abs(), i))
                .filter(|(d, _)| *d <= 3.5)
                .collect();
            let mixed = item.starts_with("mixed");
            let mut got = 0.0;
            let mut extra: Map<String, Value> = Map::new();
            let nearest = near
                .iter()
                .copied()
                .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
                .map(|(_, i)| i);
            if let Some(i) = nearest {
                used.insert(i);
                let per_s = &feeds[i].per_s;
                let game = hash_base(item); // the game's name (temperatures and by-products are named "x#...")
                got = if mixed {
                    py_sum(per_s.values().map(PyNum::of)).f()
                } else {
                    per_s.get(game).map_or(0.0, |v| PyNum::of(v).f())
                };
                for (k, v) in per_s {
                    if k != game && !mixed && truthy(v) {
                        extra.insert(k.clone(), v.clone());
                    }
                }
            }
            let rate = f(pp.get("rate"));
            let t = totals.entry(item.to_string()).or_insert((0.0, 0.0));
            t.0 += got;
            t.1 += rate;
            let what = match nearest {
                Some(i) if mixed => by_key(&feeds[i].per_s)
                    .iter()
                    .map(|(k, v)| format!("{k} {}", fmt(PyNum::of(v).f())))
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            // (verify.py failed on a port whose edge is null.)
            let edge = pp.get("edge").filter(|e| !e.is_null()).map_or_else(String::new, str_value);
            p(format!(
                "  {} at ({},{}) {} {}  planned {}  {}%{}{}{}",
                ljust(item, 34),
                str_opt(pp.get("x")),
                str_opt(pp.get("y")),
                ljust(&edge, 5),
                rjust(&fmt(got), 9),
                rjust(&fmt(rate), 8),
                rjust(&fixed(if rate != 0.0 { 100.0 * got / rate } else { 0.0 }, 1), 6),
                if what.is_empty() { String::new() } else { format!("  [{what}]") },
                if extra.is_empty() { String::new() } else { format!("  also {}", repr_value(&Value::Object(extra))) },
                if nearest.is_some() { "" } else { "  (no feed found at this port)" }
            ));
            port_rows[side_i].push(PortRate {
                item: item.to_string(),
                x: pp.get("x").cloned().unwrap_or(Value::Null),
                y: pp.get("y").cloned().unwrap_or(Value::Null),
                edge,
                got,
                planned: rate,
                found: nearest.is_some(),
            });
        }
        for (i, fd) in feeds.iter().enumerate() {
            if !used.contains(&i) && fd.per_s.values().any(truthy) {
                p(format!(
                    "  {} at ({},{}) {}",
                    ljust(if ports.is_some() { "(not a planned port)" } else { "(output)" }, 34),
                    g(fd.xv),
                    g(fd.yv),
                    fd.per_s
                        .iter()
                        .map(|(k, v)| format!("{k} {}", fmt(PyNum::of(v).f())))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
        }
        if planned_ports.len() > 1 {
            let mut sorted: Vec<(&String, &(f64, f64))> = totals.iter().collect();
            sorted.sort_by(|a, b| a.0.cmp(b.0));
            for (item, (got, want)) in sorted {
                p(format!(
                    "  {} {} {}  planned {}  {}%",
                    ljust(&format!("total {item}"), 34),
                    ljust("", 14),
                    rjust(&fmt(*got), 9),
                    rjust(&fmt(*want), 8),
                    rjust(&fixed(if *want != 0.0 { 100.0 * got / want } else { 0.0 }, 1), 6)
                ));
            }
        }
        for (item, (got, want)) in &totals {
            let short = *want != 0.0 && *got < want * (1.0 - o.tolerance);
            if check && short {
                // The job's targets must come out at their rate; a by-product leaving below its plan is a note (its
                // users inside take it first, and overflows leave only what is left over).
                let msg = format!("{item}: {}/s out, planned {}/s", fmt(*got), fmt(*want));
                if !o.targets.is_empty() && !o.targets.contains(item) {
                    notes.push(format!("by-product {msg}"));
                } else {
                    fails.push(msg);
                }
            }
            total_rows[side_i].push(Total { item: item.clone(), got: *got, planned: *want, short });
        }
    }
    if ports.is_none() {
        notes.push("no ports.json: rates not compared with the plan".into());
    }

    // The port's rate alone can pass a factory that stood: a maker running at twice its plan fills the belt to the
    // port, and the port takes from that belt for hours after the last craft (logistic science stood at hour 11 of 20
    // and its port still read 100%). So the target's makers must also have kept on over the last quarter of the
    // measured time (two hours at least): 80% of their planned crafts there.
    let timeline = arr(report.get("timeline"));
    let tl: Vec<&Value> = timeline.iter().filter(|e| sget(e, "phase") == "measure").collect();
    if let Some(end) = tl.last() {
        let span = py_max(2.0, (secs.f() / 3600.0) / 4.0);
        let end_h = n(end.get("h"));
        let before: Vec<&Value> = timeline.iter().filter(|e| f(e.get("h")) <= end_h.f() - span + 1e-6).collect();
        if let Some(start) = before.last() {
            let hours = end_h - n(start.get("h"));
            let mut ptc: Vec<(String, f64)> = planned_target_crafts(plan, &o.targets).into_iter().collect();
            ptc.sort_by(|a, b| a.0.cmp(&b.0));
            for (r, want) in ptc {
                let pf = |e: &Value| n(e.get("pf").and_then(|p| p.get(&r)));
                let got = pf(end) - pf(start);
                let exp = want * hours.f() * 3600.0;
                p(format!(
                    "\nTarget makers over the last {} hours: {r} {} crafts, planned {}",
                    fixed(hours.f(), 1),
                    got.str(),
                    fixed(exp, 1)
                ));
                if exp >= 2.0 && got.f() < 0.8 * exp {
                    fails.push(format!(
                        "{r} kept on to the end only in part: {} crafts in the last {} hours, planned {}",
                        got.str(),
                        fixed(hours.f(), 1),
                        fixed(exp, 1)
                    ));
                }
            }
        }
    }

    // Rocket silos: parts built (each finished rocket is launched), against the plan's launched rate.
    let silos = arr(report.get("silos"));
    let mut launched_rows = vec![];
    if !o.launched.is_empty() || !silos.is_empty() {
        p("\nLaunched (per second):".into());
        for (item, want) in by_key(&o.launched) {
            let want = PyNum::of(want).f();
            // A silo's crafts are finished rockets; its parts are counted apart.
            let got = if item == "rocket-part" {
                py_sum(silos.iter().map(|s| n(s.get("parts")))).f() / secs.f()
            } else {
                py_sum(machines.iter().filter(|m| sget(m, "recipe") == item).map(|m| n(m.get("crafts")))).f() / secs.f()
            };
            p(format!(
                "  {} {} {}  planned {}  {}%",
                ljust(item, 34),
                ljust("", 14),
                rjust(&fmt(got), 9),
                rjust(&fmt(want), 8),
                rjust(&fixed(if want != 0.0 { 100.0 * got / want } else { 0.0 }, 1), 6)
            ));
            let short = want != 0.0 && got < want * (1.0 - o.tolerance);
            if short {
                fails.push(format!("{item}: {}/s built, planned {}/s", fmt(got), fmt(want)));
            }
            launched_rows.push(Total { item: item.clone(), got, planned: want, short });
        }
        for s in silos {
            p(format!(
                "  rocket silo at ({},{}): {} parts built, {} rockets launched while measured{}",
                g(s.get("x")),
                g(s.get("y")),
                s0(s.get("parts")),
                str_opt(s.get("launches")),
                if s.get("failed_launches").is_some_and(truthy) {
                    format!(", {} launches refused", str_opt(s.get("failed_launches")))
                } else {
                    String::new()
                }
            ));
        }
    }

    // A machine that crafted nothing is a fault, unless every output kept its rate: with outputs taken at the plan and
    // machine counts rounded up (headroom), a spare machine at the end of a belt can wait all the time.
    let mut idle_fail = false;
    if let Some(msg) = &dead_msg {
        if fails.iter().any(|x| x.contains(": ") && x.contains("/s out, planned")) || o.uncapped || ports.is_none() {
            fails.push(msg.clone());
            idle_fail = true;
        } else {
            p(format!("\n{msg}: spare (every output kept its planned rate)"));
        }
    }
    let stuck = arr(report.get("stuck_inserters"));
    p(format!(
        "\nInserters: {}, stuck holding an item: {}, never moved with an empty hand: {}",
        str_opt(report.get("inserters")),
        stuck.len(),
        str_opt(report.get("idle_inserters"))
    ));
    for s in stuck.iter().take(30) {
        p(format!(
            "  ({},{}) {} holding {} for {} ({})",
            g(s.get("x")),
            g(s.get("y")),
            str_opt(s.get("name")),
            str_opt(s.get("holding")),
            str_opt(s.get("drop_target")),
            str_opt(s.get("status"))
        ));
    }
    // Waiting for room (a backed-up belt, or direct insertion into a machine that has enough) is by design, and so is
    // an inserter switched off by the flow rules or a circuit with an item in its hand: it was held, not stuck.
    // (status is the inserter's status over the samples, waiting its status at the end: chem_g12y's iron-plate
    // inserter stood waiting for room over the samples and switched off by its circuit at the end, so neither test
    // caught it and the run failed on it with its port at 100% and its pack kept on. Either is by design.)
    let waiting = |s: &Value| s.get("waiting").is_some_and(truthy);
    let status = |s: &Value| s.get("status").and_then(|x| x.as_str()).map(str::to_string);
    let held = stuck
        .iter()
        .filter(|s| {
            !waiting(s) && matches!(status(s).as_deref(), Some("disabled_by_script" | "disabled_by_control_behavior"))
        })
        .count();
    let real = stuck
        .iter()
        .filter(|s| {
            !waiting(s)
                && !matches!(status(s).as_deref(), Some("disabled_by_script" | "disabled_by_control_behavior"))
                && status(s).as_deref() != Some("waiting_for_space_in_destination")
        })
        .count();
    if stuck.len() - held - real > 0 {
        p(format!(
            "  ({} of them wait for room where they drop: surplus backing up, not a fault)",
            stuck.len() - held - real
        ));
    }
    if held > 0 {
        p(format!("  ({held} of them are switched off by the flow rules or a circuit: held, not a fault)"));
    }
    if real > 0 {
        fails.push(format!("{real} inserters stuck holding an item"));
    }
    let belts = arr(report.get("stuck_belts"));
    p(format!("Belts: {}, never moved while holding items: {}", str_opt(report.get("belts")), belts.len()));
    for s in head(belts, o.belts) {
        p(format!(
            "  ({},{}) {}: {}",
            g(s.get("x")),
            g(s.get("y")),
            str_opt(s.get("name")),
            entries(s.get("items")).map(|(k, v)| format!("{k} x{}", str_value(v))).collect::<Vec<_>>().join(", ")
        ));
    }
    if belts.len() as i64 > o.belts {
        p(format!("  ... {} more in the report", belts.len() as i64 - o.belts));
    }

    for nt in &notes {
        p(format!("note: {nt}"));
    }
    let idle = dead
        .iter()
        .map(|m| IdleMachine {
            name: sget(m, "name").to_string(),
            recipe: m.get("recipe").and_then(|r| r.as_str()).map(str::to_string),
            x: m.get("x").cloned().unwrap_or(Value::Null),
            y: m.get("y").cloned().unwrap_or(Value::Null),
            status: str_opt(m.get("status")),
            usual_status: str_opt(m.get("usual_status")),
        })
        .collect();
    let [outputs, inputs] = port_rows;
    let [output_totals, input_totals] = total_rows;
    Verdict {
        text: out,
        passed: fails.is_empty(),
        fails,
        notes,
        outputs,
        inputs,
        output_totals,
        input_totals,
        launched: launched_rows,
        groups: group_rows,
        idle,
        idle_fail,
        inserters_stuck: stuck.len(),
        inserters_stuck_real: real,
        belts_stuck: belts.len(),
    }
}
