//! One step of the world, after the circuits: machines craft, fluids move, inserters swing, belts move, the ports.

use crate::belts::*;
use crate::sim::*;
use crate::world::*;

impl World {
    // ---- machines ---------------------------------------------------------------------------------------------

    pub fn step_machines(&mut self, dt: f64) {
        for mi in 0..self.machines.len() {
            self.machines[mi].pulses = 0;
            let r = match self.machines[mi].recipe {
                Some(r) => r,
                None => {
                    self.machines[mi].status = Status::NoRecipe;
                    continue;
                }
            };
            let off = self.machines[mi].disabled_cb || self.machines[mi].disabled_by_script;
            let mut left = dt;
            let craft = self.craft_ticks(&self.machines[mi]);
            let mut status = Status::Working;
            let mut guard = 0;
            while left > 1e-9 && guard < 64 {
                guard += 1;
                if !self.machines[mi].crafting {
                    if off {
                        status = Status::Disabled;
                        break;
                    }
                    match self.can_start(mi, r) {
                        Ok(()) => self.start_craft(mi, r),
                        Err(st) => {
                            status = st;
                            break;
                        }
                    }
                }
                // (a machine switched off mid-craft stops where it is)
                if off {
                    status = Status::Disabled;
                    break;
                }
                // fuel
                let need = craft * (1.0 - self.machines[mi].progress);
                let mut run = left.min(need);
                if self.machines[mi].burner.is_some() {
                    run = self.burn(mi, run);
                    if run <= 1e-9 {
                        status = Status::NoFuel;
                        break;
                    }
                }
                self.machines[mi].progress += run / craft;
                left -= run;
                if self.machines[mi].progress >= 1.0 - 1e-9 {
                    if !self.finish_craft(mi, r) {
                        status = Status::FullOutput;
                        self.machines[mi].progress = 1.0;
                        break;
                    }
                }
            }
            let m = &mut self.machines[mi];
            m.status = status;
            m.status_ticks[status.index()] += dt;
        }
    }

    fn can_start(&self, mi: usize, r: usize) -> Result<(), Status> {
        let m = &self.machines[mi];
        let rec = &self.recipes[r];
        for ing in rec.ingredients.iter() {
            if ing.fluid {
                let have: f64 = m
                    .boxes
                    .iter()
                    .filter(|b| matches!(b.kind, BoxKind::Input | BoxKind::InputOutput) && b.fluid == Some(ing.sig))
                    .filter(|b| ing.min_temp.map(|t| b.temp >= t - 1e-6).unwrap_or(true) && ing.max_temp.map(|t| b.temp <= t + 1e-6).unwrap_or(true))
                    .map(|b| b.amount)
                    .sum();
                if have + 1e-6 < ing.amount {
                    return Err(Status::NoFluid);
                }
            } else if inv_get(&m.input, ing.sig) < ing.amount as i64 {
                return Err(Status::NoIngredients);
            }
        }
        // room for the products: an item's slot holds a stack; a fluid's box its capacity
        for p in rec.products.iter() {
            let max_amount = if p.amount > 0.0 { p.amount } else { p.amount_max.max(p.amount_min) } + p.extra_fraction.ceil();
            if p.fluid {
                let room: f64 = m
                    .boxes
                    .iter()
                    .filter(|b| matches!(b.kind, BoxKind::Output | BoxKind::InputOutput) && (b.fluid == Some(p.sig) || (b.fluid.is_none() && b.filter.map(|f| f == p.sig).unwrap_or(true))))
                    .map(|b| b.cap - b.amount)
                    .sum();
                if room + 1e-6 < max_amount {
                    return Err(Status::FullOutput);
                }
            } else {
                let stack = self.stack_of(p.sig);
                if inv_get(&m.output, p.sig) + (max_amount.ceil() as i64) > stack.max(max_amount.ceil() as i64) {
                    return Err(Status::FullOutput);
                }
            }
        }
        Ok(())
    }

