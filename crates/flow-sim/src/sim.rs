//! The World and one step of it: circuits, cells, machines, fluids, inserters, belts, the check's scripts.

use crate::belts::*;
use crate::world::*;
use serde_json::Value;

pub struct Cell {
    pub comb: usize,
    pub unit: u64,
    pub cfg: Value,
    pub mem: Value,
    pub count: Value,
    pub last: Value,
}

pub struct Prime {
    pub machine: usize,
    pub pf0: u64,
    pub topups: u32,
    pub given: Inv,
}

pub struct Source {
    pub chest: usize,
    pub keep: Vec<(Sig, i64)>,
    pub rate: Option<f64>,
}

pub struct SinkRec {
    pub chest: usize,
    pub loader: Option<usize>,
    pub gate_inserter: Option<usize>,
    pub overflow: bool,
    pub mixed: bool,
    pub local: bool,
    /// A target's port (never an overflow port; the check from 2026-11-29 evening).
    pub target: bool,
    pub taken: Inv,
    pub taken_measure: Inv,
    pub belt: Option<usize>,
}

#[derive(Default)]
pub struct World {
    pub sig: Signals,
    pub recipes: Vec<Recipe>,
    pub stack: HashMap<Sig, i64>,
    pub fuel_value: HashMap<Sig, f64>,
    pub burnt_result: HashMap<Sig, Sig>,
    /// An item's fuel categories (the export's items[].fuel_categories); a burner takes a fuel only of its own.
    pub fuel_cats: HashMap<Sig, Vec<String>>,
    pub nets: Vec<Net>,
    pub machines: Vec<Machine>,
    pub inserters: Vec<Inserter>,
    pub belts: Belts,
    pub containers: Vec<Container>,
    pub combinators: Vec<Combinator>,
    pub cells: Vec<Cell>,
    pub segments: Vec<Segment>,
    pub valves: Vec<Valve>,
    pub voids: Vec<usize>,
    /// What the voids took, by fluid.
    pub voided: HashMap<Sig, f64>,
    /// What the sources gave (measured window: given_measure).
    pub given: Inv,
    pub given_measure: Inv,
    pub drain_segments: Vec<usize>,
    pub sources: Vec<Source>,
    pub sinks: Vec<SinkRec>,
    pub params: Value,
    pub tick: u64,
    pub tick0: u64,
    pub rng: u64,
    // (loading scratch)
    pub seg_sources: Vec<(i64, Sig, f64, f64)>,
    pub seg_drains: Vec<i64>,
    pub seg_at_most: Vec<(i64, f64)>,
    pub valve_raw: Vec<(Option<i64>, Option<(u64, usize, Option<i64>)>, f64)>,
    pub machine_box_links: Vec<Vec<(Vec<Value>, Option<i64>)>>,
    pub plan_recipe: Vec<Option<String>>,
    pub ins_targets: Vec<(Option<u64>, Option<u64>)>,
    // the check's ports
    pub overflow: Vec<Sig>,
    pub sink_rates: HashMap<Sig, f64>,
    pub budget: HashMap<Sig, f64>,
    pub makers_of: Option<HashMap<Sig, Vec<usize>>>,
    /// The belt networks each machine's inserters drop onto.
    pub drops: HashMap<usize, Vec<usize>>,
    // relief
    pub rx_chests: Vec<usize>,
    pub rx_done: HashSet<usize>,
    pub void_except: Vec<Sig>,
    pub used_by: Option<HashMap<Sig, usize>>,
    pub relieved: Inv,
    // loop starters and the carrier kit (warm-up)
    pub primes: Vec<Prime>,
    pub seeds: Vec<Sig>,
    pub seed_carriers: Vec<Sig>,
    pub seed_rates: HashMap<(String, Sig), f64>,
    pub seed_temps: HashMap<Sig, Vec<f64>>,
    /// Each fluid's default temperature (the exporter's fluids; 15 where it gave none).
    pub fluid_default: HashMap<Sig, f64>,
    /// Each segment's input boxes in creation order (machine id), for the split of its fluid.
    pub seg_inputs: Option<Vec<Vec<(usize, usize)>>>,
    /// What the loader could not resolve (diagnostics): (entity id, what).
    pub unresolved: Vec<(u64, String)>,
    pub carrier_base: Vec<Sig>,
    pub demand_of: HashMap<(String, Sig), f64>,
    pub cshort: HashMap<(usize, Sig), u64>,
    pub seeded: Inv,
    pub bootstrapped: Inv,
    pub t0: u64,
    pub warm_end: u64,
    pub seed_stop: u64,
    /// Loop starters while measuring too (the check's --seed-through; levels L1s, L2s, L3s).
    pub seed_through: bool,
    /// The carrier kit through the run (the check's --carrier-kit run).
    pub kit_through: bool,
    /// the kit hands in after a machine stood short of a carrier this many ticks (default 7200: two minutes)
    pub kit_after: Option<u64>,
    // measurement
    pub measuring: bool,
    pub target_items: Vec<Sig>,
    pub target_crafts_by_hour: Vec<u64>,
    pub hour_crafts: u64,
}

