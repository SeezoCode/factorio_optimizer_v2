//! Flow combinators: their programs (tools/flow-combinator/programs/*.lua) run unchanged in Lua 5.2, as the mod runs
//! them (tools/flow-combinator/control.lua): every PERIOD ticks in the combinator's slot (unit % PERIOD), reading its
//! input networks (only the listed signals; its own output taken out where an input and the output of a colour are
//! one network), counting its counted signals every tick, setting its outputs.

use crate::sim::*;
use crate::world::*;
use mlua::{Function, Lua, RegistryKey, Table, Value as LV};
use serde_json::Value;
use std::collections::HashMap;

pub const PERIOD: u64 = 30;

pub struct CellRt {
    pub comb: usize,
    pub slot: u64,
    pub ran: u64,
    pub program: Option<String>,
    pub params: RegistryKey,
    pub mem: RegistryKey,
    pub reads: Option<(Vec<(String, Sig)>, Vec<(String, Sig)>)>,
    pub counts: Vec<(String, bool, Sig)>, // key, red?, signal
    pub acc: HashMap<String, f64>,
    pub last_red: HashMap<String, i64>,
    pub last_green: HashMap<String, i64>,
    pub errors: u64,
    pub last_error: Option<String>,
}

pub struct Cells {
    /// Trace this combinator (index into World::combinators): its inputs and outputs at each run.
    pub trace: Option<usize>,
    pub lua: Lua,
    pub programs: HashMap<String, RegistryKey>,
    pub rt: Vec<CellRt>,
    pub runs: u64,
}