    fn start_craft(&mut self, mi: usize, r: usize) {
        let ings = self.recipes[r].ingredients.clone();
        let m = &mut self.machines[mi];
        m.in_craft.clear();
        for ing in ings.iter() {
            if ing.fluid {
                let mut need = ing.amount;
                for b in m.boxes.iter_mut() {
                    if need <= 0.0 {
                        break;
                    }
                    if matches!(b.kind, BoxKind::Input | BoxKind::InputOutput) && b.fluid == Some(ing.sig) {
                        let take = need.min(b.amount);
                        b.amount -= take;
                        need -= take;
                        if b.amount < 1e-9 {
                            b.amount = 0.0;
                        }
                    }
                }
            } else {
                inv_add(&mut m.input, ing.sig, -(ing.amount as i64));
                m.in_craft.push((ing.sig, ing.amount as i64));
            }
        }
        m.crafting = true;
        m.progress = 0.0;
    }

    /// The products out; false if they do not fit (the machine stands full with the craft done).
    fn finish_craft(&mut self, mi: usize, r: usize) -> bool {
        let prods = self.recipes[r].products.clone();
        // the amounts of this craft
        let mut amounts: Vec<f64> = vec![];
        for p in prods.iter() {
            let mut a = if p.amount > 0.0 {
                p.amount
            } else {
                let lo = p.amount_min;
                let hi = p.amount_max.max(lo);
                (lo + (self.rand() * (hi - lo + 1.0)).floor()).min(hi)
            };
            if p.extra_fraction > 0.0 && self.rand() < p.extra_fraction {
                a += 1.0;
            }
            if p.probability < 1.0 && self.rand() >= p.probability {
                a = 0.0;
            }
            amounts.push(a);
        }
        // productivity
        let prod = self.machines[mi].prod;
        let mut extra = 0.0;
        if prod > 0.0 {
            self.machines[mi].bonus += prod;
            if self.machines[mi].bonus >= 1.0 {
                self.machines[mi].bonus -= 1.0;
                extra = 1.0;
            }
        }
        let m = &mut self.machines[mi];
        for (i, p) in prods.iter().enumerate() {
            let mut a = amounts[i];
            if extra > 0.0 {
                a += (a - p.ignored_by_productivity).max(0.0);
            }
            if a <= 0.0 {
                continue;
            }
            if p.fluid {
                let mut left = a;
                for b in m.boxes.iter_mut() {
                    if left <= 0.0 {
                        break;
                    }
                    if matches!(b.kind, BoxKind::Output | BoxKind::InputOutput) && (b.fluid == Some(p.sig) || b.fluid.is_none()) && (b.filter.is_none() || b.filter == Some(p.sig)) {
                        let put = left.min(b.cap - b.amount).max(0.0);
                        if put > 0.0 {
                            if let Some(t) = p.temperature {
                                b.temp = if b.amount > 0.0 { (b.temp * b.amount + t * put) / (b.amount + put) } else { t };
                            }
                            b.amount += put;
                            b.fluid = Some(p.sig);
                            left -= put;
                        }
                    }
                }
            } else {
                inv_add(&mut m.output, p.sig, a as i64);
            }
        }
        m.crafting = false;
        m.progress = 0.0;
        m.in_craft.clear();
        m.finished += 1;
        m.pulses += 1;
        if self.measuring {
            m.measured_crafts += 1;
        }
        if m.target {
            self.hour_crafts += 1;
        }
        true
    }

    /// Burns fuel for up to `ticks` of work; returns the ticks covered.
    fn burn(&mut self, mi: usize, ticks: f64) -> f64 {
        let usage = self.machines[mi].burner.as_ref().map(|b| b.usage / b.effectivity.max(0.01)).unwrap_or(0.0);
        if usage <= 0.0 {
            return ticks;
        }
        let mut done = 0.0;
        let mut guard = 0;
        while done < ticks - 1e-9 && guard < 16 {
            guard += 1;
            let rem = self.machines[mi].burner.as_ref().unwrap().remaining;
            if rem <= 1e-9 {
                // the next fuel item
                let fuel_items: Vec<Sig> = self.machines[mi].burner.as_ref().unwrap().fuel.keys().cloned().collect();
                let pick = fuel_items.into_iter().find(|s| self.fuel_value.get(s).cloned().unwrap_or(0.0) > 0.0);
                match pick {
                    Some(s) => {
                        let fv = self.fuel_value[&s];
                        let burnt = self.burnt_result.get(&s).cloned();
                        let b = self.machines[mi].burner.as_mut().unwrap();
                        if let Some(br) = burnt {
                            // (no room for what it burns to: it stops)
                            if inv_get(&b.burnt, br) >= 50 {
                                break;
                            }
                            inv_add(&mut b.burnt, br, 1);
                        }
                        inv_add(&mut b.fuel, s, -1);
                        b.remaining += fv;
                        b.burning = Some(s);
                    }
                    None => break,
                }
            }
            let b = self.machines[mi].burner.as_mut().unwrap();
            let can = (b.remaining / usage).min(ticks - done);
            b.remaining -= can * usage;
            done += can;
        }
        done
    }