impl World {
    pub fn rand(&mut self) -> f64 {
        // xorshift64*
        let mut x = if self.rng == 0 { 0x9E3779B97F4A7C15 } else { self.rng };
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        ((x.wrapping_mul(0x2545F4914F6CDD1D) >> 11) as f64) / ((1u64 << 53) as f64)
    }

    pub fn stack_of(&self, s: Sig) -> i64 {
        *self.stack.get(&s).unwrap_or(&50)
    }

    /// Craft time in ticks.
    pub fn craft_ticks(&self, m: &Machine) -> f64 {
        match m.recipe {
            Some(r) => self.recipes[r].energy * 60.0 / m.speed.max(1e-6),
            None => f64::INFINITY,
        }
    }

    /// How many of an ingredient inserters put into a machine (Factorio's automated insertion limit: enough for two
    /// crafts, more for a recipe faster than 1.166 s).
    pub fn insert_limit(&self, m: &Machine, amount: f64) -> i64 {
        let ct = self.craft_ticks(m) / 60.0;
        let crafts = if ct > 0.0 { ((1.166 / ct).ceil() + 1.0).max(2.0) } else { 2.0 };
        (amount * crafts).ceil() as i64
    }

    /// An assembler's output stands full (status full_output; inserters put nothing more in) once an item product
    /// holds the insertion limit's crafts of it: 3 gears at 0.667 s or 1 s a craft, 4 at 0.4 s, 2 crafts for slow
    /// recipes (sandbox, 2026-11-29: the same crafts as the input limit). The machine still crafts what it holds, up
    /// to a stack. Furnaces fill their result slot (a furnace stood working with 81 plates out).
    pub fn output_full(&self, m: &Machine) -> bool {
        if m.is_furnace {
            return false;
        }
        let r = match m.recipe {
            Some(r) => r,
            None => return false,
        };
        for p in self.recipes[r].products.iter() {
            if p.fluid {
                continue;
            }
            let a = if p.amount > 0.0 { p.amount } else { p.amount_max.max(p.amount_min) };
            if a > 0.0 && inv_get(&m.output, p.sig) >= self.insert_limit(m, a) {
                return true;
            }
        }
        false
    }

    // ---- circuits ----------------------------------------------------------------------------------------------

    /// The networks from what every member puts on them now.
    pub fn compute_nets(&mut self, dt: f64) {
        for n in self.nets.iter_mut() {
            n.held.clear();
            n.pulse.clear();
        }
        let add = |nets: &mut Vec<Net>, c: &Conn, s: Sig, v: i64| {
            if v == 0 {
                return;
            }
            for n in [c.red, c.green].iter().flatten() {
                *nets[*n].held.entry(s).or_insert(0) += v;
            }
        };
        let addp = |nets: &mut Vec<Net>, c: &Conn, s: Sig, v: i64| {
            if v == 0 {
                return;
            }
            for n in [c.red, c.green].iter().flatten() {
                *nets[*n].pulse.entry(s).or_insert(0) += v;
            }
        };
        for mi in 0..self.machines.len() {
            let m = &self.machines[mi];
            if m.conn.red.is_none() && m.conn.green.is_none() {
                continue;
            }
            let conn = m.conn;
            if m.read_contents {
                let mut c: Vec<(Sig, i64)> = m.input.iter().map(|(&k, &v)| (k, v)).collect();
                c.extend(m.output.iter().map(|(&k, &v)| (k, v)));
                if m.include_in_crafting && m.crafting {
                    c.extend(m.in_craft.iter().cloned());
                }
                for bx in m.boxes.iter() {
                    if let Some(fl) = bx.fluid {
                        if bx.amount >= 1.0 {
                            c.push((fl, bx.amount.floor() as i64));
                        }
                    }
                }
                for (s, v) in c {
                    add(&mut self.nets, &conn, s, v);
                }
            }
            if let Some(ws) = m.working_sig {
                if m.status == Status::Working {
                    add(&mut self.nets, &conn, ws, 1);
                }
            }
            if let Some(fs) = m.finished_sig {
                addp(&mut self.nets, &conn, fs, m.pulses);
            }
        }
        for ii in 0..self.inserters.len() {
            let ins = &self.inserters[ii];
            if !ins.read_hand {
                continue;
            }
            let conn = ins.conn;
            if ins.hand_pulse {
                if let Some((s, n)) = ins.pulse_now {
                    addp(&mut self.nets, &conn, s, n);
                }
            } else if let Some((s, n)) = ins.hand {
                add(&mut self.nets, &conn, s, n);
            }
        }
        // belts reading
        let mut line_counts: HashMap<usize, Inv> = HashMap::default();
        for bi in 0..self.belts.ents.len() {
            let be = &self.belts.ents[bi];
            let mode = match be.read {
                Some(m) => m,
                None => continue,
            };
            let conn = be.conn;
            let mut cnt = Inv::default();
            if mode == 2 {
                let line = be.line;
                cnt = line_counts
                    .entry(line)
                    .or_insert_with(|| {
                        let mut lc = Inv::default();
                        for bj in 0..self.belts.ents.len() {
                            if self.belts.ents[bj].line == line {
                                self.belts.count_on(bj, &mut lc);
                            }
                        }
                        lc
                    })
                    .clone();
            } else {
                self.belts.count_on(bi, &mut cnt);
            }
            for (s, v) in cnt {
                add(&mut self.nets, &conn, s, v);
            }
        }
        for ci in 0..self.containers.len() {
            let c = &self.containers[ci];
            if c.conn.red.is_none() && c.conn.green.is_none() {
                continue;
            }
            let conn = c.conn;
            let v: Vec<(Sig, i64)> = c.inv.iter().map(|(&k, &v)| (k, v)).collect();
            for (s, n) in v {
                add(&mut self.nets, &conn, s, n);
            }
        }
        for ci in 0..self.combinators.len() {
            let cb = &self.combinators[ci];
            match &cb.kind {
                CombKind::Constant(v) => {
                    let conn = cb.conn;
                    for &(s, n) in v.clone().iter() {
                        add(&mut self.nets, &conn, s, n);
                    }
                }
                CombKind::FlowOutput | CombKind::Arithmetic if cb.out_red.is_empty() && cb.out_green.is_empty() => {}
                _ => {
                    let (r, g) = (cb.conn.out_red, cb.conn.out_green);
                    let outr: Vec<(Sig, i64)> = cb.out_red.iter().map(|(&k, &v)| (k, v)).collect();
                    let outg: Vec<(Sig, i64)> = cb.out_green.iter().map(|(&k, &v)| (k, v)).collect();
                    if let Some(n) = r {
                        for (s, v) in outr {
                            *self.nets[n].held.entry(s).or_insert(0) += v;
                        }
                    }
                    if let Some(n) = g {
                        for (s, v) in outg {
                            *self.nets[n].held.entry(s).or_insert(0) += v;
                        }
                    }
                }
            }
        }
        let _ = dt;
    }

