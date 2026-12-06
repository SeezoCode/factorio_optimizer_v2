//! Port of tools/factorio-verify/verify.py main()'s argument parser (every option, its default and its form) and of
//! tools/py-campaign/launch.py's levels (LEVELS, FAIR, RULES, flags_for): named option sets from the most help to none.
//!
//! The options parse as argparse parsed them: `--name value`, `--name=value`, a unique prefix of a name, options that
//! take a value or not (nargs="?", their const when none follows), choices, and --debug-at given more than once. The
//! comments at each option are verify.py's help texts, shortened.

use crate::py::PyNum;
use anyhow::{anyhow, bail, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};

/// A value an option was given.
#[derive(Clone, Debug)]
enum Val {
    Bool(bool),
    Float(f64),
    Int(i64),
    Str(String),
}

/// How an option is written and what it takes.
#[derive(Clone, Copy, Debug)]
enum Kind {
    /// store_true
    Flag,
    /// one float
    Float,
    /// one int
    Int,
    /// one string
    Str,
    /// nargs="?" with a float const
    OptFloat(f64),
    /// nargs="?" with an int const
    OptInt(i64),
    /// nargs="?" with a string const and choices
    OptChoice(&'static str, &'static [&'static str]),
    /// one string out of choices
    Choice(&'static [&'static str]),
    /// action="append"
    Append,
}

trait Assign {
    fn assign(&mut self, v: Val);
}

/// An option's value as JSON (null where it has none).
trait ToJson {
    fn to_json(&self) -> Value;
}

impl ToJson for bool {
    fn to_json(&self) -> Value {
        json!(self)
    }
}

impl ToJson for f64 {
    fn to_json(&self) -> Value {
        json!(self)
    }
}

impl ToJson for PyNum {
    fn to_json(&self) -> Value {
        self.to_value()
    }
}

impl ToJson for i64 {
    fn to_json(&self) -> Value {
        json!(self)
    }
}

impl ToJson for String {
    fn to_json(&self) -> Value {
        json!(self)
    }
}

impl ToJson for Vec<String> {
    fn to_json(&self) -> Value {
        json!(self)
    }
}

impl<T: ToJson> ToJson for Option<T> {
    fn to_json(&self) -> Value {
        self.as_ref().map_or(Value::Null, ToJson::to_json)
    }
}

impl Assign for bool {
    fn assign(&mut self, v: Val) {
        if let Val::Bool(b) = v {
            *self = b;
        }
    }
}

impl Assign for f64 {
    fn assign(&mut self, v: Val) {
        if let Val::Float(x) = v {
            *self = x;
        }
    }
}

/// A float option whose default is an int (argparse does not convert a default).
impl Assign for PyNum {
    fn assign(&mut self, v: Val) {
        if let Val::Float(x) = v {
            *self = PyNum::Float(x);
        }
    }
}

impl Assign for Option<f64> {
    fn assign(&mut self, v: Val) {
        if let Val::Float(x) = v {
            *self = Some(x);
        }
    }
}

impl Assign for i64 {
    fn assign(&mut self, v: Val) {
        if let Val::Int(x) = v {
            *self = x;
        }
    }
}

impl Assign for Option<i64> {
    fn assign(&mut self, v: Val) {
        if let Val::Int(x) = v {
            *self = Some(x);
        }
    }
}

impl Assign for String {
    fn assign(&mut self, v: Val) {
        if let Val::Str(s) = v {
            *self = s;
        }
    }
}

impl Assign for Option<String> {
    fn assign(&mut self, v: Val) {
        if let Val::Str(s) = v {
            *self = Some(s);
        }
    }
}

impl Assign for Vec<String> {
    fn assign(&mut self, v: Val) {
        if let Val::Str(s) = v {
            self.push(s);
        }
    }
}

macro_rules! options {
    ($( $(#[doc = $doc:literal])* $field:ident : $ty:ty = $default:expr, $flag:literal, $kind:expr; )*) => {
        /// The check's options, as verify.py's argparse leaves them (`None` where its default is None).
        #[derive(Clone, Debug, PartialEq)]
        pub struct Options {
            $( $(#[doc = $doc])* pub $field: $ty, )*
        }

        impl Default for Options {
            fn default() -> Self {
                Options { $( $field: $default, )* }
            }
        }

        const SPECS: &[(&str, Kind)] = &[ $( ($flag, $kind), )* ];

        /// Each option's field name and help (its doc lines).
        const DOCS: &[(&str, &[&str])] = &[ $( (stringify!($field), &[$($doc),*]), )* ];

        impl Options {
            fn assign(&mut self, flag: &str, v: Val) {
                match flag {
                    $( $flag => Assign::assign(&mut self.$field, v), )*
                    _ => unreachable!("option {flag}"),
                }
            }

            /// Every option's value by field name (null where it has none), in the order of [Options::specs].
            pub fn to_json(&self) -> Map<String, Value> {
                let mut m = Map::new();
                $( m.insert(stringify!($field).to_string(), ToJson::to_json(&self.$field)); )*
                m
            }
        }
    };
}

const FEED_SHORT: &[&str] = &["plan", "full"];
const CARRIER_KIT: &[&str] = &["warmup", "run"];
const VB_SHARE: &[&str] = &["small"];
const OUT_SHARE_MODE: &[&str] = &["demand", "both", "strict"];

options! {
    // (An int by default, as argparse leaves a default: it goes into the params table so.)
    /// game seconds to run before measuring
    warmup: PyNum = PyNum::Int(300), "--warmup", Kind::Float;
    /// game seconds to measure
    measure: PyNum = PyNum::Int(300), "--measure", Kind::Float;
    /// game.speed while running (1000: as fast as it goes)
    speed: PyNum = PyNum::Int(1000), "--speed", Kind::Float;
    // (Not verify.py's: it goes into the params table only when set.)
    /// game seconds between history samples (crafts by recipe and what each output took, both so far: the History
    /// graphs); 0: none
    history_s: f64 = 0.0, "--history-s", Kind::Float;
    /// how far below plan an output may be
    tolerance: f64 = 0.05, "--tolerance", Kind::Float;
    /// comma-separated mods to enable (default: the job's data file's mods)
    mods: String = String::new(), "--mods", Kind::Str;
    /// base game only
    no_space_age: bool = false, "--no-space-age", Kind::Flag;
    /// job file (default <out>/resume/job.json)
    job: Option<String> = None, "--job", Kind::Str;
    /// ports.json with the planned rates (default <out>/ports.json)
    ports: Option<String> = None, "--ports", Kind::Str;
    /// list every machine (default: all when 40 or fewer, else the idle ones)
    machines: bool = false, "--machines", Kind::Flag;
    /// stuck belts to list
    belts: i64 = 10, "--belts", Kind::Int;
    /// seconds to wait for the server, on top of the run
    timeout: i64 = 600, "--timeout", Kind::Int;
    /// save the running game every M real minutes to <out>/checkpoint (0: never)
    checkpoint_min: PyNum = PyNum::Int(20), "--checkpoint-min", Kind::Float;
    /// go on from <out>/checkpoint instead of building afresh
    resume: bool = false, "--resume", Kind::Flag;
    /// each raw input belt is given at most F times its planned rate
    input_cap: Option<f64> = None, "--input-cap", Kind::Float;
    /// empty output chests without limit
    uncapped: bool = false, "--uncapped", Kind::Flag;
    /// also write every belt's lanes, inserter and pipe to the report
    dump: bool = false, "--dump", Kind::Flag;
    /// warm start: every machine starts with two crafts' worth of its ingredients
    prime_all: bool = false, "--prime-all", Kind::Flag;
    /// --prime-all with every fluid input box filled to the top
    prime_full: bool = false, "--prime-full", Kind::Flag;
    /// every machine standing short of an ingredient gets it: 'plan' up to its planned use, 'full' as much as it takes
    feed_short: Option<String> = None, "--feed-short", Kind::OptChoice("plan", FEED_SHORT);
    /// with --feed-short plan: feed only these items and fluids
    feed_items: Option<String> = None, "--feed-items", Kind::Str;
    /// with --feed-short: stop feeding S game seconds in
    feed_stop: Option<f64> = None, "--feed-stop", Kind::Float;
    /// flow control: --pull, quotas, overflows keep an item while a machine on their belt waits for it
    flow: bool = false, "--flow", Kind::Flag;
    /// with --flow: quotas let a machine take F times its planned intake (default 1.5)
    quota_factor: Option<f64> = None, "--quota-factor", Kind::Float;
    /// with --flow: quotas count what a machine took in the last S game seconds
    quota_window: Option<f64> = None, "--quota-window", Kind::Float;
    /// with --flow: everything but quotas
    no_quotas: bool = false, "--no-quotas", Kind::Flag;
    /// with --flow: everything but pull
    no_pull: bool = false, "--no-pull", Kind::Flag;
    /// with --pull or --flow: a machine with less than N crafts' worth of an item also counts as wanting it
    pull_ahead: Option<f64> = None, "--pull-ahead", Kind::Float;
    /// with --pull or --flow: every machine keeps N crafts' worth of each ingredient (default 1)
    pull_stock: Option<f64> = None, "--pull-stock", Kind::Float;
    /// with --pull or --flow: a machine wanted only for a side product runs no faster than FACTOR times its plan
    side_cap: Option<f64> = None, "--side-cap", Kind::OptFloat(1.5);
    /// fluid overflows keep their pipes at most F full instead of 0.5
    overflow_keep: Option<f64> = None, "--overflow-keep", Kind::Float;
    /// with --flow: fluid overflows keep their pipes at most 90% full, 40% while a maker stands full
    fluid_gates: bool = false, "--fluid-gates", Kind::Flag;
    /// robot links: each provider chest holds at most N stacks
    provider_slots: Option<i64> = None, "--provider-slots", Kind::Int;
    /// a machine short of a fluid ingredient gets up to two crafts' worth from its pipes each second
    virtual_pumps: bool = false, "--virtual-pumps", Kind::Flag;
    /// a requester chest holding less than its request counts as a machine waiting for the item
    requester_demand: bool = false, "--requester-demand", Kind::Flag;
    /// with --pull or --flow: no machine runs faster than FACTOR times its plan over the last ten minutes
    rate_cap: Option<f64> = None, "--rate-cap", Kind::Float;
    /// with --rate-cap: slow machines capped over the time three planned crafts take
    cap_slow: bool = false, "--cap-slow", Kind::Flag;
    /// with --rate-cap: a machine at its cap keeps running for a user behind its plan
    cap_fill: bool = false, "--cap-fill", Kind::Flag;
    /// every machine is held to FACTOR times its planned rate, as a meter would
    meter: Option<f64> = None, "--meter", Kind::Float;
    /// meters at the rates of a plan with margins (a caps file)
    meter_file: Option<String> = None, "--meter-file", Kind::Str;
    /// with --flow: items travel as through one robot network
    virtual_bots: bool = false, "--virtual-bots", Kind::Flag;
    /// with --flow: an output inserter onto a belt works only while a user on that belt is below its stock
    belt_pull: bool = false, "--belt-pull", Kind::Flag;
    /// with --meter-start: F crafts' worth for each user instead of one
    meter_start_factor: f64 = 1.0, "--meter-start-factor", Kind::Float;
    /// with --virtual-bots and a meter: a storage holding up to S seconds of each item's use
    vb_buffer: Option<f64> = None, "--vb-buffer", Kind::Float;
    /// with --virtual-bots: a machine in need is given up to N crafts' worth (default 2)
    vb_stock: Option<f64> = None, "--vb-stock", Kind::Float;
    /// robot links: a requester chest asks only while its machine is short of a craft's worth
    request_need: bool = false, "--request-need", Kind::Flag;
    /// with --request-need: at least N robot trips' worth of its link's flow
    request_trip: Option<f64> = None, "--request-trip", Kind::Float;
    /// with --virtual-bots: the smallest planned user of an item is served first
    vb_share: Option<String> = None, "--vb-share", Kind::Choice(VB_SHARE);
    /// fluids move from makers to machines in need, as --virtual-bots moves items
    vb_fluids: bool = false, "--vb-fluids", Kind::Flag;
    /// with --meter: for the first H game hours every meter runs K times faster (K:H)
    meter_fill: Option<String> = None, "--meter-fill", Kind::Str;
    /// with --meter: a machine that waits saves up to S seconds of its planned rate
    meter_bucket: Option<f64> = None, "--meter-bucket", Kind::Float;
    /// with --meter-start: count the users' own allowances too, D levels down
    meter_start_depth: i64 = 1, "--meter-start-depth", Kind::Int;
    /// with --meter-start: no meter starts with more than N crafts in hand
    meter_start_max: f64 = 1e9, "--meter-start-max", Kind::Float;
    /// with a meter: each meter starts with enough crafts in hand to give every user one craft's worth
    meter_start: bool = false, "--meter-start", Kind::Flag;
    /// the logistic robot put into roboports
    robot: Option<String> = None, "--robot", Kind::Str;
    /// a machine's exit to a provider chest works only while the network holds at most so many stacks
    provider_level: Option<f64> = None, "--provider-level", Kind::Float;
    /// a machine's output inserter toward an overflow chest works only once the machine stood full for a minute
    overflow_last: bool = false, "--overflow-last", Kind::Flag;
    /// loop starters are topped up while measuring too
    seed_through: bool = false, "--seed-through", Kind::Flag;
    /// with --void-full: a machine must stand full this many seconds before anything is deleted (30)
    void_wait: Option<i64> = None, "--void-wait", Kind::Int;
    /// overflow at the producer, by what a circuit at the machine could read
    relief: bool = false, "--relief", Kind::Flag;
    /// the overflow ports of used items are gates on a wire from the makers on their belts
    relief_gate: bool = false, "--relief-gate", Kind::Flag;
    /// --relief-gate from real parts
    relief_built: bool = false, "--relief-built", Kind::Flag;
    /// with --relief: another product counts as still wanted only while a user stands short of it
    relief_demand: bool = false, "--relief-demand", Kind::Flag;
    /// with --relief: only a product the machine was planned for counts as still wanted
    relief_main: bool = false, "--relief-main", Kind::Flag;
    /// with --carrier-kit: hand in after a machine stood S seconds short of a carrier (default 120)
    kit_after: Option<f64> = None, "--kit-after", Kind::Float;
    /// loop carriers as a player's kit: 'warmup' (default) or 'run'
    carrier_kit: Option<String> = None, "--carrier-kit", Kind::OptChoice("warmup", CARRIER_KIT);
    /// each inserter from a machine onto a belt works only while the belt holds less than K crafts' worth (default 2)
    belt_hold: Option<f64> = None, "--belt-hold", Kind::OptFloat(2.0);
    /// a maker with inserters onto several belt networks gives each its planned share (within F, default 1.2)
    out_share: Option<f64> = None, "--out-share", Kind::OptFloat(1.2);
    /// with --out-share: 'both' (default), 'strict' or 'demand'
    out_share_mode: String = "both".into(), "--out-share-mode", Kind::Choice(OUT_SHARE_MODE);
    /// with --flow: a production loop feeds itself first (S game seconds, default 1800)
    loop_first: Option<f64> = None, "--loop-first", Kind::OptFloat(1800.0);
    /// with --loop-first: a standing queue of N tiles at each of a loop's own users (default 4)
    reserve: Option<i64> = None, "--reserve", Kind::OptInt(4);
    /// reserve gates from real parts (T, default 4)
    reserve_built: Option<i64> = None, "--reserve-built", Kind::OptInt(4);
    /// a machine's own items first, from real parts
    self_exit_built: bool = false, "--self-exit-built", Kind::Flag;
    /// with --reserve: also a gate past the last user of an item its recipe gives back
    reserve_self: bool = false, "--reserve-self", Kind::Flag;
    /// with --reserve: a gate past the last user of every item on each belt
    reserve_items: bool = false, "--reserve-items", Kind::Flag;
    /// with --reserve: a gate past every user's pickup tile
    reserve_all: bool = false, "--reserve-all", Kind::Flag;
    /// with --loop-first: a loop's own user is held to its quota only for another of the loop's users
    loop_quota: bool = false, "--loop-quota", Kind::Flag;
    /// with --loop-first: users outside a loop also wait while a loop user holds less than K crafts' worth
    loop_stock: Option<f64> = None, "--loop-stock", Kind::Float;
    /// with --loop-first and --out-share: a belt where a loop user waits comes first
    loop_share: bool = false, "--loop-share", Kind::Flag;
    /// with --loop-first: fluid loops too
    loop_fluids: bool = false, "--loop-fluids", Kind::Flag;
    /// with --loop-first: an item with a user within D recipe steps of a maker is a loop item too
    loop_deep: Option<i64> = None, "--loop-deep", Kind::Int;
    /// with --loop-first: a loop's own user waits for the item while it holds less than K crafts' worth
    loop_keep: Option<f64> = None, "--loop-keep", Kind::Float;
    /// with --loop-first: outside users are held for a loop user only while that user is switched on
    loop_short_on: bool = false, "--loop-short-on", Kind::Flag;
    /// with --loop-first: an item's loop is only its users at the fewest recipe steps
    loop_tight: bool = false, "--loop-tight", Kind::Flag;
    /// with --loop-first: a loop user standing short holds only outside users that share its belts or makers
    loop_short_reach: bool = false, "--loop-short-reach", Kind::Flag;
    /// with --loop-first --loop-fluids: a fluid loop's user standing short holds the outside users regardless
    loop_fluid_strict: bool = false, "--loop-fluid-strict", Kind::Flag;
    /// a loop's starter that is also a carrier is topped up to a craft's worth while its user stands short
    seed_carrier_cut: bool = false, "--seed-carrier-cut", Kind::Flag;
    /// starters: a machine that gives back an item it takes is not topped up while its output holds some
    seed_own_wait: bool = false, "--seed-own-wait", Kind::Flag;
    /// with --relief: a machine full on a product it also takes lets that product out
    relief_own_jam: bool = false, "--relief-own-jam", Kind::Flag;
    /// with --loop-first: users other than the nearest take a loop item only while its stock is not falling
    loop_budget: bool = false, "--loop-budget", Kind::Flag;
    /// a splitter gives its output priority to the side where a user waits
    splitter_priority: bool = false, "--splitter-priority", Kind::Flag;
    /// with --out-share: a switched-off user does not count as waiting
    share_wait_on: bool = false, "--share-wait-on", Kind::Flag;
    /// with --cap-fill: the belt-fill leave ends at that many times the plan
    cap_fill_max: Option<f64> = None, "--cap-fill-max", Kind::Float;
    /// comma list of extra starter items or fluids (name or name#temperature)
    seed_add: Option<String> = None, "--seed-add", Kind::Str;
    /// with --reserve: past an underground longer than 8 tiles the pickup tile itself is the gate
    reserve_gate_near: bool = false, "--reserve-gate-near", Kind::Flag;
    /// with --loop-first and --out-share: a maker never puts a loop's item onto a belt with no user of it
    loop_dead_end: bool = false, "--loop-dead-end", Kind::Flag;
    /// with --flow: a fluid user over its quota is stopped only for a user behind on its own pipe network
    quota_fluid_net: bool = false, "--quota-fluid-net", Kind::Flag;
    /// with --relief-exits: a machine's overflow exit also takes a catalyst it gives back
    exit_catalyst: bool = false, "--exit-catalyst", Kind::Flag;
    /// with --exit-catalyst: every item the machine gives back exits at its output limit plus one craft
    exit_catalyst_all: bool = false, "--exit-catalyst-all", Kind::Flag;
    /// with --flow: no quota on a catalyst
    quota_catalyst: bool = false, "--quota-catalyst", Kind::Flag;
    /// with --loop-first: a loop belt's overflow port stays shut only for a catalyst or a carrier
    loop_port_catalyst: bool = false, "--loop-port-catalyst", Kind::Flag;
    /// with --loop-fluids: a user outside a fluid's loop takes it through Py's overflow valve
    loop_valves: bool = false, "--loop-valves", Kind::Flag;
    /// with --loop-first: as --loop-keep, counted in seconds of planned use
    loop_keep_time: Option<f64> = None, "--loop-keep-time", Kind::Float;
    /// with --loop-first: users outside a loop wait whenever a loop user stands short
    loop_strict: bool = false, "--loop-strict", Kind::Flag;
    /// fluid output ports end in Py's overflow valve and an exhaust pipe or sinkhole
    real_voids: bool = false, "--real-voids", Kind::Flag;
    /// with --flow-mod: leave every setting of the mod as it ships
    mod_defaults: bool = false, "--mod-defaults", Kind::Flag;
    /// with --flow-mod: test the player's blueprint, the exits and voids of FILE merged in
    with_built: Option<String> = None, "--with-built", Kind::Str;
    /// loop starters as a kit of known size: at most HOURS of a machine's planned use
    seed_budget: Option<f64> = None, "--seed-budget", Kind::Float;
    /// loop starters as one delivery of N crafts' worth
    seed_kit: Option<f64> = None, "--seed-kit", Kind::Float;
    /// write the flow simulator's model of the factory as built to FILE
    export_model: Option<String> = None, "--export-model", Kind::Str;
    /// write the model (to <out>/flow_sim_model.json unless given) and stop
    export_only: bool = false, "--export-only", Kind::Flag;
    /// write the test copy as built in the game to FILE as a blueprint string
    export_built: Option<String> = None, "--export-built", Kind::Str;
    /// loop starters are handed out only in the first S game seconds
    seed_stop: Option<f64> = None, "--seed-stop", Kind::Float;
    /// a loop starved of its carrier for two minutes is given it
    bootstrap: bool = false, "--bootstrap", Kind::Flag;
    /// every machine is held to FACTOR times its planned rate by a duty cycle
    duty: Option<f64> = None, "--duty", Kind::Float;
    /// with --relief: the items are let out by real parts at the machine
    relief_exits: bool = false, "--relief-exits", Kind::Flag;
    /// the factory run by flow combinators (level L1c)
    circuit: bool = false, "--circuit", Kind::Flag;
    /// with --circuit: the flow program's settings, K=V,...
    circuit_set: String = String::new(), "--circuit-set", Kind::Str;
    /// pull from real parts: deciders and enable conditions
    pull_built: bool = false, "--pull-built", Kind::Flag;
    /// the overflow ports of items the factory uses stay shut
    dead_end: bool = false, "--dead-end", Kind::Flag;
    /// virtual sinks: a machine standing with a full output has half its stuck products deleted every second
    void_full: bool = false, "--void-full", Kind::Flag;
    /// the same flow control by the factory-flow mod
    flow_mod: bool = false, "--flow-mod", Kind::Flag;
    /// production follows demand
    pull: bool = false, "--pull", Kind::Flag;
    /// steady state: a machine ahead of FACTOR (default 2) times its planned crafts waits
    governor: Option<f64> = None, "--governor", Kind::OptFloat(2.0);
    /// keep the temporary game folder (log, save)
    keep: bool = false, "--keep", Kind::Flag;
    /// logistic robots put into each roboport
    robots: i64 = 20, "--robots", Kind::Int;
    /// log flow control's pull inputs for the machine at X,Y
    debug_at: Vec<String> = Vec::new(), "--debug-at", Kind::Append;
}

/// Does [s] look like a negative number (argparse's '^-\d+$|^-\d*\.\d+$')?
fn negative_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else { return false };
    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    match rest.split_once('.') {
        Some((a, b)) => a.chars().all(|c| c.is_ascii_digit()) && !b.is_empty() && b.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// Is [s] an option string to argparse (not a value)?
fn looks_like_option(s: &str) -> bool {
    s.starts_with('-') && s != "-" && !negative_number(s) && !s.contains(' ')
}

fn parse_float(flag: &str, s: &str) -> Result<f64> {
    let t = s.trim().replace('_', "");
    t.parse::<f64>().map_err(|_| anyhow!("argument {flag}: invalid float value: '{s}'"))
}

fn parse_int(flag: &str, s: &str) -> Result<i64> {
    let t = s.trim().replace('_', "");
    t.parse::<i64>().map_err(|_| anyhow!("argument {flag}: invalid int value: '{s}'"))
}

fn choice(flag: &str, s: &str, choices: &[&str]) -> Result<String> {
    if choices.contains(&s) {
        Ok(s.to_string())
    } else {
        let list: Vec<String> = choices.iter().map(|c| format!("'{c}'")).collect();
        bail!("argument {flag}: invalid choice: '{s}' (choose from {})", list.join(", "))
    }
}

/// The option an argument names: exact, or a unique prefix (argparse's abbreviations).
fn resolve(name: &str) -> Result<(&'static str, Kind)> {
    if let Some(&(f, k)) = SPECS.iter().find(|(f, _)| *f == name) {
        return Ok((f, k));
    }
    let hits: Vec<&(&str, Kind)> = SPECS.iter().filter(|(f, _)| f.starts_with(name)).collect();
    match hits.len() {
        1 => Ok((hits[0].0, hits[0].1)),
        0 => bail!("unrecognized arguments: {name}"),
        _ => bail!(
            "ambiguous option: {name} could match {}",
            hits.iter().map(|(f, _)| *f).collect::<Vec<_>>().join(", ")
        ),
    }
}

impl Options {
    /// Options from verify.py's command line (without the program name): the positionals (verify.py has one, the
    /// target) and the options.
    pub fn parse_args<S: AsRef<str>>(args: &[S]) -> Result<(Vec<String>, Options)> {
        let mut o = Options::default();
        let pos = o.apply(args)?;
        Ok((pos, o))
    }

    /// Options from a list of flags only (a level's, a run's extra flags).
    pub fn from_flags<S: AsRef<str>>(flags: &[S]) -> Result<Options> {
        let (pos, o) = Options::parse_args(flags)?;
        if !pos.is_empty() {
            bail!("unrecognized arguments: {}", pos.join(" "));
        }
        Ok(o)
    }

    /// Applies [args] on top of these options; returns the positionals.
    pub fn apply<S: AsRef<str>>(&mut self, args: &[S]) -> Result<Vec<String>> {
        let args: Vec<&str> = args.iter().map(|a| a.as_ref()).collect();
        let mut pos = vec![];
        let mut i = 0;
        let mut only_positionals = false;
        while i < args.len() {
            let a = args[i];
            i += 1;
            if only_positionals || !looks_like_option(a) {
                pos.push(a.to_string());
                continue;
            }
            if a == "--" {
                only_positionals = true;
                continue;
            }
            let (name, explicit) = match a.split_once('=') {
                Some((n, v)) if a.starts_with("--") => (n, Some(v.to_string())),
                _ => (a, None),
            };
            let (flag, kind) = resolve(name)?;
            // The one value an option takes: given with '=', or the next argument.
            let take = |i: &mut usize| -> Result<String> {
                if let Some(v) = &explicit {
                    return Ok(v.clone());
                }
                match args.get(*i) {
                    Some(v) if !looks_like_option(v) => {
                        *i += 1;
                        Ok(v.to_string())
                    }
                    _ => bail!("argument {flag}: expected one argument"),
                }
            };
            // An optional value: given with '=', or the next argument unless it is an option.
            let optional = |i: &mut usize| -> Option<String> {
                if let Some(v) = &explicit {
                    return Some(v.clone());
                }
                match args.get(*i) {
                    Some(v) if !looks_like_option(v) => {
                        *i += 1;
                        Some(v.to_string())
                    }
                    _ => None,
                }
            };
            let v = match kind {
                Kind::Flag => {
                    if let Some(e) = &explicit {
                        bail!("argument {flag}: ignored explicit argument '{e}'");
                    }
                    Val::Bool(true)
                }
                Kind::Float => Val::Float(parse_float(flag, &take(&mut i)?)?),
                Kind::Int => Val::Int(parse_int(flag, &take(&mut i)?)?),
                Kind::Str | Kind::Append => Val::Str(take(&mut i)?),
                Kind::Choice(cs) => Val::Str(choice(flag, &take(&mut i)?, cs)?),
                Kind::OptFloat(c) => match optional(&mut i) {
                    Some(s) => Val::Float(parse_float(flag, &s)?),
                    None => Val::Float(c),
                },
                Kind::OptInt(c) => match optional(&mut i) {
                    Some(s) => Val::Int(parse_int(flag, &s)?),
                    None => Val::Int(c),
                },
                Kind::OptChoice(c, cs) => match optional(&mut i) {
                    Some(s) => Val::Str(choice(flag, &s, cs)?),
                    None => Val::Str(c.to_string()),
                },
            };
            self.assign(flag, v);
        }
        Ok(pos)
    }

    /// Every option verify.py has, as written on its command line.
    pub fn flag_names() -> Vec<&'static str> {
        SPECS.iter().map(|(f, _)| *f).collect()
    }

    /// Every option as a form shows it (the UI's start panel for the sim and check phases), in the order above.
    pub fn specs() -> Vec<Spec> {
        let defaults = Options::default().to_json();
        SPECS
            .iter()
            .zip(DOCS)
            .map(|(&(flag, kind), &(field, doc))| {
                let (kind_name, konst, choices): (&str, Value, &[&str]) = match kind {
                    Kind::Flag => ("flag", Value::Null, &[]),
                    Kind::Float => ("float", Value::Null, &[]),
                    Kind::Int => ("int", Value::Null, &[]),
                    Kind::Str => ("str", Value::Null, &[]),
                    Kind::OptFloat(c) => ("opt_float", json!(c), &[]),
                    Kind::OptInt(c) => ("opt_int", json!(c), &[]),
                    Kind::OptChoice(c, cs) => ("opt_choice", json!(c), cs),
                    Kind::Choice(cs) => ("choice", Value::Null, cs),
                    Kind::Append => ("append", Value::Null, &[]),
                };
                Spec {
                    flag,
                    field,
                    kind: kind_name,
                    konst,
                    choices: choices.to_vec(),
                    help: doc.iter().map(|l| l.trim()).collect::<Vec<_>>().join(" "),
                    default: defaults.get(field).cloned().unwrap_or(Value::Null),
                    group: group_of(flag),
                }
            })
            .collect()
    }
}

/// An option as a form shows it: how it is written, what it takes, its default and help, and its group.
#[derive(Clone, Debug, Serialize)]
pub struct Spec {
    /// As written on the command line ("--measure").
    pub flag: &'static str,
    /// The field of [Options] (and the key of [Options::to_json]).
    pub field: &'static str,
    /// flag (no value), float, int, str, choice (one of `choices`), opt_float / opt_int / opt_choice (a value or
    /// none, which means `const`), append (given more than once).
    pub kind: &'static str,
    /// What an opt_ kind means without a value.
    #[serde(rename = "const", skip_serializing_if = "Value::is_null")]
    pub konst: Value,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<&'static str>,
    pub help: String,
    /// Its value when not given (null: none).
    pub default: Value,
    /// Its group (one of [GROUPS]).
    pub group: &'static str,
}

/// The groups of options, in the order a form shows them: (id, title).
pub const GROUPS: &[(&str, &str)] = &[
    ("run", "Run"),
    ("start", "Warm start and loop starters"),
    ("exits", "Overflows, exits and voids"),
    ("built", "Flow control from real parts (L1, L1c)"),
    ("rules", "Flow rules by script or the mod (L2, L3)"),
    ("help", "Feeding, meters and robots (L4, L5)"),
    ("game", "The game run itself"),
];

/// The group an option is shown in ([GROUPS]).
fn group_of(flag: &str) -> &'static str {
    let f = flag.trim_start_matches('-');
    match f {
        "warmup" | "measure" | "history-s" | "tolerance" | "input-cap" | "uncapped" => "run",
        "speed" | "timeout" | "checkpoint-min" | "resume" | "keep" | "dump" | "machines" | "belts" | "mods"
        | "no-space-age" | "job" | "ports" | "export-model" | "export-only" | "export-built" | "debug-at" => "game",
        "prime-all" | "prime-full" | "carrier-kit" | "kit-after" | "bootstrap" => "start",
        "real-voids" | "dead-end" | "overflow-keep" | "overflow-last" | "void-full" | "void-wait" | "fluid-gates"
        | "virtual-pumps" | "exit-catalyst" | "exit-catalyst-all" => "exits",
        "pull-built" | "self-exit-built" | "reserve-built" | "reserve-self" | "reserve-items" | "reserve-all"
        | "reserve-gate-near" | "circuit" | "circuit-set" => "built",
        "feed-short" | "feed-items" | "feed-stop" | "duty" | "virtual-bots" | "requester-demand" | "robot"
        | "robots" => "help",
        _ if f.starts_with("seed-") => "start",
        _ if f.starts_with("relief") => "exits",
        _ if f.starts_with("meter")
            || f.starts_with("vb-")
            || f.starts_with("request")
            || f.starts_with("provider") =>
        {
            "help"
        }
        _ => "rules",
    }
}

/// launch.py FAIR: what every level from L3 down gets (a warm start, the carrier kit, starters in the first two hours,
/// real voids and overflow exits).
/// (--exit-catalyst from 2026-11-27 19:00: a built overflow exit takes a catalyst too once the machine's input holds
/// its share and its output stands at the limit; Py logistic science's two mukmoux renders jammed on their speakers.)
pub const FAIR: &[&str] = &[
    "--prime-all",
    "--carrier-kit",
    "--seed-stop",
    "7200",
    "--real-voids",
    "--relief",
    "--relief-exits",
    "--exit-catalyst",
];

/// launch.py RULES: the check's flow rules by script (the rule set that passes logistic science).
pub const RULES: &[&str] = &[
    "--flow",
    "--quota-window",
    "1800",
    "--loop-first",
    "--out-share",
    "--rate-cap",
    "2",
    "--cap-slow",
    "--cap-fill",
    "--loop-stock",
    "2",
    "--reserve",
    "4",
    "--loop-keep",
    "2",
    "--loop-share",
    "--loop-fluids",
    "--loop-keep-time",
    "3600",
    "--quota-catalyst",
    "--loop-short-on",
    "--loop-short-reach",
    "--loop-dead-end",
    "--seed-carrier-cut",
    "--share-wait-on",
    "--seed-own-wait",
    "--relief-own-jam",
    "--splitter-priority",
];

/// A help level (launch.py LEVELS): its flags and the warm-up and measuring time it runs with unless told otherwise.
#[derive(Clone, Debug, PartialEq)]
pub struct Level {
    pub name: &'static str,
    pub label: &'static str,
    pub flags: Vec<String>,
    pub warmup_s: i64,
    pub measure_s: i64,
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// FAIR without the starters' stop (levels with starters all along).
fn fair_starters() -> Vec<String> {
    FAIR.iter().filter(|f| !matches!(**f, "--seed-stop" | "7200")).map(|s| s.to_string()).collect()
}

impl Level {
    /// The levels in launch.py's order. Levels go from the most help to none (docs/CAMPAIGN_CONTEXT.md):
    ///
    /// ```text
    /// L5 fed      every lack fed, every jam deleted: can the layout run at all
    /// L4 ideal    ideal transport (virtual robots, fluids too), every machine metered to its plan, surplus deleted
    /// L3 rules    belts as built; the check's flow rules by script (the rule set that passes logistic science)
    /// L2 mod      the same rules run by the factory-flow mod, as a player would install it
    /// L1 built    real parts only: overflow exits and voids built in game, pull from deciders on wires (no script rules)
    /// L0 plain    the blueprint as built, a warm start and loop starters during the warm-up, nothing else
    /// ```
    pub fn all() -> Vec<Level> {
        let mk =
            |name, label, flags: Vec<String>, warmup_s, measure_s| Level { name, label, flags, warmup_s, measure_s };
        let rules = strs(RULES);
        let cat = |parts: &[Vec<String>]| parts.concat();
        vec![
            mk("L5", "fed", strs(&["--prime-full", "--feed-short", "full", "--void-full"]), 3600, 3 * 3600),
            mk(
                "L4",
                "ideal",
                strs(&[
                    "--prime-full",
                    "--flow",
                    "--virtual-bots",
                    "--vb-fluids",
                    "--meter",
                    "1.02",
                    "--meter-start",
                    "--void-full",
                ]),
                7200,
                6 * 3600,
            ),
            // L3 with the loop starters topped up all along (--seed-through, no --seed-stop): whether a science's only
            // gap under the rules is starting its loops.
            mk(
                "L3s",
                "rules+starters",
                cat(&[fair_starters(), rules.clone(), strs(&["--seed-through"])]),
                7200,
                10 * 3600,
            ),
            // The mod with starters all along (from 2026-11-27 21:40): logistic under the mod (logi_L2d) ran ahead of
            // plan until its starters stopped at hour 2, then its mukmoux bones loop drained by hour 3.5: what passed
            // the loop's own users while they stood full (250 saps, 148 bones, 46 mukmoux) lay backed up in dead-end
            // stretches before outside users the mod had switched off, out of the loop's reach, and nothing outside
            // the loop restarts it.
            mk(
                "L2s",
                "mod+starters",
                cat(&[fair_starters(), strs(&["--flow-mod"]), rules[1..].to_vec(), strs(&["--seed-through"])]),
                7200,
                10 * 3600,
            ),
            mk("L3", "rules", cat(&[strs(FAIR), rules.clone()]), 7200, 22 * 3600),
            mk("L2", "mod", cat(&[strs(FAIR), strs(&["--flow-mod"]), rules[1..].to_vec()]), 7200, 22 * 3600),
            // Real parts only: overflow exits, voids and pull built from deciders and enable conditions; no script
            // flow rules. (Until 2026-11-27 04:30 L1 was FAIR + --flow --no-pull --pull-built, whose quotas and gates
            // are the check's script: those runs are kept as level L1f.) From 2026-11-27 05:50 also reserve gates from
            // real parts past the last user of a loop's items and of items a machine gives back; gates on every item
            // (--reserve-items) locked py-1 from the start (py1_L1b). From 06:34 also --self-exit-built: an exit
            // carrying an item a machine gives back works only while it holds two crafts' worth (py-1's moss farm
            // lost half its coarse to the port belt until that backed up).
            mk(
                "L1",
                "built",
                cat(&[strs(FAIR), strs(&["--pull-built", "--self-exit-built", "--reserve-built", "--reserve-self"])]),
                7200,
                22 * 3600,
            ),
            // L1c (phase 2, from 2026-11-29): real parts, the factory run by flow combinators (mods/flow-combinator):
            // one beside each machine runs the flow program on its wires (the machine's own red network, the bus over
            // the poles).
            mk("L1c", "circuit", cat(&[strs(FAIR), strs(&["--circuit"])]), 7200, 10 * 3600),
            // Built parts with starters all along (from 2026-11-28 00:00): logistic at L1 (logi_L1f, with every fix of
            // the 27th) stood by hour 1 for good: its mukmoux food takes tin only from the hot-air casters, whose
            // molten tin waits on sintered tin, lime, coke, filtration media, nanofibrils, xyhiphoe cubs, blood meal
            // and the blood of the mukmoux render, so the loop is one cycle of some 15 recipes that two hours of
            // starters never closed.
            mk(
                "L1s",
                "built+starters",
                cat(&[
                    fair_starters(),
                    strs(&["--pull-built", "--self-exit-built", "--reserve-built", "--reserve-self", "--seed-through"]),
                ]),
                7200,
                10 * 3600,
            ),
            mk("L0", "plain", strs(&["--prime-all"]), 7200, 22 * 3600),
        ]
    }

    /// What the level gives (the table at [Level::all]).
    pub fn about(&self) -> &'static str {
        match self.name {
            "L5" => "every lack fed, every jam deleted: can the layout run at all",
            "L4" => "ideal transport (virtual robots, fluids too), every machine metered to its plan, surplus deleted",
            "L3s" => "L3 with the loop starters topped up all along",
            "L2s" => "L2 with the loop starters topped up all along",
            "L3" => "belts as built; the check's flow rules by script",
            "L2" => "the same rules run by the factory-flow mod, as a player would install it",
            "L1" => "real parts only: overflow exits and voids built, pull from deciders on wires",
            "L1c" => "real parts, the factory run by flow combinators (one beside each machine)",
            "L1s" => "L1 with the loop starters topped up all along",
            "L0" => "the blueprint as built, a warm start and loop starters during the warm-up, nothing else",
            _ => "",
        }
    }

    /// The level for a form: its name, label, what it gives, its flags, and every option's value under it.
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "label": self.label,
            "about": self.about(),
            "flags": self.flags,
            "values": self.options().to_json(),
        })
    }

    /// The level named [name] ("L1c").
    pub fn parse(name: &str) -> Result<Level> {
        Level::all().into_iter().find(|l| l.name == name).ok_or_else(|| {
            anyhow!("no level {name} (levels: {})", Level::all().iter().map(|l| l.name).collect::<Vec<_>>().join(", "))
        })
    }

    /// launch.py flags_for: the level's flags, its warm-up and measuring time unless [extra] gives them, then [extra].
    pub fn flags_for<S: AsRef<str>>(&self, extra: &[S]) -> Vec<String> {
        let extra: Vec<String> = extra.iter().map(|s| s.as_ref().to_string()).collect();
        let mut f = self.flags.clone();
        if !extra.iter().any(|e| e == "--warmup") {
            f.extend(["--warmup".to_string(), self.warmup_s.to_string()]);
        }
        if !extra.iter().any(|e| e == "--measure") {
            f.extend(["--measure".to_string(), self.measure_s.to_string()]);
        }
        f.extend(extra);
        f
    }

    /// The level's options, with its warm-up and measuring time.
    pub fn options(&self) -> Options {
        Options::from_flags(&self.flags_for::<&str>(&[])).expect("a level's flags parse")
    }

    /// The level's options with [extra] flags after its own (as launch.py starts a run).
    pub fn options_with<S: AsRef<str>>(&self, extra: &[S]) -> Result<Options> {
        Options::from_flags(&self.flags_for(extra))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_job_knows_every_level() {
        let names: Vec<&str> = Level::all().iter().map(|l| l.name).collect();
        assert_eq!(names, fo_core::config::HELP_LEVELS);
    }

    #[test]
    fn history_goes_into_the_params_only_when_set() {
        assert_eq!(Options::parse_args::<&str>(&[]).unwrap().1.history_s, 0.0);
        assert_eq!(Options::parse_args(&["--history-s", "60"]).unwrap().1.history_s, 60.0);
    }

    #[test]
    fn parses_as_argparse() {
        let (pos, o) = Options::parse_args(&[
            "out",
            "--warmup",
            "60",
            "--side-cap",
            "--meas=90",
            "--feed-short",
            "--debug-at",
            "1,2",
            "--debug-at",
            "3,4",
            "--reserve",
            "--loop-first",
            "900",
            "--feed-stop",
            "-5",
        ])
        .unwrap();
        assert_eq!(pos, vec!["out"]);
        assert_eq!((o.warmup, o.measure, o.side_cap), (PyNum::Float(60.0), PyNum::Float(90.0), Some(1.5)));
        assert_eq!((Options::default().warmup, Options::default().speed), (PyNum::Int(300), PyNum::Int(1000)));
        assert_eq!(o.feed_short.as_deref(), Some("plan"));
        assert_eq!(o.debug_at, vec!["1,2", "3,4"]);
        assert_eq!((o.reserve, o.loop_first, o.feed_stop), (Some(4), Some(900.0), Some(-5.0)));
        assert!(Options::parse_args(&["--loop"]).is_err()); // ambiguous
        assert!(Options::parse_args(&["--carrier-kit", "x"]).is_err());
        assert!(Options::parse_args(&["--warmup"]).is_err());
    }

    #[test]
    fn every_option_has_a_spec_with_help_and_a_known_group() {
        let specs = Options::specs();
        assert_eq!(specs.len(), Options::flag_names().len());
        let groups: Vec<&str> = GROUPS.iter().map(|g| g.0).collect();
        for s in &specs {
            assert!(!s.help.is_empty(), "{} has no help", s.flag);
            assert!(groups.contains(&s.group), "{} in {}", s.flag, s.group);
        }
        let m = specs.iter().find(|s| s.flag == "--measure").unwrap();
        assert_eq!((m.field, m.kind, m.default.clone(), m.group), ("measure", "float", json!(300), "run"));
        let side = specs.iter().find(|s| s.flag == "--side-cap").unwrap();
        assert_eq!((side.kind, side.konst.clone(), side.default.clone()), ("opt_float", json!(1.5), Value::Null));
        let carrier = specs.iter().find(|s| s.flag == "--carrier-kit").unwrap();
        assert_eq!((carrier.group, carrier.choices.clone()), ("start", vec!["warmup", "run"]));
        assert_eq!(specs.iter().find(|s| s.flag == "--seed-stop").unwrap().group, "start");
        assert_eq!(specs.iter().find(|s| s.flag == "--relief-built").unwrap().group, "exits");
        assert_eq!(specs.iter().find(|s| s.flag == "--meter-start").unwrap().group, "help");
        assert_eq!(specs.iter().find(|s| s.flag == "--loop-first").unwrap().group, "rules");
        // A level's values: its flags on, its times.
        let l1 = Level::parse("L1").unwrap().to_json();
        let v = &l1["values"];
        assert_eq!(
            (v["pull_built"].clone(), v["measure"].clone(), v["seed_stop"].clone()),
            (json!(true), json!(79200.0), json!(7200.0))
        );
        assert_eq!(v["circuit"], json!(false));
        assert!(Level::all().iter().all(|l| !l.about().is_empty()));
    }

    #[test]
    fn levels() {
        let l = Level::parse("L1c").unwrap();
        let o = l.options();
        assert!(o.circuit && o.prime_all && o.relief_exits && o.real_voids);
        assert_eq!((o.warmup.f(), o.measure.f(), o.seed_stop), (7200.0, 36000.0, Some(7200.0)));
        assert_eq!(o.carrier_kit.as_deref(), Some("warmup"));
        let l2 = Level::parse("L2").unwrap().options();
        assert!(l2.flow_mod && !l2.flow && l2.loop_first == Some(1800.0));
        let o = Level::parse("L5").unwrap().options_with(&["--warmup", "60", "--measure", "60"]).unwrap();
        assert_eq!((o.warmup.f(), o.measure.f()), (60.0, 60.0));
        assert!(Level::parse("L9").is_err());
    }
}