    // ---- fluids -----------------------------------------------------------------------------------------------

    pub fn step_fluids(&mut self, dt: f64) {
        // the test copy's fluid input ports keep their segments full
        for s in self.segments.iter_mut() {
            if let Some((fl, pct, tp)) = s.source {
                s.fluid = Some(fl);
                s.amount = s.amount.max(s.cap * pct);
                s.temp = tp;
            }
        }
        for &si in self.drain_segments.clone().iter() {
            self.segments[si].amount = 0.0;
        }
        // machine boxes: inputs fill from their segments, outputs empty into them (2.1: a box fills at once)
        for mi in 0..self.machines.len() {
            for bi in 0..self.machines[mi].boxes.len() {
                let kind = self.machines[mi].boxes[bi].kind;
                let links = self.machines[mi].boxes[bi].links.clone();
                for l in links.iter() {
                    match *l {
                        FLink::Segment(si) => {
                            let seg = &mut self.segments[si];
                            let bx = &mut self.machines[mi].boxes[bi];
                            match kind {
                                BoxKind::Input | BoxKind::InputOutput | BoxKind::None => {
                                    let fl = match seg.fluid {
                                        Some(f) => f,
                                        None => continue,
                                    };
                                    if bx.filter.map(|f| f != fl).unwrap_or(false) {
                                        continue;
                                    }
                                    if bx.fluid.map(|f| f != fl).unwrap_or(false) && bx.amount > 1e-6 {
                                        continue;
                                    }
                                    let mv = (bx.cap - bx.amount).min(seg.amount).max(0.0);
                                    if mv > 0.0 {
                                        bx.temp = if bx.amount > 0.0 { (bx.temp * bx.amount + seg.temp * mv) / (bx.amount + mv) } else { seg.temp };
                                        bx.amount += mv;
                                        bx.fluid = Some(fl);
                                        seg.amount -= mv;
                                    }
                                }
                                BoxKind::Output => {
                                    if bx.amount <= 1e-9 {
                                        continue;
                                    }
                                    let fl = bx.fluid.unwrap();
                                    if seg.fluid.map(|f| f != fl).unwrap_or(false) && seg.amount > 1e-6 {
                                        continue;
                                    }
                                    let mv = bx.amount.min(seg.cap - seg.amount).max(0.0);
                                    if mv > 0.0 {
                                        seg.temp = if seg.amount > 0.0 { (seg.temp * seg.amount + bx.temp * mv) / (seg.amount + mv) } else { bx.temp };
                                        seg.amount += mv;
                                        seg.fluid = Some(fl);
                                        bx.amount -= mv;
                                    }
                                }
                            }
                            if self.segments[si].amount < 1e-9 {
                                self.segments[si].amount = 0.0;
                                self.segments[si].fluid = None;
                            }
                        }
                        FLink::Box(tm, tb) => {
                            // a direct box to box connection: output into input
                            if kind != BoxKind::Output || tm >= self.machines.len() || tb >= self.machines[tm].boxes.len() {
                                continue;
                            }
                            let (fl, am, tp) = {
                                let bx = &self.machines[mi].boxes[bi];
                                (bx.fluid, bx.amount, bx.temp)
                            };
                            let fl = match fl {
                                Some(f) => f,
                                None => continue,
                            };
                            let room = {
                                let t = &self.machines[tm].boxes[tb];
                                if t.fluid.map(|f| f != fl).unwrap_or(false) && t.amount > 1e-6 {
                                    0.0
                                } else {
                                    t.cap - t.amount
                                }
                            };
                            let mv = am.min(room).max(0.0);
                            if mv > 0.0 {
                                let t = &mut self.machines[tm].boxes[tb];
                                t.temp = if t.amount > 0.0 { (t.temp * t.amount + tp * mv) / (t.amount + mv) } else { tp };
                                t.amount += mv;
                                t.fluid = Some(fl);
                                self.machines[mi].boxes[bi].amount -= mv;
                            }
                        }
                    }
                }
            }
        }
        // overflow valves: what is over the threshold passes on
        for vi in 0..self.valves.len() {
            let v = self.valves[vi].clone();
            if let FLink::Segment(a) = v.from {
                let over = self.segments[a].amount - self.segments[a].cap * v.threshold;
                if over <= 0.0 {
                    continue;
                }
                let fl = self.segments[a].fluid;
                match v.to {
                    FLink::Segment(z) => {
                        let room = self.segments[z].cap - self.segments[z].amount;
                        let mv = over.min(room).max(0.0);
                        self.segments[a].amount -= mv;
                        self.segments[z].amount += mv;
                        self.segments[z].fluid = fl;
                    }
                    FLink::Box(m, b) => {
                        if m < self.machines.len() && b < self.machines[m].boxes.len() {
                            let room = self.machines[m].boxes[b].cap - self.machines[m].boxes[b].amount;
                            let mv = over.min(room).max(0.0);
                            self.segments[a].amount -= mv;
                            self.machines[m].boxes[b].amount += mv;
                            self.machines[m].boxes[b].fluid = fl;
                        }
                    }
                }
            }
        }
        // Py's voids: what reaches them is gone
        for &mi in self.voids.clone().iter() {
            for b in self.machines[mi].boxes.iter_mut() {
                b.amount = 0.0;
                b.fluid = None;
            }
        }
        let _ = dt;
    }

