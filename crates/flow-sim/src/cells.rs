//! Flow combinators: their programs (tools/flow-combinator/programs/*.lua) run unchanged in Lua 5.2, as the mod runs
//! them (tools/flow-combinator/control.lua): every PERIOD ticks in the combinator's slot (unit % PERIOD), reading its
//! input networks (only the listed signals; its own output taken out where an input and the output of a colour are
//! one network), counting its counted signals every tick, setting its outputs.

use crate::sim::*;
use crate::world::*;
use mlua::{Function, Lua, RegistryKey, Table, Value as LV};
use serde_json::Value;

pub const PERIOD: u64 = 30;

const DRIVER: &str = r#"
local cells, keyidx, keys, out = {}, {}, {}, {}
function fs_register(i, prog, p, mem, red, green, count, kr, kg, kc)
  cells[i] = { prog = prog, kr = kr, kg = kg, kc = kc, ctx = { red = red, green = green, count = count, p = p, mem = mem, tick = 0, dt = 0 } }
end
-- (the values of a cell's read keys, red then green then counted, in its key lists' order; 0 is no signal)
function fs_fill(i, ...)
  local c = cells[i]
  local a = { ... }
  local red, green, count = c.ctx.red, c.ctx.green, c.ctx.count
  local j = 0
  for k = 1, #c.kr do j = j + 1; local v = a[j]; if v ~= 0 then red[c.kr[k]] = v else red[c.kr[k]] = nil end end
  for k = 1, #c.kg do j = j + 1; local v = a[j]; if v ~= 0 then green[c.kg[k]] = v else green[c.kg[k]] = nil end end
  for k = 1, #c.kc do j = j + 1; count[c.kc[k]] = a[j] end
end
function fs_key(i) return keys[i] end
local function put(t, j)
  local base, n = j, 0
  j = j + 1
  if type(t) == "table" then
    for k, v in pairs(t) do
      if type(v) == "number" then
        local x = math.floor(v + 0.5)
        if x ~= 0 then
          local id = keyidx[k]
          if not id then id = #keys + 1; keys[id] = k; keyidx[k] = id end
          out[j] = id; out[j + 1] = x; j = j + 2; n = n + 1
        end
      end
    end
  end
  out[base] = n
  return j
end
function fs_run(i, tick, dt)
  local c = cells[i]
  local ctx = c.ctx
  ctx.tick = tick; ctx.dt = dt
  local r, g = c.prog(ctx)
  local j = put(r, 1)
  put(g, j)
  return out
end
"#;

pub struct CellRt {
    /// What decided its runs (the flow program's mem.why), counted: diagnostics.
    pub why: HashMap<String, u32>,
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
    /// (the share program natively: holds, counted key, count signal key, its signal)
    pub share: Option<(Vec<(String, Sig)>, String, String, Sig)>,
    /// The Lua tables it reads from (reused) and the keys it reads, as Lua strings.
    pub t_red: Option<RegistryKey>,
    pub t_green: Option<RegistryKey>,
    pub t_count: Option<RegistryKey>,
    pub lkeys_red: Vec<(Sig, String)>,
    pub lkeys_green: Vec<(Sig, String)>,
    pub lkeys_count: Vec<String>,
    pub registered: bool,
    /// The flow program in Rust (--native), and its scratch: read values, last outputs by signal, why counts.
    pub native: Option<Box<crate::native::Flow>>,
    nv_red: Vec<f64>,
    nv_green: Vec<f64>,
    nlast_red: Vec<(Sig, i64)>,
    nlast_green: Vec<(Sig, i64)>,
    nwhy: HashMap<crate::native::Why, u32>,
}

