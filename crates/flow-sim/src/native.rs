//! The flow program (tools/flow-combinator/programs/flow.lua) in Rust, for speed (`--native`): the Lua cells took
//! about two thirds of a run (52 of 79 s for logistic's first game hour). Same rules, same order, same arithmetic
//! (f64; Lua's floor and modulo; outputs rounded as the driver rounds them), so that a seed gives the same run as the
//! Lua program: check with `--native` against the default on a few seeds after any change to either. flow.lua stays
//! the reference (the game runs it); a rule added there must be added here too, or runs with `--native` differ.

use crate::sim::*;
use crate::world::*;
use serde_json::Value;
use std::collections::VecDeque;

const F10: f64 = 1024.0;

#[inline]
fn lmod(a: f64, b: f64) -> f64 {
    a - (a / b).floor() * b
}

/// made_since: crafts since `sec` seconds ago (the newest entry at least that old, else the oldest) and the span.
#[inline]
fn ms(h: &VecDeque<(f64, f64)>, tick: f64, crafts: f64, sec: f64) -> (f64, f64) {
    let mut from = h[0];
    for i in (0..h.len()).rev() {
        if tick - h[i].0 >= sec * 60.0 {
            from = h[i];
            break;
        }
    }
    (crafts - from.1, (tick - from.0) / 60.0)
}

#[inline]
fn field(v: f64, i: i32) -> f64 {
    lmod((v / F10.powi(i)).floor(), F10)
}

fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => true,
    }
}

fn is_true(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Bool(true)))
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_f64())
}

/// A Lua list from JSON: an array, or an object (empty, or with numeric keys from an array with holes).
fn list(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => {
            let mut kv: Vec<(i64, &Value)> =
                o.iter().filter_map(|(k, x)| k.parse::<i64>().ok().map(|i| (i, x))).collect();
            kv.sort_by_key(|x| x.0);
            kv.into_iter().map(|x| x.1).collect()
        }
        _ => vec![],
    }
}

fn s(v: Option<&Value>) -> Option<String> {
    v.and_then(|x| x.as_str()).map(|x| x.to_string())
}

/// What decided a run (mem.why).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Why {
    Idle,
    Target,
    Free,
    Wait(u16),
    Hand(u16),
    Push(u16),
    Gain(u16),
    FreeKeep,
    Busy,
    Cap,
    ByCap,
    LoopOutCap,
    TargetCap,
    Loop(u16),
    Quota(u16),
}

/// A green key: its place among the cell's green reads (None: not read, always 0) and its output slot.
#[derive(Clone, Copy)]
struct GK {
    rd: Option<u32>,
    out: u32,
}

struct Ing {
    k: String,
    rd: Option<u32>,
    fluid: bool,
    item: bool,
    amt: Option<f64>,
    take: Option<f64>,
    fuel: bool,
    given: bool,
    loop_in: bool,
    loop_out: bool,
    ch: Vec<GK>,
    agg: Option<GK>,
    ins: Vec<u32>,
    /// Its key's red output slot (relief_keep_catalyst).
    rout: u32,
}

struct Out {
    ch: Option<GK>,
    ins: Vec<u32>,
    only: bool,
    exit: bool,
    port: Option<u32>,
    share: Option<f64>,
    cnt: Option<Option<u32>>,
    lp: bool,
}

struct Prod {
    k: String,
    rd: Option<u32>,
    item: bool,
    fluid: bool,
    limit: f64,
    used: bool,
    main: bool,
    back: Option<f64>,
    agg: Option<GK>,
    catalyst: bool,
    listen: bool,
    burnt: bool,
    outs: Vec<Out>,
    hands: Vec<GK>,
    /// share_hands: the share of what it hands straight to machines beside it, and the amount a craft gives
    hshare: Option<f64>,
    hamt: f64,
    rout: u32,
    /// The share state's key: products with one key share it (mem.sh[q.k]).
    shk: u32,
}

#[derive(Clone, Copy, Default)]
struct ShareSt {
    seen: f64,
    bal: f64,
    moved: f64,
    held: Option<bool>,
}

#[derive(Default)]
pub struct Mem {
    pub on: Option<bool>,
    t0: Option<f64>,
    hist: VecDeque<(f64, f64)>,
    fb: Option<f64>,
    full_since: Option<f64>,
    sh: HashMap<u32, HashMap<usize, ShareSt>>,
    /// Since when each ingredient (by index) is held for its loop (loop_hold_s).
    lh: HashMap<usize, f64>,
    pub why: Option<Why>,
}