    // ---- inserters --------------------------------------------------------------------------------------------

    /// What a machine would take of an item now (an ingredient or fuel below the insertion limit).
    fn machine_wants(&self, mi: usize, s: Sig) -> i64 {
        let m = &self.machines[mi];
        if let Some(r) = m.recipe {
            for ing in self.recipes[r].ingredients.iter() {
                if !ing.fluid && ing.sig == s {
                    let lim = self.insert_limit(m, ing.amount);
                    return (lim - inv_get(&m.input, s)).max(0);
                }
            }
        }
        if let Some(b) = &m.burner {
            if self.fuel_value.get(&s).cloned().unwrap_or(0.0) > 0.0 {
                let have: i64 = b.fuel.values().sum();
                return (5 - have).max(0);
            }
        }
        0
    }

    fn container_room(&self, ci: usize, s: Sig) -> i64 {
        let c = &self.containers[ci];
        if c.infinite {
            return i64::MAX / 4;
        }
        let stack = self.stack_of(s);
        let mut used = 0i64;
        for (&k, &v) in c.inv.iter() {
            let st = self.stack_of(k);
            used += (v + st - 1) / st;
        }
        let free_slots = c.slots as i64 - used;
        let partial = {
            let v = inv_get(&c.inv, s);
            if v % stack == 0 { 0 } else { stack - v % stack }
        };
        (free_slots.max(0) * stack + partial).max(0)
    }

    fn ins_filter_ok(&self, ii: usize, s: Sig) -> bool {
        let ins = &self.inserters[ii];
        if ins.set_filters {
            // filters from the circuit: the items on its networks
            let mut on = false;
            for n in [ins.conn.red, ins.conn.green].iter().flatten() {
                if self.nets[*n].get(s) > 0 {
                    on = true;
                }
            }
            return on;
        }
        if !ins.use_filters || ins.filters.is_empty() {
            return true;
        }
        let hit = ins.filters.contains(&s);
        if ins.blacklist { !hit } else { hit }
    }