pub struct Cells {
    /// Lua key index -> signal (the driver's interned output keys).
    pub key_sig: Vec<Option<(Sig, String)>>,
    /// Trace this combinator (index into World::combinators): its inputs and outputs at each run.
    pub trace: Option<usize>,
    /// --trace-signal: report every cell that puts this signal out (first 3000 ticks).
    pub trace_sig: Option<String>,
    /// How long traces print, in ticks from the start (--trace-until H, default 1 h).
    pub trace_until: u64,
    pub lua: Lua,
    pub programs: HashMap<String, RegistryKey>,
    pub rt: Vec<CellRt>,
    pub runs: u64,
    /// Keep native cells' last outputs as strings too (rt.last_red/last_green), for --diagnose.
    pub keep_strings: bool,
    /// Cells run by the native flow program.
    pub native_cells: usize,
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
            // (in sorted key order: the order entries go into a Lua table is the order `pairs` may visit them in)
            for (k, x) in crate::json::sorted(o) {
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
    if red {
        c.in_red
    } else {
        c.in_green
    }
}

impl Cells {
    pub fn new(w: &mut World, programs_dir: &str, native: bool) -> Cells {
        let lua = Lua::new();
        // A driver: each cell's ctx and input tables live in Lua and are reused; outputs come back as numbers
        // (key index, value) in one buffer, the keys interned on the Lua side.
        lua.load(DRIVER).exec().expect("the driver");
        let mut programs = HashMap::default();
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
            let mut acc = HashMap::default();
            for x in crate::load::arr(cfg.get("count")) {
                if let Some(k) = x.as_str() {
                    let (col, key) = k.split_once(':').unwrap_or(("red", k));
                    counts.push((k.to_string(), col == "red", w.sig.id(key)));
                    let prev = c.count.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
                    acc.insert(k.to_string(), prev);
                }
            }
            let mut last_red = HashMap::default();
            let mut last_green = HashMap::default();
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
                why: HashMap::default(),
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
                share: None,
                t_red: None,
                t_green: None,
                t_count: None,
                lkeys_red: vec![],
                lkeys_green: vec![],
                lkeys_count: vec![],
                registered: false,
                native: None,
                nv_red: vec![],
                nv_green: vec![],
                nlast_red: vec![],
                nlast_green: vec![],
                nwhy: HashMap::default(),
            });
        }
        // (--native: a flow cell with a reads list and no memory from the game runs the program in Rust)
        let mut native_cells = 0;
        if native {
            for ci in 0..rt.len() {
                let empty_mem = match &w.cells[ci].mem {
                    Value::Object(o) => o.is_empty(),
                    _ => true,
                };
                if rt[ci].program.as_deref() != Some("flow") || !empty_mem || rt[ci].reads.is_none() {
                    continue;
                }
                let params = w.cells[ci].cfg.get("params").cloned().unwrap_or(Value::Null);
                let (rr, gg) = rt[ci].reads.clone().unwrap();
                let reds: Vec<String> = rr.iter().map(|x| x.0.clone()).collect();
                let greens: Vec<String> = gg.iter().map(|x| x.0.clone()).collect();
                if let Some(f) = crate::native::Flow::new(w, &params, &reds, &greens) {
                    rt[ci].native = Some(Box::new(f));
                    native_cells += 1;
                }
            }
        }
        Cells {
            key_sig: vec![None],
            trace: None,
            trace_sig: None,
            trace_until: 216000,
            lua,
            programs,
            rt,
            runs: 0,
            keep_strings: false,
            native_cells,
        }
    }

    /// Native cells' why counts into rt[..].why (as the Lua program's mem.why strings), for reports.
    pub fn sync_why(&mut self) {
        for c in self.rt.iter_mut() {
            if let Some(f) = &c.native {
                for (k, v) in c.nwhy.drain() {
                    *c.why.entry(f.why_str(k)).or_insert(0) += v;
                }
            }
        }
    }

    /// The flow program natively (--native): the same reads and outputs as the Lua path.
    fn run_native(&mut self, w: &mut World, ci: usize, tick: u64) -> mlua::Result<()> {
        let comb = self.rt[ci].comb;
        let conn = w.combinators[comb].conn;
        let keep_strings = self.keep_strings;
        let tracing = self.trace == Some(comb) && tick < w.tick0 + self.trace_until;
        let c = &mut self.rt[ci];
        {
            let (rr, gg) = c.reads.as_ref().unwrap();
            let same_r = conn.in_red.is_some() && conn.in_red == conn.out_red;
            let same_g = conn.in_green.is_some() && conn.in_green == conn.out_green;
            c.nv_red.clear();
            for (_, sg) in rr.iter() {
                let mut v = conn.in_red.map(|n| w.nets[n].get(*sg)).unwrap_or(0);
                if same_r {
                    if let Some(x) = c.nlast_red.iter().find(|x| x.0 == *sg) {
                        v -= x.1;
                    }
                }
                c.nv_red.push(v as f64);
            }
            c.nv_green.clear();
            for (_, sg) in gg.iter() {
                let mut v = conn.in_green.map(|n| w.nets[n].get(*sg)).unwrap_or(0);
                if same_g {
                    if let Some(x) = c.nlast_green.iter().find(|x| x.0 == *sg) {
                        v -= x.1;
                    }
                }
                c.nv_green.push(v as f64);
            }
        }
        let f = c.native.as_mut().unwrap();
        let crafts = *c.acc.get(&f.f_key).unwrap_or(&0.0);
        let mut red = vec![];
        let mut green = vec![];
        f.run(tick as f64, &c.nv_red, &c.nv_green, crafts, &mut red, &mut green);
        if let Some(wy) = f.mem.why {
            *c.nwhy.entry(wy).or_insert(0) += 1;
        }
        let mut outr = HashMap::default();
        let mut outg = HashMap::default();
        c.nlast_red.clear();
        c.nlast_green.clear();
        for &(i, v) in red.iter() {
            let sg = f.red_slots[i as usize].1;
            outr.insert(sg, v);
            c.nlast_red.push((sg, v));
        }
        for &(i, v) in green.iter() {
            let sg = f.green_slots[i as usize].1;
            outg.insert(sg, v);
            c.nlast_green.push((sg, v));
        }
        if keep_strings || tracing {
            c.last_red = red.iter().map(|&(i, v)| (f.red_slots[i as usize].0.clone(), v)).collect();
            c.last_green = green.iter().map(|&(i, v)| (f.green_slots[i as usize].0.clone(), v)).collect();
        }
        if tracing {
            let (rr, gg) = c.reads.as_ref().unwrap();
            let rin: Vec<String> = rr
                .iter()
                .zip(c.nv_red.iter())
                .filter(|(_, v)| **v != 0.0)
                .map(|((k, _), v)| format!("{}={}", k, v))
                .collect();
            let gin: Vec<String> = gg
                .iter()
                .zip(c.nv_green.iter())
                .filter(|(_, v)| **v != 0.0)
                .map(|((k, _), v)| format!("{}={}", k, v))
                .collect();
            eprintln!(
                "cell t{} <- red [{}] green [{}] count [{}]",
                tick - w.tick0,
                rin.join(" "),
                gin.join(" "),
                crafts
            );
            eprintln!("cell t{} -> red {:?} green {:?}", tick - w.tick0, c.last_red, c.last_green);
        }
        w.combinators[comb].out_red = outr;
        w.combinators[comb].out_green = outg;
        c.ran = tick;
        Ok(())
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
        if self.rt[ci].program.as_deref() == Some("share") {
            return self.run_share(w, ci, tick);
        }
        if self.rt[ci].native.is_some() {
            return self.run_native(w, ci, tick);
        }
        let prog_name = match &self.rt[ci].program {
            Some(p) => p.clone(),
            None => return Ok(()),
        };
        if !self.rt[ci].registered {
            // its tables, its keys, registered with the driver
            let prog: Function = match self.programs.get(&prog_name) {
                Some(k) => self.lua.registry_value(k)?,
                None => return Ok(()),
            };
            let red = self.lua.create_table()?;
            let green = self.lua.create_table()?;
            let count = self.lua.create_table()?;
            let p: Table = self.lua.registry_value(&self.rt[ci].params)?;
            let mem: Table = self.lua.registry_value(&self.rt[ci].mem)?;
            let (rr, gg) = self.rt[ci].reads.clone().unwrap_or((vec![], vec![]));
            let cks: Vec<String> = self.rt[ci].counts.iter().map(|(k, _, _)| k.clone()).collect();
            // (the key lists live in Lua: a Lua string held from Rust takes a slot of mlua's reference stack, 8000 in
            // all, and Py science 3's cells have more keys than that)
            let kr = self.lua.create_sequence_from(rr.iter().map(|(k, _)| k.clone()))?;
            let kg = self.lua.create_sequence_from(gg.iter().map(|(k, _)| k.clone()))?;
            let kc = self.lua.create_sequence_from(cks.iter().cloned())?;
            let reg: Function = self.lua.globals().get("fs_register")?;
            reg.call::<()>((ci + 1, prog, p, mem, red.clone(), green.clone(), count.clone(), kr, kg, kc))?;
            let c = &mut self.rt[ci];
            for (k, sg) in rr.iter() {
                c.lkeys_red.push((*sg, k.clone()));
            }
            for (k, sg) in gg.iter() {
                c.lkeys_green.push((*sg, k.clone()));
            }
            c.lkeys_count = cks;
            c.t_red = Some(self.lua.create_registry_value(red)?);
            c.t_green = Some(self.lua.create_registry_value(green)?);
            c.t_count = Some(self.lua.create_registry_value(count)?);
            c.registered = true;
        }
        let c = &self.rt[ci];
        let comb = c.comb;
        let conn = w.combinators[comb].conn;
        let vals_of = |keys: &Vec<(Sig, String)>, red: bool, out: &mut Vec<f64>| {
            let n_in = colour_net(&conn, red);
            let n_out = if red { conn.out_red } else { conn.out_green };
            let last = if red { &c.last_red } else { &c.last_green };
            let same = n_in.is_some() && n_in == n_out;
            for (sg, k) in keys.iter() {
                let mut v = n_in.map(|n| w.nets[n].get(*sg)).unwrap_or(0);
                if same {
                    v -= *last.get(k).unwrap_or(&0);
                }
                out.push(v as f64);
            }
        };
        let tr: Table = self.lua.registry_value(c.t_red.as_ref().unwrap())?;
        let tg: Table = self.lua.registry_value(c.t_green.as_ref().unwrap())?;
        let tc: Table = self.lua.registry_value(c.t_count.as_ref().unwrap())?;
        if c.reads.is_some() {
            let mut vals: Vec<f64> = Vec::with_capacity(c.lkeys_red.len() + c.lkeys_green.len() + c.lkeys_count.len());
            vals_of(&c.lkeys_red, true, &mut vals);
            vals_of(&c.lkeys_green, false, &mut vals);
            for k in c.lkeys_count.iter() {
                vals.push(*c.acc.get(k).unwrap_or(&0.0));
            }
            let ff: Function = self.lua.globals().get("fs_fill")?;
            ff.call::<()>((ci + 1, mlua::Variadic::from_iter(vals)))?;
        } else {
            // (a cell with no reads list reads every signal on its input wires, its own last output taken out where
            // in and out are one network: the mod before 2026-11-29 afternoon)
            for (t, red) in [(&tr, true), (&tg, false)] {
                let old_keys: Vec<LV> = t.clone().pairs::<LV, LV>().filter_map(|x| x.ok()).map(|(k, _)| k).collect();
                for k in old_keys {
                    t.raw_set(k, mlua::Nil)?;
                }
                let n_in = colour_net(&conn, red);
                let n_out = if red { conn.out_red } else { conn.out_green };
                let last = if red { &c.last_red } else { &c.last_green };
                if let Some(n) = n_in {
                    let mut vals: HashMap<String, i64> = w.nets[n]
                        .held
                        .iter()
                        .filter(|(_, &v)| v != 0)
                        .map(|(&sg, &v)| (w.sig.name(sg).to_string(), v))
                        .collect();
                    if n_out == Some(n) {
                        for (k, v) in last.iter() {
                            *vals.entry(k.clone()).or_insert(0) -= v;
                        }
                    }
                    for (k, v) in vals {
                        if v != 0 {
                            t.raw_set(k, v as f64)?;
                        }
                    }
                }
            }
        }
        if c.reads.is_none() {
            for k in c.lkeys_count.iter() {
                tc.raw_set(k.as_str(), *c.acc.get(k).unwrap_or(&0.0))?;
            }
        }
        if self.trace == Some(comb) && tick < w.tick0 + self.trace_until {
            let dump = |t: &Table| -> String {
                t.clone()
                    .pairs::<String, f64>()
                    .filter_map(|x| x.ok())
                    .map(|(k, v)| format!("{}={}", k, v))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            eprintln!("cell t{} <- red [{}] green [{}] count [{}]", tick - w.tick0, dump(&tr), dump(&tg), dump(&tc));
        }
        let run: Function = self.lua.globals().get("fs_run")?;
        let out: Table = run.call((ci + 1, tick as f64, (tick - c.ran) as f64))?;
        {
            // (what decided: the program's mem.why, for --diagnose)
            let mem: Table = self.lua.registry_value(&self.rt[ci].mem)?;
            if let Ok(Some(why)) = mem.raw_get::<Option<String>>("why") {
                *self.rt[ci].why.entry(why).or_insert(0) += 1;
            }
        }
        // the outputs
        let mut rmap = HashMap::default();
        let mut gmap = HashMap::default();
        let mut outr = HashMap::default();
        let mut outg = HashMap::default();
        let mut j: i64 = 1;
        for side in 0..2 {
            let n: i64 = out.raw_get(j)?;
            j += 1;
            for _ in 0..n {
                let id: i64 = out.raw_get(j)?;
                let v: f64 = out.raw_get(j + 1)?;
                j += 2;
                let idu = id as usize;
                while self.key_sig.len() <= idu {
                    self.key_sig.push(None);
                }
                if self.key_sig[idu].is_none() {
                    let f: Function = self.lua.globals().get("fs_key")?;
                    let k: String = f.call(id)?;
                    let sg = w.sig.id(&k);
                    self.key_sig[idu] = Some((sg, k));
                }
                let (sg, k) = self.key_sig[idu].clone().unwrap();
                let v = v as i64;
                if side == 0 {
                    outr.insert(sg, v);
                    rmap.insert(k, v);
                } else {
                    outg.insert(sg, v);
                    gmap.insert(k, v);
                }
            }
        }
        if self.trace == Some(comb) && tick < w.tick0 + self.trace_until {
            eprintln!("cell t{} -> red {:?} green {:?}", tick - w.tick0, rmap, gmap);
        }
        if let Some(ts) = &self.trace_sig {
            if tick
                < w.tick0
                    + self.trace_until.min(3000).max(if self.trace_until != 216000 { self.trace_until } else { 3000 })
            {
                if let Some(v) = gmap.get(ts).or(rmap.get(ts)) {
                    eprintln!("sig t{} {}={} from combinator #{}", tick - w.tick0, ts, v, w.combinators[comb].id);
                }
            }
        }
        w.combinators[comb].out_red = outr;
        w.combinators[comb].out_green = outg;
        let c = &mut self.rt[ci];
        c.last_red = rmap;
        c.last_green = gmap;
        c.ran = tick;
        Ok(())
    }

    /// A cell's memory field as a string (for reports), e.g. "why".
    pub fn mem_str(&self, ci: usize, key: &str) -> Option<String> {
        if let Some(f) = &self.rt[ci].native {
            return if key == "why" { f.mem.why.map(|w| f.why_str(w)) } else { None };
        }
        let t: Table = self.lua.registry_value(&self.rt[ci].mem).ok()?;
        t.get::<Option<String>>(key).ok().flatten()
    }

    /// A cell's memory field as a number (for reports), e.g. "on".
    pub fn mem_bool(&self, ci: usize, key: &str) -> Option<bool> {
        if let Some(f) = &self.rt[ci].native {
            return if key == "on" { f.mem.on } else { None };
        }
        let t: Table = self.lua.registry_value(&self.rt[ci].mem).ok()?;
        t.get::<Option<bool>>(key).ok().flatten()
    }

    /// The share program (programs/share.lua) natively: the hold signals read on red go out on green; the count of
    /// the item's hand pulses on green goes out on red.
    fn run_share(&mut self, w: &mut World, ci: usize, tick: u64) -> mlua::Result<()> {
        let comb = self.rt[ci].comb;
        let conn = w.combinators[comb].conn;
        if self.rt[ci].share.is_none() {
            let p: Table = self.lua.registry_value(&self.rt[ci].params)?;
            let holds: Vec<String> =
                p.get::<Table>("holds")?.sequence_values::<String>().filter_map(|x| x.ok()).collect();
            let item: String = p.get("item")?;
            let count_out: String = p.get("count_out")?;
            let hs: Vec<(String, Sig)> = holds.iter().map(|h| (h.clone(), w.sig.id(h))).collect();
            self.rt[ci].share = Some((hs, format!("green:{}", item), count_out.clone(), w.sig.id(&count_out)));
        }
        let (holds, key, cout, csig) = self.rt[ci].share.clone().unwrap();
        let mut outg = HashMap::default();
        let mut gmap = HashMap::default();
        let same = conn.in_red.is_some() && conn.in_red == conn.out_red;
        for (h, hs) in holds.iter() {
            let mut v = conn.in_red.map(|n| w.nets[n].get(*hs)).unwrap_or(0);
            if same {
                v -= *self.rt[ci].last_red.get(h).unwrap_or(&0);
            }
            if v > 0 {
                outg.insert(*hs, 1);
                gmap.insert(h.clone(), 1);
            }
        }
        let n = (*self.rt[ci].acc.get(&key).unwrap_or(&0.0) + 0.5).floor() as i64;
        if std::env::var("FLOW_SIM_DEBUG_COMB").ok().and_then(|x| x.parse::<u64>().ok()) == Some(w.combinators[comb].id)
        {
            eprintln!(
                "share #{} t{} count {} holds in {:?} green net {:?} pulse {:?}",
                w.combinators[comb].id,
                tick - w.tick0,
                n,
                outg,
                conn.in_green,
                conn.in_green.map(|g| w.nets[g].pulse.clone())
            );
        }
        let mut outr = HashMap::default();
        let mut rmap = HashMap::default();
        if n != 0 {
            outr.insert(csig, n);
            rmap.insert(cout.clone(), n);
        }
        w.combinators[comb].out_red = outr;
        w.combinators[comb].out_green = outg;
        let c = &mut self.rt[ci];
        c.last_red = rmap;
        c.last_green = gmap;
        c.ran = tick;
        Ok(())
    }
}