pub struct Flow {
    // params
    go: u32,
    w_rd: Option<u32>,
    pub f_key: String,
    target: bool,
    free: bool,
    none_used: bool,
    crafts: Option<f64>,
    stock: Option<f64>,
    ahead: Option<f64>,
    rate_cap: Option<f64>,
    busy_free: Option<f64>,
    util: Option<f64>,
    slack: f64,
    fill: bool,
    quota_factor: Option<f64>,
    quota_window: f64,
    loop_window: f64,
    loop_keep: Option<f64>,
    fb_ticks: f64,
    fb_cap: Option<f64>,
    fb_cap_after: f64,
    fill_cap_main: f64,
    fill_cap_after: Option<f64>,
    fill_cap: Option<f64>,
    byproduct_cap: Option<f64>,
    loop_out_cap: Option<f64>,
    target_cap: Option<f64>,
    target_cap_slack: f64,
    loop_hold_s: Option<f64>,
    relief_keep_s: f64,
    cap_slow: bool,
    cap_n: Option<f64>,
    behind_slow: bool,
    loop_quiet: bool,
    quota_hold: bool,
    catalyst_fill: bool,
    quota_fluid_off: bool,
    loop_keep_first: bool,
    loop_keep_short: bool,
    gain_keep: bool,
    gain_keep_fluid: bool,
    free_keep: bool,
    loop_out_one: bool,
    loop_out_short: bool,
    loop_fluid_off: bool,
    loop_route: bool,
    share_strict: bool,
    share_hands: bool,
    relief_keep: bool,
    relief_keep_catalyst: bool,
    ings: Vec<Ing>,
    prods: Vec<Prod>,
    keep: f64,
    step: f64,
    // output slots
    pub red_slots: Vec<(String, Sig)>,
    pub green_slots: Vec<(String, Sig)>,
    pub mem: Mem,
    // per-run scratch
    rout: Vec<f64>,
    rtouch: Vec<u32>,
    gout: Vec<f64>,
    gtouch: Vec<u32>,
}

struct Slots<'a> {
    w: &'a mut World,
    map: HashMap<String, u32>,
    v: Vec<(String, Sig)>,
}

impl<'a> Slots<'a> {
    fn get(&mut self, k: &str) -> u32 {
        if let Some(&i) = self.map.get(k) {
            return i;
        }
        let i = self.v.len() as u32;
        let sg = self.w.sig.id(k);
        self.v.push((k.to_string(), sg));
        self.map.insert(k.to_string(), i);
        i
    }
}