    pub fn step_inserters(&mut self, dt: f64) {
        for ii in 0..self.inserters.len() {
            self.inserters[ii].pulse_now = None;
            if self.inserters[ii].disabled_cb || self.inserters[ii].disabled_by_script {
                continue;
            }
            let mut left = dt;
            let mut guard = 0;
            while left > 1e-9 && guard < 8 {
                guard += 1;
                match self.inserters[ii].phase {
                    InsPhase::Ready => {
                        if self.pick(ii) {
                            let half = self.inserters[ii].half;
                            self.inserters[ii].phase = InsPhase::ToDrop(half);
                        } else {
                            break;
                        }
                    }
                    InsPhase::ToDrop(t) => {
                        if t <= left {
                            left -= t;
                            self.inserters[ii].phase = InsPhase::Drop;
                        } else {
                            self.inserters[ii].phase = InsPhase::ToDrop(t - left);
                            left = 0.0;
                        }
                    }
                    InsPhase::Drop => {
                        if self.drop(ii) {
                            let half = self.inserters[ii].half;
                            self.inserters[ii].phase = InsPhase::Back(half);
                        } else {
                            break;
                        }
                    }
                    InsPhase::Back(t) => {
                        if t <= left {
                            left -= t;
                            self.inserters[ii].phase = InsPhase::Ready;
                        } else {
                            self.inserters[ii].phase = InsPhase::Back(t - left);
                            left = 0.0;
                        }
                    }
                }
            }
        }
    }

    /// Takes what the drop target can use from the pickup target into the hand.
    fn pick(&mut self, ii: usize) -> bool {
        let stack = self.inserters[ii].stack;
        let drop = self.inserters[ii].drop.clone();
        let pickup = self.inserters[ii].pickup.clone();
        // how many of an item the drop side takes
        let want = |w: &World, s: Sig| -> i64 {
            if !w.ins_filter_ok(ii, s) {
                return 0;
            }
            match drop {
                Target::Machine(m) => w.machine_wants(m, s),
                Target::Container(c) => w.container_room(c, s),
                Target::Belt(_) => stack,
                Target::None => 0,
            }
        };
        let got: Option<(Sig, i64)> = match pickup {
            Target::Belt(b) => {
                // the first item on its tile the drop side wants
                let mut cand: Vec<(Sig, i64)> = vec![];
                let mut on = Inv::new();
                self.belts.count_on(b, &mut on);
                for (&s, _) in on.iter() {
                    let n = want(self, s).min(stack);
                    if n > 0 {
                        cand.push((s, n));
                    }
                }
                cand.sort();
                match cand.first() {
                    Some(&(s, n)) => self.belts.take(b, n, &|x| x == s),
                    None => None,
                }
            }
            Target::Machine(m) => {
                let mut cand: Vec<(Sig, i64)> = vec![];
                // (burnt results first, then the products)
                if let Some(bu) = &self.machines[m].burner {
                    for (&s, &v) in bu.burnt.iter() {
                        if v > 0 {
                            cand.push((s, v));
                        }
                    }
                }
                for (&s, &v) in self.machines[m].output.iter() {
                    if v > 0 {
                        cand.push((s, v));
                    }
                }
                let mut pick = None;
                for (s, v) in cand {
                    let n = want(self, s).min(stack).min(v);
                    if n > 0 {
                        pick = Some((s, n));
                        break;
                    }
                }
                if let Some((s, n)) = pick {
                    let is_burnt = self.machines[m].burner.as_ref().map(|b| inv_get(&b.burnt, s) > 0).unwrap_or(false);
                    if is_burnt {
                        inv_add(&mut self.machines[m].burner.as_mut().unwrap().burnt, s, -n);
                    } else {
                        inv_add(&mut self.machines[m].output, s, -n);
                    }
                }
                pick
            }
            Target::Container(c) => {
                let items: Vec<(Sig, i64)> = self.containers[c].inv.iter().map(|(&k, &v)| (k, v)).collect();
                let mut pick = None;
                for (s, v) in items {
                    let n = want(self, s).min(stack).min(v);
                    if n > 0 {
                        pick = Some((s, n));
                        break;
                    }
                }
                if let Some((s, n)) = pick {
                    if !self.containers[c].infinite {
                        inv_add(&mut self.containers[c].inv, s, -n);
                    }
                }
                pick
            }
            Target::None => None,
        };
        match got {
            Some((s, n)) if n > 0 => {
                self.inserters[ii].hand = Some((s, n));
                self.inserters[ii].pulse_now = Some((s, n));
                self.inserters[ii].picked += n;
                true
            }
            _ => false,
        }
    }