fn json_to_lua(lua: &Lua, v: &Value) -> mlua::Result<LV> {
    Ok(match v {
        Value::Null => LV::Nil,
        Value::Bool(b) => LV::Boolean(*b),
        Value::Number(n) => LV::Number(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => LV::String(lua.create_string(s)?),
        Value::Array(a) => {
            let t = lua.create_table()?;
            for (i, x) in a.iter().enumerate() {
                t.raw_set(i + 1, json_to_lua(lua, x)?)?;
            }
            LV::Table(t)
        }
        Value::Object(o) => {
            let t = lua.create_table()?;
            for (k, x) in o.iter() {
                // (a key that is a number came out of a Lua array with holes)
                if let Ok(i) = k.parse::<i64>() {
                    t.raw_set(i, json_to_lua(lua, x)?)?;
                } else {
                    t.raw_set(k.as_str(), json_to_lua(lua, x)?)?;
                }
            }
            LV::Table(t)
        }
    })
}

fn colour_net(c: &Conn, red: bool) -> Option<usize> {
    if red { c.in_red } else { c.in_green }
}

impl Cells {
    pub fn new(w: &mut World, programs_dir: &str) -> Cells {
        let lua = Lua::new();
        let mut programs = HashMap::new();
        for name in ["flow", "share"] {
            let path = format!("{}/{}.lua", programs_dir, name);
            let src = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("read {}", path));
            let f: Function = lua.load(&src).set_name(name).eval().expect("load a program");
            programs.insert(name.to_string(), lua.create_registry_value(f).unwrap());
        }
        let mut rt = vec![];
        for c in w.cells.iter() {
            let cfg = &c.cfg;
            let params = json_to_lua(&lua, cfg.get("params").unwrap_or(&Value::Null)).unwrap();
            let mem = match &c.mem {
                Value::Object(_) => json_to_lua(&lua, &c.mem).unwrap(),
                _ => LV::Table(lua.create_table().unwrap()),
            };
            let mem = if let LV::Table(_) = mem { mem } else { LV::Table(lua.create_table().unwrap()) };
            let reads = cfg.get("reads").map(|r| {
                let mut red = vec![];
                let mut green = vec![];
                for x in crate::load::arr(r.get("red")) {
                    if let Some(k) = x.as_str() {
                        red.push((k.to_string(), w.sig.id(k)));
                    }
                }
                for x in crate::load::arr(r.get("green")) {
                    if let Some(k) = x.as_str() {
                        green.push((k.to_string(), w.sig.id(k)));
                    }
                }
                (red, green)
            });
            let mut counts = vec![];
            let mut acc = HashMap::new();
            for x in crate::load::arr(cfg.get("count")) {
                if let Some(k) = x.as_str() {
                    let (col, key) = k.split_once(':').unwrap_or(("red", k));
                    counts.push((k.to_string(), col == "red", w.sig.id(key)));
                    let prev = c.count.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    acc.insert(k.to_string(), prev);
                }
            }
            let mut last_red = HashMap::new();
            let mut last_green = HashMap::new();
            if let Some(Value::Object(o)) = c.last.get("red") {
                for (k, v) in o {
                    last_red.insert(k.clone(), v.as_f64().unwrap_or(0.0) as i64);
                }
            }
            if let Some(Value::Object(o)) = c.last.get("green") {
                for (k, v) in o {
                    last_green.insert(k.clone(), v.as_f64().unwrap_or(0.0) as i64);
                }
            }
            // their outputs as exported
            let comb = c.comb;
            for (k, v) in last_red.iter() {
                let s = w.sig.id(k);
                w.combinators[comb].out_red.insert(s, *v);
            }
            for (k, v) in last_green.iter() {
                let s = w.sig.id(k);
                w.combinators[comb].out_green.insert(s, *v);
            }
            rt.push(CellRt {
                comb,
                slot: c.unit % PERIOD,
                ran: w.tick,
                program: cfg.get("program").and_then(|x| x.as_str()).map(|x| x.to_string()),
                params: lua.create_registry_value(params).unwrap(),
                mem: lua.create_registry_value(mem).unwrap(),
                reads,
                counts,
                acc,
                last_red,
                last_green,
                errors: 0,
                last_error: None,
            });
        }
        Cells { trace: None, lua, programs, rt, runs: 0 }
    }

    /// Counted signals over the last `dt` ticks (held values every tick, pulses as they came).
    pub fn count(&mut self, w: &World, dt: f64) {
        for c in self.rt.iter_mut() {
            let conn = w.combinators[c.comb].conn;
            for (k, red, s) in c.counts.iter() {
                if let Some(n) = colour_net(&conn, *red) {
                    let v = w.nets[n].get(*s) as f64 * dt + *w.nets[n].pulse.get(s).unwrap_or(&0) as f64;
                    if v != 0.0 {
                        *c.acc.entry(k.clone()).or_insert(0.0) += v;
                    }
                }
            }
        }
    }

    /// Runs the cells whose slot came up in (tick - dt, tick].
    pub fn run(&mut self, w: &mut World, dt: u64) {
        let tick = w.tick;
        for ci in 0..self.rt.len() {
            let slot = self.rt[ci].slot;
            // a slot tick in (tick - dt, tick]?
            let due = (1..=dt).any(|k| tick >= k - 1 && (tick + 1 - k) % PERIOD == slot);
            if !due {
                continue;
            }
            self.runs += 1;
            let res = self.run_one(w, ci, tick);
            if let Err(e) = res {
                self.rt[ci].errors += 1;
                self.rt[ci].last_error = Some(e.to_string());
            }
        }
    }

    fn run_one(&mut self, w: &mut World, ci: usize, tick: u64) -> mlua::Result<()> {
        let lua = &self.lua;
        let c = &self.rt[ci];
        let comb = c.comb;
        let conn = w.combinators[comb].conn;
        let prog_name = match &c.program {
            Some(p) => p.clone(),
            None => return Ok(()),
        };
        let prog: Function = match self.programs.get(&prog_name) {
            Some(k) => lua.registry_value(k)?,
            None => return Ok(()),
        };
        // inputs
        let read_side = |red: bool| -> mlua::Result<Table> {
            let t = lua.create_table()?;
            let n_in = colour_net(&conn, red);
            let n_out = if red { conn.out_red } else { conn.out_green };
            let last = if red { &c.last_red } else { &c.last_green };
            let same = n_in.is_some() && n_in == n_out;
            if let Some(n) = n_in {
                match &c.reads {
                    Some((rr, gg)) => {
                        let list = if red { rr } else { gg };
                        for (k, s) in list.iter() {
                            let mut v = w.nets[n].get(*s);
                            if same {
                                v -= *last.get(k).unwrap_or(&0);
                            }
                            if v != 0 {
                                t.raw_set(k.as_str(), v as f64)?;
                            }
                        }
                    }
                    None => {
                        for (s, v) in w.nets[n].held.iter() {
                            let k = w.sig.name(*s);
                            let mut v = *v;
                            if same {
                                v -= *last.get(k).unwrap_or(&0);
                            }
                            if v != 0 {
                                t.raw_set(k, v as f64)?;
                            }
                        }
                    }
                }
            }
            Ok(t)
        };
        let red = read_side(true)?;
        let green = read_side(false)?;
        let ctx_tables = (red.clone(), green.clone());
        let count = lua.create_table()?;
        for (k, v) in c.acc.iter() {
            count.raw_set(k.as_str(), *v)?;
        }
        let ctx = lua.create_table()?;
        ctx.raw_set("red", red)?;
        ctx.raw_set("green", green)?;
        ctx.raw_set("p", lua.registry_value::<Table>(&c.params)?)?;
        ctx.raw_set("mem", lua.registry_value::<Table>(&c.mem)?)?;
        ctx.raw_set("count", count)?;
        ctx.raw_set("tick", tick as f64)?;
        ctx.raw_set("dt", (tick - c.ran) as f64)?;
        let (ro, go): (LV, LV) = prog.call(ctx)?;
        let to_map = |v: LV| -> mlua::Result<HashMap<String, i64>> {
            let mut m = HashMap::new();
            if let LV::Table(t) = v {
                for pair in t.pairs::<String, f64>() {
                    let (k, x) = pair?;
                    let x = (x + 0.5).floor() as i64;
                    if x != 0 {
                        m.insert(k, x);
                    }
                }
            }
            Ok(m)
        };
        let rmap = to_map(ro)?;
        let gmap = to_map(go)?;
        if self.trace == Some(comb) && tick < w.tick0 + 216000 {
            let tr = |t: &Table| -> String {
                let mut v: Vec<String> = t.clone().pairs::<String, f64>().filter_map(|p| p.ok()).map(|(k, x)| format!("{}={}", k, x)).collect();
                v.sort();
                v.join(" ")
            };
            let ctxr: Table = ctx_tables.0.clone();
            let ctxg: Table = ctx_tables.1.clone();
            let raw: Vec<String> = conn.in_red.map(|n| w.nets[n].held.iter().map(|(k, v)| format!("{}={}", w.sig.name(*k), v)).collect()).unwrap_or_default();
            eprintln!("cell t{} red[{}] green[{}] -> red {:?} green {:?} | raw red net {:?} reads {:?}", tick - w.tick0, tr(&ctxr), tr(&ctxg), rmap, gmap, raw, c.reads.as_ref().map(|r| r.0.len()));
        }
        let mut outr = HashMap::new();
        let mut outg = HashMap::new();
        for (k, v) in rmap.iter() {
            outr.insert(w.sig.id(k), *v);
        }
        for (k, v) in gmap.iter() {
            outg.insert(w.sig.id(k), *v);
        }
        w.combinators[comb].out_red = outr;
        w.combinators[comb].out_green = outg;
        let c = &mut self.rt[ci];
        c.last_red = rmap;
        c.last_green = gmap;
        c.ran = tick;
        Ok(())
    }

    /// A cell's memory field as a number (for reports), e.g. "on".
    pub fn mem_bool(&self, ci: usize, key: &str) -> Option<bool> {
        let t: Table = self.lua.registry_value(&self.rt[ci].mem).ok()?;
        t.get::<Option<bool>>(key).ok().flatten()
    }
}