    /// Deciders: their outputs from the networks now (they show next step, a combinator's tick of delay).
    pub fn run_deciders(&mut self) {
        for ci in 0..self.combinators.len() {
            let (conds, outputs) = match &self.combinators[ci].kind {
                CombKind::Decider { conds, outputs } => (conds.clone(), outputs.clone()),
                _ => continue,
            };
            let c = self.combinators[ci].conn;
            let val = |nets: &Vec<Net>, s: Sig, red: bool, green: bool| -> i64 {
                let mut v = 0;
                if red {
                    if let Some(n) = c.in_red {
                        v += nets[n].get(s);
                    }
                }
                if green {
                    if let Some(n) = c.in_green {
                        v += nets[n].get(s);
                    }
                }
                v
            };
            // OR of AND groups
            let mut result = false;
            let mut group = true;
            for (i, q) in conds.iter().enumerate() {
                if i > 0 && !q.and {
                    if group {
                        result = true;
                    }
                    group = true;
                }
                let rhs = match q.second {
                    Some(SigRef::One(s)) => val(&self.nets, s, q.second_red, q.second_green),
                    _ => q.constant,
                };
                let ok = match q.first {
                    Some(SigRef::One(s)) => q.cmp.eval(val(&self.nets, s, q.first_red, q.first_green), rhs),
                    Some(SigRef::Anything) => {
                        let mut any = false;
                        for n in
                            [if q.first_red { c.in_red } else { None }, if q.first_green { c.in_green } else { None }]
                                .iter()
                                .flatten()
                        {
                            for &v in self.nets[*n].held.values() {
                                if v != 0 && q.cmp.eval(v, rhs) {
                                    any = true;
                                }
                            }
                        }
                        any
                    }
                    _ => false,
                };
                group = group && ok;
            }
            if !conds.is_empty() && group {
                result = true;
            }
            let mut outr = HashMap::default();
            let mut outg = HashMap::default();
            if result {
                for o in outputs.iter() {
                    if let Some(SigRef::One(s)) = o.sig {
                        let v = if o.copy { val(&self.nets, s, true, true) } else { o.constant };
                        if o.red {
                            outr.insert(s, v);
                        }
                        if o.green {
                            outg.insert(s, v);
                        }
                    }
                }
            }
            self.combinators[ci].out_red = outr;
            self.combinators[ci].out_green = outg;
        }
    }

    /// Enable conditions: machines, inserters, belts.
    pub fn apply_conditions(&mut self) {
        for mi in 0..self.machines.len() {
            if let Some(c) = &self.machines[mi].enable {
                let on = c.holds(&self.nets, self.machines[mi].conn.red, self.machines[mi].conn.green);
                self.machines[mi].disabled_cb = !on;
            }
        }
        for ii in 0..self.inserters.len() {
            if let Some(c) = &self.inserters[ii].enable {
                let on = c.holds(&self.nets, self.inserters[ii].conn.red, self.inserters[ii].conn.green);
                self.inserters[ii].disabled_cb = !on;
            }
        }
        for bi in 0..self.belts.ents.len() {
            if let Some(c) = &self.belts.ents[bi].enable {
                let on = c.holds(&self.nets, self.belts.ents[bi].conn.red, self.belts.ents[bi].conn.green);
                self.belts.ents[bi].stopped = !on;
            }
        }
    }
}