    /// Puts the hand into the drop target; true when the hand is empty.
    fn drop(&mut self, ii: usize) -> bool {
        let (s, n) = match self.inserters[ii].hand {
            Some(h) => h,
            None => return true,
        };
        let left = match self.inserters[ii].drop.clone() {
            Target::Machine(m) => {
                let is_fuel = self.fuel_value.get(&s).cloned().unwrap_or(0.0) > 0.0 && self.machines[m].burner.is_some()
                    && !self.machines[m].recipe.map(|r| self.recipes[r].ingredients.iter().any(|i| i.sig == s)).unwrap_or(false);
                if is_fuel {
                    inv_add(&mut self.machines[m].burner.as_mut().unwrap().fuel, s, n);
                } else {
                    inv_add(&mut self.machines[m].input, s, n);
                }
                0
            }
            Target::Container(c) => {
                let room = self.container_room(c, s);
                let put = n.min(room);
                if put > 0 {
                    inv_add(&mut self.containers[c].inv, s, put);
                }
                n - put
            }
            Target::Belt(b) => {
                let lane = self.inserters[ii].drop_lane;
                let mut k = n;
                while k > 0 && self.belts.put(b, lane, s) {
                    k -= 1;
                }
                k
            }
            Target::None => 0,
        };
        if left > 0 {
            self.inserters[ii].hand = Some((s, left));
            false
        } else {
            self.inserters[ii].hand = None;
            true
        }
    }

    // ---- belts, loaders, ports --------------------------------------------------------------------------------

    pub fn step_belts(&mut self, dt: f64) {
        // output loaders: chest to belt, a belt's throughput at most
        for li in 0..self.belts.loaders.len() {
            let ld = self.belts.loaders[li].clone();
            if ld.input || ld.disabled_by_script {
                continue;
            }
            let c = match ld.container {
                Some(c) => c,
                None => continue,
            };
            let mut credit = ld.credit + ld.speed * dt as f32 * 8.0; // items: 4 a lane per tile, two lanes
            let items: Vec<(Sig, i64)> = self.containers[c].inv.iter().map(|(&k, &v)| (k, v)).collect();
            'outer: for (s, v) in items {
                let mut v = v;
                while v > 0 && credit >= 1.0 {
                    let mut put = false;
                    for lane in 0..2 {
                        if let Some(p) = ld.out_paths[lane] {
                            if self.belts.paths[p].room_at_start(0.0) {
                                self.belts.paths[p].items.push_back((s, 0.0));
                                self.belts.paths[p].moving = true;
                                put = true;
                                credit -= 1.0;
                                v -= 1;
                                if !self.containers[c].infinite {
                                    inv_add(&mut self.containers[c].inv, s, -1);
                                }
                                break;
                            }
                        }
                    }
                    if !put {
                        break 'outer;
                    }
                }
            }
            self.belts.loaders[li].credit = credit.min(8.0);
        }
        // the belts, with input loaders taking into their chests
        let loaders = self.belts.loaders.clone();
        let mut accepted: Vec<(usize, Sig)> = vec![];
        {
            let containers = &self.containers;
            let mut accept = |l: usize, s: Sig| -> bool {
                let ld = &loaders[l];
                if ld.disabled_by_script {
                    return false;
                }
                match ld.container {
                    Some(c) if containers[c].infinite || containers[c].inv.values().sum::<i64>() < containers[c].slots as i64 * 50 => {
                        accepted.push((c, s));
                        true
                    }
                    _ => false,
                }
            };
            self.belts.step(dt as f32, &mut accept);
        }
        for (c, s) in accepted {
            inv_add(&mut self.containers[c].inv, s, 1);
            if let Some(sk) = self.sinks.iter_mut().find(|k| k.chest == c) {
                inv_add(&mut sk.taken, s, 1);
                if self.measuring {
                    inv_add(&mut sk.taken_measure, s, 1);
                }
            }
        }
    }

    /// The check's sources keep their chests stocked; sinks count and empty theirs.
    pub fn step_ports(&mut self) {
        for si in 0..self.sources.len() {
            let c = self.sources[si].chest;
            for &(s, n) in self.sources[si].keep.clone().iter() {
                let have = inv_get(&self.containers[c].inv, s);
                if have < n {
                    inv_add(&mut self.containers[c].inv, s, n - have);
                }
            }
        }
        for k in 0..self.sinks.len() {
            let c = self.sinks[k].chest;
            if self.containers[c].infinite {
                self.containers[c].inv.clear();
            }
        }
    }
}