impl Flow {
    /// The program for a cell with these params and read lists (red, green: keys in order), or None when the params
    /// hold something this port does not handle (the cell then runs in Lua).
    pub fn new(w: &mut World, p: &Value, reds: &[String], greens: &[String]) -> Option<Flow> {
        let mut rmap: HashMap<String, u32> = HashMap::default();
        for (i, k) in reds.iter().enumerate() {
            rmap.insert(k.clone(), i as u32);
        }
        let mut gmap: HashMap<String, u32> = HashMap::default();
        for (i, k) in greens.iter().enumerate() {
            gmap.insert(k.clone(), i as u32);
        }
        let mut red_slots = Slots { w, map: HashMap::default(), v: vec![] };
        let go = red_slots.get(&s(p.get("go"))?);
        let w_rd = s(p.get("W")).and_then(|k| rmap.get(&k).copied());
        let f_key = s(p.get("F"))?;
        // (the red outputs first: go, then the keys below; the green ones after, in a second table)
        let mut gslots: Vec<(String, Sig)> = vec![];
        let mut gslot_map: HashMap<String, u32> = HashMap::default();
        let mut gk = |k: &str, w: &mut World| -> GK {
            let out = if let Some(&i) = gslot_map.get(k) {
                i
            } else {
                let i = gslots.len() as u32;
                gslots.push((k.to_string(), w.sig.id(k)));
                gslot_map.insert(k.to_string(), i);
                i
            };
            GK { rd: gmap.get(k).copied(), out }
        };
        let mut ings = vec![];
        for g in list(p.get("ings")) {
            let k = s(g.get("k"))?;
            let mut ch = vec![];
            for c in list(g.get("ch")) {
                ch.push(gk(c.as_str()?, red_slots.w));
            }
            let agg = match s(g.get("agg")) {
                Some(a) => Some(gk(&a, red_slots.w)),
                None => None,
            };
            let mut ins = vec![];
            for x in list(g.get("ins")) {
                ins.push(red_slots.get(x.as_str()?));
            }
            let rout = red_slots.get(&k);
            ings.push(Ing {
                rd: rmap.get(&k).copied(),
                fluid: k.starts_with("fluid/"),
                item: k.starts_with("item/"),
                amt: num(g.get("amt")),
                take: num(g.get("take")),
                fuel: truthy(g.get("fuel")),
                given: truthy(g.get("given")),
                loop_in: truthy(g.get("loop_in")),
                loop_out: truthy(g.get("loop_out")),
                ch,
                agg,
                ins,
                rout,
                k,
            });
        }
        let mut prods = vec![];
        let mut shkeys: HashMap<String, u32> = HashMap::default();
        for q in list(p.get("prods")) {
            let k = s(q.get("k"))?;
            let mut outs = vec![];
            for o in list(q.get("outs")) {
                let ch = match s(o.get("ch")) {
                    Some(c) => Some(gk(&c, red_slots.w)),
                    None => None,
                };
                let mut ins = vec![];
                for x in list(o.get("ins")) {
                    ins.push(red_slots.get(x.as_str()?));
                }
                let port = match s(o.get("port")) {
                    Some(pk) => Some(gk(&pk, red_slots.w).out),
                    None => None,
                };
                let cnt = s(o.get("cnt")).map(|c| rmap.get(&c).copied());
                outs.push(Out {
                    ch,
                    ins,
                    only: truthy(o.get("only")),
                    exit: truthy(o.get("exit")),
                    port,
                    share: num(o.get("share")).or(if truthy(o.get("share")) { Some(f64::NAN) } else { None }),
                    cnt,
                    lp: truthy(o.get("loop")),
                });
            }
            let mut hands = vec![];
            for c in list(q.get("hands")) {
                hands.push(gk(c.as_str()?, red_slots.w));
            }
            let agg = match s(q.get("agg")) {
                Some(a) => Some(gk(&a, red_slots.w)),
                None => None,
            };
            let n = shkeys.len() as u32;
            let shk = *shkeys.entry(k.clone()).or_insert(n);
            let rout = red_slots.get(&k);
            prods.push(Prod {
                rd: rmap.get(&k).copied(),
                item: k.starts_with("item/"),
                fluid: k.starts_with("fluid/"),
                limit: num(q.get("limit")).unwrap_or(f64::INFINITY),
                used: truthy(q.get("used")),
                main: truthy(q.get("main")),
                back: if truthy(q.get("back")) { num(q.get("back")) } else { None },
                agg,
                catalyst: truthy(q.get("catalyst")),
                listen: truthy(q.get("listen")),
                burnt: truthy(q.get("burnt")),
                outs,
                hands,
                hshare: num(q.get("hshare")),
                hamt: num(q.get("hamt")).unwrap_or(1.0),
                rout,
                shk,
                k,
            });
        }
        let crafts = if truthy(p.get("crafts")) { num(p.get("crafts")) } else { None };
        let quota_window = num(p.get("quota_window")).unwrap_or(1800.0);
        let loop_window = num(p.get("loop_window")).unwrap_or(1800.0);
        // History: kept for the longest window, a step for about 240 entries.
        let mut keep = quota_window.max(loop_window).max(600.0) * 60.0;
        // (long enough for the rate cap's window too: cap_n planned crafts)
        let cn = num(p.get("cap_n")).unwrap_or(3.0);
        if let Some(c) = crafts {
            if c > 0.0 && c * 600.0 < cn {
                keep = keep.max((cn / c).min(14400.0) * 60.0);
            }
        }
        for g in ings.iter() {
            if let (Some(t), Some(a)) = (g.take, g.amt) {
                if t > 0.0 && a > 0.0 && (t / a) * quota_window < 3.0 {
                    keep = keep.max((3.0 * a / t).min(14400.0) * 60.0);
                }
            }
        }
        let step = 600f64.max((keep / 240.0).ceil());
        let red_slots_v = red_slots.v;
        let nr = red_slots_v.len();
        let ng = gslots.len();
        Some(Flow {
            go,
            w_rd,
            f_key,
            target: truthy(p.get("target")),
            free: truthy(p.get("free")),
            none_used: truthy(p.get("none_used")),
            crafts,
            stock: num(p.get("stock")),
            ahead: num(p.get("ahead")),
            rate_cap: num(p.get("rate_cap")),
            busy_free: num(p.get("busy_free")),
            util: num(p.get("util")),
            slack: num(p.get("slack")).unwrap_or(3.0),
            fill: truthy(p.get("fill")),
            quota_factor: num(p.get("quota_factor")),
            quota_window,
            loop_window,
            loop_keep: num(p.get("loop_keep")),
            fb_ticks: num(p.get("fb_ticks")).unwrap_or(180.0),
            fb_cap: num(p.get("fb_cap")),
            fb_cap_after: num(p.get("fb_cap_after")).unwrap_or(0.0),
            fill_cap_main: num(p.get("fill_cap_main")).unwrap_or(0.0),
            fill_cap_after: num(p.get("fill_cap_after")),
            fill_cap: num(p.get("fill_cap")),
            byproduct_cap: num(p.get("byproduct_cap")),
            loop_out_cap: num(p.get("loop_out_cap")),
            target_cap: num(p.get("target_cap")),
            target_cap_slack: num(p.get("target_cap_slack")).unwrap_or(1.0),
            loop_hold_s: num(p.get("loop_hold_s")),
            relief_keep_s: num(p.get("relief_keep_s")).unwrap_or(60.0),
            cap_slow: !matches!(p.get("cap_slow"), Some(Value::Bool(false))),
            cap_n: num(p.get("cap_n")),
            behind_slow: is_true(p.get("behind_slow")),
            loop_quiet: is_true(p.get("loop_quiet")),
            quota_hold: is_true(p.get("quota_hold")),
            catalyst_fill: is_true(p.get("catalyst_fill")),
            quota_fluid_off: is_true(p.get("quota_fluid_off")),
            loop_keep_first: is_true(p.get("loop_keep_first")),
            loop_keep_short: is_true(p.get("loop_keep_short")),
            gain_keep: is_true(p.get("gain_keep")),
            gain_keep_fluid: is_true(p.get("gain_keep_fluid")),
            free_keep: is_true(p.get("free_keep")),
            loop_out_one: is_true(p.get("loop_out_one")),
            loop_out_short: is_true(p.get("loop_out_short")),
            loop_fluid_off: is_true(p.get("loop_fluid_off")),
            loop_route: is_true(p.get("loop_route")),
            share_strict: is_true(p.get("share_strict")),
            share_hands: is_true(p.get("share_hands")),
            relief_keep: is_true(p.get("relief_keep")),
            relief_keep_catalyst: is_true(p.get("relief_keep_catalyst")),
            ings,
            prods,
            keep,
            step,
            red_slots: red_slots_v,
            green_slots: gslots,
            mem: Mem::default(),
            rout: vec![0.0; nr],
            rtouch: vec![],
            gout: vec![0.0; ng],
            gtouch: vec![],
        })
    }

    /// The why as the Lua program writes it.
    pub fn why_str(&self, w: Why) -> String {
        match w {
            Why::Idle => "idle".into(),
            Why::Target => "target".into(),
            Why::Free => "free".into(),
            Why::Wait(i) => format!("wait {}", self.prods[i as usize].k),
            Why::Hand(i) => format!("hand {}", self.prods[i as usize].k),
            Why::Push(i) => format!("push {}", self.ings[i as usize].k),
            Why::Gain(i) => format!("gain {}", self.prods[i as usize].k),
            Why::FreeKeep => "free keep".into(),
            Why::Busy => "busy".into(),
            Why::Cap => "cap".into(),
            Why::ByCap => "by cap".into(),
            Why::LoopOutCap => "loop-out cap".into(),
            Why::TargetCap => "target cap".into(),
            Why::Loop(i) => format!("loop {}", self.ings[i as usize].k),
            Why::Quota(i) => format!("quota {}", self.ings[i as usize].k),
        }
    }

    #[inline]
    fn rset(&mut self, slot: u32, v: f64) {
        let i = slot as usize;
        if self.rout[i] == 0.0 && v != 0.0 {
            self.rtouch.push(slot);
        }
        self.rout[i] = v;
    }

    #[inline]
    fn put(&mut self, k: Option<GK>, v: f64) {
        if let Some(k) = k {
            if v != 0.0 {
                let i = k.out as usize;
                if self.gout[i] == 0.0 {
                    self.gtouch.push(k.out);
                }
                self.gout[i] += v;
            }
        }
    }

    #[inline]
    fn gset(&mut self, slot: u32, v: f64) {
        let i = slot as usize;
        if self.gout[i] == 0.0 {
            self.gtouch.push(slot);
        }
        self.gout[i] = v;
    }

    /// One run: `rv` and `gv` the values of the red and green reads (own output taken out), `crafts` the counted
    /// finished pulses. Fills `red` and `green` with (slot, value) of the nonzero outputs, rounded.
    pub fn run(
        &mut self,
        tick: f64,
        rv: &[f64],
        gv: &[f64],
        crafts: f64,
        red: &mut Vec<(u32, i64)>,
        green: &mut Vec<(u32, i64)>,
    ) {
        for &i in self.rtouch.iter() {
            self.rout[i as usize] = 0.0;
        }
        self.rtouch.clear();
        for &i in self.gtouch.iter() {
            self.gout[i as usize] = 0.0;
        }
        self.gtouch.clear();
        let rget = |i: Option<u32>| -> f64 { i.map(|i| rv[i as usize]).unwrap_or(0.0) };
        let bus = |k: Option<GK>| -> f64 { k.and_then(|k| k.rd).map(|i| gv[i as usize]).unwrap_or(0.0) };
        let working = rget(self.w_rd) > 0.0;
        let was_on = self.mem.on != Some(false);
        if self.mem.t0.is_none() {
            self.mem.t0 = Some(tick);
            self.mem.hist.clear();
        }
        let t0 = self.mem.t0.unwrap();
        // History
        {
            let h = &mut self.mem.hist;
            if h.is_empty() || tick - h.back().unwrap().0 >= self.step {
                h.push_back((tick, crafts));
            }
            while h.len() > 2 && tick - h[1].0 > self.keep {
                h.pop_front();
            }
        }
        let cp = self.crafts.unwrap_or(0.0);
        let has_cp = self.crafts.is_some_and(|c| c > 0.0);
        let mut behind = false;
        if has_cp {
            let mut bwin = 600.0;
            if self.behind_slow && cp * 600.0 < 3.0 {
                bwin = (3.0 / cp).min(14400.0);
            }
            let (made, span) = ms(&self.mem.hist, tick, crafts, bwin);
            behind = span < 60.0 || made < cp * span;
        }
        if let Some(fb) = self.mem.fb {
            if tick - fb <= self.fb_ticks {
                let mut inherit = true;
                if let Some(fc) = self.fb_cap {
                    if fc > 0.0 && has_cp && (tick - t0) / 60.0 >= self.fb_cap_after {
                        let (mut win, mut slack) = (600.0, self.slack);
                        if cp * 600.0 < 3.0 {
                            win = (3.0 / cp).min(14400.0);
                            slack = 1.0;
                        }
                        let (made, span) = ms(&self.mem.hist, tick, crafts, win);
                        if made > cp * span * fc + slack {
                            inherit = false;
                        }
                    }
                }
                if inherit {
                    behind = true;
                }
            }
        }
        let ni = self.ings.len();
        let mut short = vec![false; ni];
        let mut want = vec![false; ni];
        let mut over = vec![false; ni];
        for (j, g) in self.ings.iter().enumerate() {
            let held = rget(g.rd);
            let need = if g.fuel { 1.0 } else { g.amt.unwrap_or(f64::NAN) };
            if held < need && (was_on || self.free) && !working {
                short[j] = true;
            }
            if let Some(st) = self.stock {
                if st > 0.0 && held < st * need {
                    want[j] = true;
                }
            }
            if let Some(a) = self.ahead {
                if a > 1.0 && working && held < a * need {
                    want[j] = true;
                }
            }
            if g.loop_in {
                if let Some(lk) = self.loop_keep {
                    if lk > 0.0 && held < lk * need {
                        want[j] = true;
                    }
                }
            }
            if short[j] {
                want[j] = true;
            }
        }
        // (keys shared by two ingredients share their flags, as the Lua tables keyed by key do)
        if ni > 1 {
            for a in 0..ni {
                for b in (a + 1)..ni {
                    if self.ings[a].k == self.ings[b].k {
                        let (s2, w2) = (short[a] || short[b], want[a] || want[b]);
                        short[a] = s2;
                        short[b] = s2;
                        want[a] = w2;
                        want[b] = w2;
                    }
                }
            }
        }
        let mut full = false;
        if !working {
            for q in self.prods.iter() {
                if !q.catalyst && rget(q.rd) >= q.limit {
                    full = true;
                }
            }
        }
        if full {
            if self.mem.full_since.is_none() {
                self.mem.full_since = Some(tick);
            }
        } else {
            self.mem.full_since = None;
        }
        if let Some(qf) = self.quota_factor {
            if qf > 0.0 {
                for (j, g) in self.ings.iter().enumerate() {
                    if let Some(take) = g.take {
                        if take > 0.0 && !g.given {
                            let amt = g.amt.unwrap_or(f64::NAN);
                            let (mut win, mut qslack) = (self.quota_window, 2.0);
                            let cps = take / amt;
                            if cps * win < 3.0 {
                                win = (3.0 / cps).min(14400.0);
                                qslack = 1.0;
                            }
                            let (made, span) = ms(&self.mem.hist, tick, crafts, win);
                            if made * amt > take * span * qf + qslack * amt {
                                over[j] = true;
                            }
                        }
                    }
                }
                if ni > 1 {
                    for a in 0..ni {
                        for b in (a + 1)..ni {
                            if self.ings[a].k == self.ings[b].k && (over[a] || over[b]) {
                                over[a] = true;
                                over[b] = true;
                            }
                        }
                    }
                }
            }
        }
        // On the bus
        let loop_made = if self.ings.iter().any(|g| g.loop_in) {
            Some(ms(&self.mem.hist, tick, crafts, self.loop_window))
        } else {
            None
        };
        for j in 0..ni {
            let (agg, given, loop_out, loop_in, fluid, take, amt, fuel, rd) = {
                let g = &self.ings[j];
                (g.agg, g.given, g.loop_out, g.loop_in, g.fluid, g.take, g.amt, g.fuel, g.rd)
            };
            let quiet = self.loop_quiet && loop_out && field(bus(agg), 0) > 0.0;
            let held_q = self.quota_hold && over[j];
            let cbehind = behind || (self.catalyst_fill && given);
            if want[j] && !quiet && !held_q {
                let v = 1.0 + if short[j] && cbehind { F10 } else { 0.0 };
                for c in 0..self.ings[j].ch.len() {
                    let ck = self.ings[j].ch[c];
                    self.put(Some(ck), v);
                }
            }
            let fq = self.quota_fluid_off && fluid;
            if short[j] && !over[j] && !(loop_out && field(bus(agg), 0) > 0.0 && !fq) {
                self.put(agg, F10);
            }
            let held_g = rget(rd);
            let need = if fuel { 1.0 } else { amt.unwrap_or(f64::NAN) };
            let keep_low = self.loop_keep_first && self.loop_keep.is_some_and(|lk| lk > 0.0 && held_g < lk * need);
            // (loop_keep_short: a loop's own user holding less than its keep marks the loop short, whatever its plan:
            // py2's fish-egg breeder ran at 123% of its plan with 8-11 fish, never below plan, so the fish loop never
            // read short and its outside users (renderers 164-183% of plan) drained it at hour 8.)
            let keep_short = self.loop_keep_short && self.loop_keep.is_some_and(|lk| lk > 0.0 && held_g < lk * need);
            if loop_in && keep_short && take.is_some_and(|t| t > 0.0) {
                self.put(agg, 1.0);
            } else if loop_in && (short[j] || keep_low) && take.is_some_and(|t| t > 0.0) {
                let (made, span) = loop_made.unwrap();
                if made * amt.unwrap_or(f64::NAN) < take.unwrap() * span {
                    self.put(agg, 1.0);
                }
            }
        }
        if full {
            for qi in 0..self.prods.len() {
                let q = &self.prods[qi];
                if rget(q.rd) > 0.0 && !q.listen {
                    let chs: Vec<GK> = q.outs.iter().filter_map(|o| o.ch).chain(q.hands.iter().copied()).collect();
                    for c in chs {
                        self.put(Some(c), F10 * F10);
                    }
                }
            }
        }
        // Pull
        let mut wanted = self.target || self.free;
        let mut why: Option<Why> = if self.target {
            Some(Why::Target)
        } else if self.free {
            Some(Why::Free)
        } else {
            None
        };
        let (mut for_behind, mut for_behind_main, mut main_asked) = (false, false, false);
        for (qi, q) in self.prods.iter().enumerate() {
            for o in q.outs.iter() {
                if o.ch.is_some() {
                    let v = bus(o.ch);
                    if field(v, 0) > 0.0 && q.used {
                        wanted = true;
                        if why.is_none() {
                            why = Some(Why::Wait(qi as u16));
                        }
                        if q.main {
                            main_asked = true;
                        }
                    }
                    if field(v, 1) > 0.0 {
                        for_behind = true;
                        if q.main {
                            for_behind_main = true;
                        }
                    }
                }
            }
            for c in q.hands.iter() {
                let v = bus(Some(*c));
                if field(v, 0) > 0.0 {
                    wanted = true;
                    if why.is_none() {
                        why = Some(Why::Hand(qi as u16));
                    }
                    if q.main {
                        main_asked = true;
                    }
                }
                if field(v, 1) > 0.0 {
                    for_behind = true;
                    if q.main {
                        for_behind_main = true;
                    }
                }
            }
        }
        if !wanted {
            for (j, g) in self.ings.iter().enumerate() {
                for c in g.ch.iter() {
                    if field(bus(Some(*c)), 2) > 0.0 {
                        wanted = true;
                        if why.is_none() {
                            why = Some(Why::Push(j as u16));
                        }
                    }
                }
            }
        }
        if !wanted && (self.gain_keep || self.gain_keep_fluid) && behind {
            for (qi, q) in self.prods.iter().enumerate() {
                if q.listen && q.main && (self.gain_keep || q.fluid) {
                    wanted = true;
                    why = Some(Why::Gain(qi as u16));
                }
            }
        }
        if !wanted && self.free_keep && ni == 0 && has_cp {
            let mut kwin = 600.0;
            if cp * 600.0 < 3.0 {
                kwin = (3.0 / cp).min(14400.0);
            }
            let (made, span) = ms(&self.mem.hist, tick, crafts, kwin);
            if made < cp * span {
                wanted = true;
                why = Some(Why::FreeKeep);
            }
        }
        // (busy_free: a machine planned at that share of its speed or more keeps on, asked or not; see flow.lua)
        if !wanted {
            if let (Some(bf), Some(u)) = (self.busy_free, self.util) {
                if bf > 0.0 && u >= bf {
                    wanted = true;
                    why = Some(Why::Busy);
                }
            }
        }
        if for_behind {
            self.mem.fb = Some(tick);
        }
        if wanted && !self.target && self.rate_cap.is_some_and(|r| r > 0.0) && has_cp {
            let rc = self.rate_cap.unwrap();
            let (mut win, mut slack) = (600.0, self.slack);
            let cn = self.cap_n.unwrap_or(3.0);
            if self.cap_slow && cp * 600.0 < cn {
                win = (cn / cp).min(14400.0);
                slack = 1.0;
            }
            let (made, span) = ms(&self.mem.hist, tick, crafts, win);
            let mut fcm = self.fill_cap_main;
            let (mut fmade, mut fspan) = (made, span);
            if let Some(fca) = self.fill_cap_after {
                let since = (tick - t0) / 60.0 - fca;
                if since < 0.0 {
                    fcm = 0.0;
                } else if since < win {
                    let r = ms(&self.mem.hist, tick, crafts, since.max(60.0));
                    fmade = r.0;
                    fspan = r.1;
                }
            }
            let over_main = fcm > 0.0 && fmade > cp * fspan * fcm + slack;
            let fill = self.fill
                && ((for_behind_main && !over_main)
                    || (for_behind
                        && !for_behind_main
                        && !(self.fill_cap.is_some_and(|f| f > 0.0)
                            && made > cp * span * self.fill_cap.unwrap() + slack)));
            if made > cp * span * rc + slack && !fill {
                wanted = false;
                why = Some(Why::Cap);
            }
        }
        if wanted
            && !self.target
            && !main_asked
            && self.byproduct_cap.is_some_and(|b| b > 0.0)
            && has_cp
            && matches!(why, Some(Why::Wait(_)))
        {
            let (mut win, mut slack) = (600.0, self.slack);
            if cp * 600.0 < 3.0 {
                win = (3.0 / cp).min(14400.0);
                slack = 1.0;
            }
            let (made, span) = ms(&self.mem.hist, tick, crafts, win);
            if made > cp * span * self.byproduct_cap.unwrap() + slack {
                wanted = false;
                why = Some(Why::ByCap);
            }
        }
        if wanted
            && !self.target
            && self.loop_out_cap.is_some_and(|b| b > 0.0)
            && has_cp
            && self.ings.iter().any(|g| g.loop_out && (!self.loop_out_short || field(bus(g.agg), 0) > 0.0))
        {
            let (mut win, mut slack) = (600.0, self.slack);
            if cp * 600.0 < 3.0 {
                win = (3.0 / cp).min(14400.0);
                slack = 1.0;
            }
            let (made, span) = ms(&self.mem.hist, tick, crafts, win);
            if made > cp * span * self.loop_out_cap.unwrap() + slack {
                wanted = false;
                why = Some(Why::LoopOutCap);
            }
        }
        if self.target && self.target_cap.is_some_and(|t| t > 0.0) && has_cp {
            let (made, span) = ms(&self.mem.hist, tick, crafts, 3600.0);
            if span >= 600.0 && made > cp * span * self.target_cap.unwrap() + self.target_cap_slack {
                wanted = false;
                why = Some(Why::TargetCap);
            }
        }
        let on = wanted;
        self.mem.on = Some(on);
        self.mem.why = Some(why.unwrap_or(Why::Idle));
        if on {
            self.rset(self.go, 1.0);
        }
        let mut go_set = on;
        // Inserters bringing items
        let mut hold: Vec<u32> = vec![];
        for j in 0..ni {
            let g = &self.ings[j];
            let a = bus(g.agg);
            let mut held_back = false;
            let mut lh = g.loop_out && field(a, 0) > 0.0;
            if let Some(lhs) = self.loop_hold_s {
                if lh {
                    let since = *self.mem.lh.entry(j).or_insert(tick);
                    if tick - since > lhs * 60.0 {
                        lh = false;
                    }
                } else {
                    self.mem.lh.remove(&j);
                }
            }
            if lh {
                held_back = true;
            }
            if !held_back && over[j] && field(a, 1) > 0.0 {
                let pushed = g.ch.iter().any(|c| field(bus(Some(*c)), 2) > 0.0);
                if !pushed {
                    held_back = true;
                }
            }
            if !held_back
                && self.loop_out_one
                && g.loop_out
                && rget(g.rd) >= (if g.fuel { 1.0 } else { g.amt.unwrap_or(f64::NAN) })
            {
                held_back = true;
            }
            if held_back {
                hold.extend(g.ins.iter().copied());
            }
            if held_back && self.loop_fluid_off && g.fluid && g.loop_out && go_set {
                go_set = false;
                self.mem.on = Some(false);
                self.mem.why = Some(Why::Loop(j as u16));
            }
            if self.quota_fluid_off && g.fluid && over[j] && field(a, 1) > 0.0 && go_set {
                let pushed = g.ch.iter().any(|c| field(bus(Some(*c)), 2) > 0.0);
                if !pushed {
                    go_set = false;
                    self.mem.on = Some(false);
                    self.mem.why = Some(Why::Quota(j as u16));
                }
            }
        }
        if on && !go_set {
            self.rset(self.go, 0.0);
        }
        // Plan shares
        let mut share_hold: Vec<Option<bool>> = vec![];
        let mut sh_index: Vec<(usize, usize)> = vec![];
        for qi in 0..self.prods.len() {
            let q = &self.prods[qi];
            let grp: Vec<usize> =
                (0..q.outs.len()).filter(|&i| q.outs[i].share.is_some() && q.outs[i].cnt.is_some()).collect();
            // (params.share_hands: what it hands straight to machines beside it is a member too; see flow.lua)
            let hs = self.share_hands && q.hshare.map(|x| x > 0.0).unwrap_or(false);
            if grp.len() >= 2 || (hs && !grp.is_empty()) {
                let st = self.mem.sh.entry(q.shk).or_default();
                let mut d = 0.0;
                let mut xs: Vec<(usize, f64)> = vec![];
                for &i in grp.iter() {
                    let c = rget(q.outs[i].cnt.unwrap());
                    let s = st.entry(i + 1).or_insert(ShareSt { seen: c, bal: 0.0, moved: tick, held: None });
                    d += c - s.seen;
                    xs.push((i, c));
                }
                let (mut wait_behind_free, mut behind_free, mut wait_free) = (false, false, false);
                if hs {
                    let hst = st.entry(0).or_insert(ShareSt { seen: crafts, bal: 0.0, moved: tick, held: None });
                    let made = (crafts - hst.seen) * q.hamt;
                    hst.seen = crafts;
                    hst.bal = (hst.bal + q.hshare.unwrap() * made - (made - d)).min(64.0);
                    d = made;
                    let hwait = q.hands.iter().any(|c| field(bus(Some(*c)), 0) > 0.0);
                    if hwait {
                        wait_free = true;
                        if hst.bal > 0.0 {
                            wait_behind_free = true;
                        }
                    }
                    if hst.bal > 0.0 {
                        behind_free = true;
                    }
                }
                let mut flags: Vec<(bool, bool, bool)> = vec![];
                for &(i, c) in xs.iter() {
                    let o = &q.outs[i];
                    let s = st.get_mut(&(i + 1)).unwrap();
                    if c != s.seen {
                        s.moved = tick;
                    }
                    s.bal = (s.bal + o.share.unwrap() * d - (c - s.seen)).min(64.0);
                    s.seen = c;
                    let free = s.held.unwrap_or(false) || (tick - s.moved) < 300.0;
                    let wait = o.ch.is_some() && field(bus(o.ch), 0) > 0.0;
                    let (bh, ah) = (s.bal > 0.0, s.bal < -16.0);
                    if free && wait {
                        wait_free = true;
                        if bh {
                            wait_behind_free = true;
                        }
                    }
                    if free && bh {
                        behind_free = true;
                    }
                    flags.push((wait, bh, ah));
                }
                for (n, &(i, _)) in xs.iter().enumerate() {
                    let (wait, _bh, ah) = flags[n];
                    // (params.share_strict: a belt nobody waits on, ahead of its share, held even with no other
                    // belt free; belts to a port only keep the old rule. See flow.lua.)
                    let strict = self.share_strict && q.outs[i].ch.is_some();
                    let h = if wait { ah && wait_behind_free } else { wait_free || (ah && (behind_free || strict)) };
                    st.get_mut(&(i + 1)).unwrap().held = Some(h);
                    sh_index.push((qi, i));
                    share_hold.push(Some(h));
                }
            }
        }
        let share_of = |qi: usize, i: usize| -> Option<bool> {
            for (n, &(a, b)) in sh_index.iter().enumerate() {
                if a == qi && b == i {
                    return share_hold[n];
                }
            }
            None
        };
        // Inserters putting products out
        let mut gsets: Vec<u32> = vec![];
        for qi in 0..self.prods.len() {
            let q = &self.prods[qi];
            let held = rget(q.rd);
            let any_wait = q.outs.iter().any(|o| o.ch.is_some() && field(bus(o.ch), 0) > 0.0);
            let mut loop_first = false;
            if self.loop_route && q.agg.is_some() && field(bus(q.agg), 0) > 0.0 {
                loop_first = q.outs.iter().any(|o| o.lp && o.ch.is_some() && field(bus(o.ch), 0) > 0.0);
            }
            for (i, o) in q.outs.iter().enumerate() {
                if o.only && loop_first && !o.lp {
                    hold.extend(o.ins.iter().copied());
                }
                if o.only {
                    match share_of(qi, i) {
                        Some(h) => {
                            if h {
                                hold.extend(o.ins.iter().copied());
                            }
                        }
                        None => {
                            if any_wait && o.ch.is_some() && field(bus(o.ch), 0) == 0.0 {
                                hold.extend(o.ins.iter().copied());
                            }
                        }
                    }
                    if o.ch.is_none() && !q.burnt && held < q.limit && q.used {
                        hold.extend(o.ins.iter().copied());
                    }
                    if let Some(b) = q.back {
                        if o.exit && held < 2.0 * b {
                            hold.extend(o.ins.iter().copied());
                        }
                    }
                }
                if let Some(port) = o.port {
                    if held >= q.limit {
                        for (q2i, q2) in self.prods.iter().enumerate() {
                            if q2i != qi && q2.used && rget(q2.rd) < q2.limit {
                                let asked = q2.outs.iter().any(|o2| o2.ch.is_some() && field(bus(o2.ch), 0) > 0.0)
                                    || q2.hands.iter().any(|c| field(bus(Some(*c)), 0) > 0.0);
                                if asked {
                                    gsets.push(port);
                                }
                            }
                        }
                        if self.none_used {
                            gsets.push(port);
                        }
                    }
                }
            }
        }
        for port in gsets {
            self.gset(port, 1.0);
        }
        // Relief exits keep what a user waits for
        let stuck = self.mem.full_since.is_some_and(|f| tick - f > self.relief_keep_s * 60.0);
        if self.relief_keep && !stuck {
            let mut adds: Vec<u32> = vec![];
            for q in self.prods.iter() {
                if q.item && !q.listen {
                    let asked = q.outs.iter().any(|o| o.ch.is_some() && field(bus(o.ch), 0) > 0.0)
                        || q.hands.iter().any(|c| field(bus(Some(*c)), 0) > 0.0);
                    if asked {
                        adds.push(q.rout);
                    }
                }
            }
            if self.relief_keep_catalyst {
                for g in self.ings.iter() {
                    if g.given && g.item {
                        adds.push(g.rout);
                    }
                }
            }
            for slot in adds {
                let v = self.rout[slot as usize] - 100000.0;
                self.rset(slot, v);
            }
        }
        for s in hold {
            self.rset(s, 1.0);
        }
        red.clear();
        green.clear();
        for &i in self.rtouch.iter() {
            let x = (self.rout[i as usize] + 0.5).floor();
            if x != 0.0 && !red.iter().any(|r| r.0 == i) {
                red.push((i, x as i64));
            }
        }
        for &i in self.gtouch.iter() {
            let x = (self.gout[i as usize] + 0.5).floor();
            if x != 0.0 && !green.iter().any(|g| g.0 == i) {
                green.push((i, x as i64));
            }
        }
    }
}
