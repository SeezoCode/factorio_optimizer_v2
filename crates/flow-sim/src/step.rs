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
                    let (r2, burnt_full) = self.burn(mi, run);
                    run = r2;
                    if run <= 1e-9 {
                        status = if burnt_full { Status::FullBurnt } else { Status::NoFuel };
                        break;
                    }
                }
                self.machines[mi].progress += run / craft;
                left -= run;
                if self.machines[mi].progress >= 1.0 - 1e-9 && !self.finish_craft(mi, r) {
                    status = Status::FullOutput;
                    self.machines[mi].progress = 1.0;
                    break;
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
        // (short of an ingredient with its output at the limit: the game shows full_output, not a shortage)
        let lack = if self.output_full(m) { Status::FullOutput } else { Status::NoIngredients };
        for ing in rec.ingredients.iter() {
            if ing.fluid {
                let have: f64 = m
                    .boxes
                    .iter()
                    .filter(|b| matches!(b.kind, BoxKind::Input | BoxKind::InputOutput) && b.fluid == Some(ing.sig))
                    .filter(|b| {
                        ing.min_temp.map(|t| b.temp >= t - 1e-6).unwrap_or(true)
                            && ing.max_temp.map(|t| b.temp <= t + 1e-6).unwrap_or(true)
                    })
                    .map(|b| b.amount)
                    .sum();
                if have + 1e-6 < ing.amount {
                    return Err(if lack == Status::FullOutput { lack } else { Status::NoFluid });
                }
            } else if inv_get(&m.input, ing.sig) < ing.amount as i64 {
                return Err(lack);
            }
        }
        // room for the products: an item's slot holds a stack; a fluid's box its capacity
        for p in rec.products.iter() {
            let max_amount =
                if p.amount > 0.0 { p.amount } else { p.amount_max.max(p.amount_min) } + p.extra_fraction.ceil();
            if p.fluid {
                let room: f64 = m
                    .boxes
                    .iter()
                    .filter(|b| {
                        matches!(b.kind, BoxKind::Output | BoxKind::InputOutput)
                            && (b.fluid == Some(p.sig)
                                || (b.fluid.is_none() && b.filter.map(|f| f == p.sig).unwrap_or(true)))
                    })
                    // (a box that is part of a fluid segment has the segment's room: chem's sea-sponge culture,
                    // its saline out to an overflow valve that holds the segment at 80%, crafted on plan in the
                    // game with its box at 158 of 200 and the craft's 50 to put; held to its own box, it never did)
                    .map(|b| match b.member {
                        Some(si) => (self.segments[si].cap - self.segments[si].amount - (b.amount - b.synced))
                            .max(b.cap - b.amount),
                        None => b.cap - b.amount,
                    })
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
                // ("read contents, include in crafting" counts the craft's fluid too: sandbox, a chemical plant with
                // 20 petroleum gas in its box and 20 in the craft read 40)
                m.in_craft.push((ing.sig, ing.amount.round() as i64));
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
                    if matches!(b.kind, BoxKind::Output | BoxKind::InputOutput)
                        && (b.fluid == Some(p.sig) || b.fluid.is_none())
                        && (b.filter.is_none() || b.filter == Some(p.sig))
                    {
                        let put = left.min(b.cap - b.amount).max(0.0);
                        if put > 0.0 {
                            if let Some(t) = p.temperature {
                                b.temp =
                                    if b.amount > 0.0 { (b.temp * b.amount + t * put) / (b.amount + put) } else { t };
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
        m.last_craft = self.tick.max(1);
        m.pulses += 1;
        if self.measuring {
            m.measured_crafts += 1;
        }
        if m.target {
            self.hour_crafts += 1;
        }
        true
    }

    /// Burns fuel for up to `ticks` of work; returns the ticks covered, and whether it stopped for a full burnt
    /// result slot.
    fn burn(&mut self, mi: usize, ticks: f64) -> (f64, bool) {
        let usage = self.machines[mi].burner.as_ref().map(|b| b.usage / b.effectivity.max(0.01)).unwrap_or(0.0);
        if usage <= 0.0 {
            return (ticks, false);
        }
        let mut burnt_full = false;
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
                        let bstack = burnt.map(|br| self.stack_of(br)).unwrap_or(50);
                        let b = self.machines[mi].burner.as_mut().unwrap();
                        if let Some(br) = burnt {
                            // (no room for what it burns to: it stops)
                            if inv_get(&b.burnt, br) >= bstack {
                                burnt_full = true;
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
        (done, burnt_full)
    }

    // ---- fluids -----------------------------------------------------------------------------------------------

    pub fn step_fluids(&mut self, dt: f64) {
        // boxes that are part of a segment: what the machine took or put since the last share-out goes to the pool
        for mi in 0..self.machines.len() {
            for bi in 0..self.machines[mi].boxes.len() {
                if let Some(si) = self.machines[mi].boxes[bi].member {
                    let (d, fl, tp) = {
                        let b = &self.machines[mi].boxes[bi];
                        (b.amount - b.synced, b.fluid, b.temp)
                    };
                    let seg = &mut self.segments[si];
                    seg.amount = (seg.amount + d).max(0.0);
                    if seg.fluid.is_none() {
                        if let Some(f) = fl {
                            seg.fluid = Some(f);
                            seg.temp = tp;
                        }
                    }
                }
            }
        }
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
        for s in self.segments.iter_mut() {
            if let Some(p) = s.at_most {
                if s.amount > s.cap * p {
                    s.amount = s.cap * p;
                }
            }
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
                                BoxKind::Input | BoxKind::InputOutput | BoxKind::None if self.seg_inputs.is_none() => {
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
                                        bx.temp = if bx.amount > 0.0 {
                                            (bx.temp * bx.amount + seg.temp * mv) / (bx.amount + mv)
                                        } else {
                                            seg.temp
                                        };
                                        bx.amount += mv;
                                        bx.fluid = Some(fl);
                                        seg.amount -= mv;
                                    }
                                }
                                BoxKind::Input | BoxKind::InputOutput | BoxKind::None => {}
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
                                        seg.temp = if seg.amount > 0.0 {
                                            (seg.temp * seg.amount + bx.temp * mv) / (seg.amount + mv)
                                        } else {
                                            bx.temp
                                        };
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
                            if kind != BoxKind::Output
                                || tm >= self.machines.len()
                                || tb >= self.machines[tm].boxes.len()
                            {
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
                                t.temp =
                                    if t.amount > 0.0 { (t.temp * t.amount + tp * mv) / (t.amount + mv) } else { tp };
                                t.amount += mv;
                                t.fluid = Some(fl);
                                self.machines[mi].boxes[bi].amount -= mv;
                            }
                        }
                    }
                }
            }
        }
        // Input boxes draw from their segments, the segment's fluid shared among them by creation order (sandbox,
        // 2026-11-29: 200 water into a 25-pipe segment with four chemical plants went 71.9, 54.7, 41.6, 31.7
        // whatever the boxes held, each 0.76 of the one built before; on 75 pipes 0.917: each takes a fraction f of
        // what is left, f about 600 / segment capacity; oil refineries took less, 0.873 on 25 pipes). The boxes fill
        // at once as before; only the split is the game's: weights (1 - f)^k, what a full box cannot take going on
        // to the rest.
        if self.seg_inputs.is_none() {
            let mut lists: Vec<Vec<(usize, usize)>> = vec![vec![]; self.segments.len()];
            let mut order: Vec<usize> = (0..self.machines.len()).collect();
            order.sort_by_key(|&m| self.machines[m].id);
            for &mi in order.iter() {
                for (bi, b) in self.machines[mi].boxes.iter().enumerate() {
                    if b.member.is_some() || !matches!(b.kind, BoxKind::Input | BoxKind::InputOutput | BoxKind::None) {
                        continue;
                    }
                    for l in b.links.iter() {
                        if let FLink::Segment(si) = *l {
                            lists[si].push((mi, bi));
                        }
                    }
                }
            }
            self.seg_inputs = Some(lists);
        }
        let lists = self.seg_inputs.take().unwrap();
        for (si, list) in lists.iter().enumerate() {
            if list.is_empty() {
                continue;
            }
            let fl = match self.segments[si].fluid {
                Some(f) => f,
                None => continue,
            };
            if self.segments[si].amount <= 1e-9 {
                continue;
            }
            let f = (600.0 / self.segments[si].cap.max(1.0)).min(0.9);
            // (who can take this fluid, with their weights)
            let mut cands: Vec<(usize, usize, f64)> = vec![];
            let mut w = 1.0;
            for &(mi, bi) in list.iter() {
                let b = &self.machines[mi].boxes[bi];
                let ok = !b.filter.map(|x| x != fl).unwrap_or(false)
                    && !(b.fluid.map(|x| x != fl).unwrap_or(false) && b.amount > 1e-6);
                if ok && b.cap - b.amount > 1e-9 {
                    cands.push((mi, bi, w));
                }
                w *= 1.0 - f;
            }
            let tp = self.segments[si].temp;
            for _ in 0..6 {
                let avail = self.segments[si].amount;
                if avail <= 1e-9 || cands.is_empty() {
                    break;
                }
                let tw: f64 = cands.iter().map(|c| c.2).sum();
                let mut given = 0.0;
                let mut next = vec![];
                for &(mi, bi, wt) in cands.iter() {
                    let b = &mut self.machines[mi].boxes[bi];
                    let want = avail * wt / tw;
                    let mv = want.min(b.cap - b.amount).max(0.0);
                    if mv > 0.0 {
                        b.temp = if b.amount > 0.0 { (b.temp * b.amount + tp * mv) / (b.amount + mv) } else { tp };
                        b.amount += mv;
                        b.fluid = Some(fl);
                        given += mv;
                    }
                    if b.cap - b.amount > 1e-9 {
                        next.push((mi, bi, wt));
                    }
                }
                self.segments[si].amount -= given;
                cands = next;
                if given <= 1e-9 {
                    break;
                }
            }
            if self.segments[si].amount < 1e-9 {
                self.segments[si].amount = 0.0;
                self.segments[si].fluid = None;
            }
        }
        self.seg_inputs = Some(lists);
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
        // boxes that are part of a segment hold their even share of it
        for mi in 0..self.machines.len() {
            for bi in 0..self.machines[mi].boxes.len() {
                if let Some(si) = self.machines[mi].boxes[bi].member {
                    let (amt, cap, fl, tp) = {
                        let sg = &self.segments[si];
                        (sg.amount, sg.cap.max(1e-9), sg.fluid, sg.temp)
                    };
                    let b = &mut self.machines[mi].boxes[bi];
                    b.amount = amt * b.cap / cap;
                    if b.amount < 1e-9 {
                        b.amount = 0.0;
                    }
                    b.fluid = fl;
                    b.temp = tp;
                    b.synced = b.amount;
                }
            }
        }
        // Py's voids: what reaches them is gone
        for &mi in self.voids.clone().iter() {
            for b in self.machines[mi].boxes.iter_mut() {
                if let Some(f) = b.fluid {
                    *self.voided.entry(f).or_insert(0.0) += b.amount;
                }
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
        let mut n = 0;
        if let Some(r) = m.recipe.filter(|_| !self.output_full(m)) {
            for ing in self.recipes[r].ingredients.iter() {
                if !ing.fluid && ing.sig == s {
                    let lim = self.insert_limit(m, ing.amount);
                    n += (lim - inv_get(&m.input, s)).max(0);
                }
            }
        }
        n + self.fuel_room(mi, s)
    }

    /// How much of a fuel a burner machine's fuel slot takes from an inserter (it fills that first).
    fn fuel_room(&self, mi: usize, s: Sig) -> i64 {
        let m = &self.machines[mi];
        if let Some(b) = &m.burner {
            // (only a fuel of the burner's categories: chem's meat-to-phosphate atomizer burns coal and works meat, a
            // dingrit-food fuel; the model put the meat in its fuel slot, burnt it, and the coal's ash, the planter
            // box's whole supply, never came: chem without starters stood from hour 5)
            if let Some(ic) = self.fuel_cats.get(&s) {
                if !b.cats.is_empty() && !ic.iter().any(|c| b.cats.contains(c)) {
                    return 0;
                }
            }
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
            if v % stack == 0 {
                0
            } else {
                stack - v % stack
            }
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
        if ins.blacklist {
            !hit
        } else {
            hit
        }
    }

    pub fn step_inserters(&mut self, dt: f64) {
        // (In a shuffled order each step: inserters waiting on one machine's output take its items in turn as their
        // swings fall, not the first of the list every time; with a fixed order one of a barrel maker's three
        // outputs took all, where the game split 22/68/42.)
        let mut order: Vec<usize> = (0..self.inserters.len()).collect();
        for i in (1..order.len()).rev() {
            let j = ((self.rand() * (i as f64 + 1.0)) as usize).min(i);
            order.swap(i, j);
        }
        for &ii in order.iter() {
            self.inserters[ii].pulse_now = None;
            if self.inserters[ii].disabled_cb || self.inserters[ii].disabled_by_script {
                self.inserters[ii].t_off += dt;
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
                        if self.drop(ii, dt) {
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
            let ins = &mut self.inserters[ii];
            ins.t_swing += dt - left;
            match ins.phase {
                InsPhase::Drop => ins.t_drop += left,
                _ => ins.t_ready += left,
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
                let mut on = Inv::default();
                self.belts.count_on(b, &mut on);
                for &s in on.keys() {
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
                if std::env::var("FLOW_SIM_DEBUG_INS").ok().and_then(|x| x.parse::<u64>().ok())
                    == Some(self.inserters[ii].id)
                {
                    eprintln!(
                        "ins #{} t{} picked {} of {} (total {})",
                        self.inserters[ii].id,
                        self.tick - self.tick0,
                        n,
                        self.sig.bare(s),
                        self.inserters[ii].picked
                    );
                }
                true
            }
            _ => false,
        }
    }

    /// Puts the hand into the drop target; true when the hand is empty.
    fn drop(&mut self, ii: usize, dt: f64) -> bool {
        let (s, n) = match self.inserters[ii].hand {
            Some(h) => h,
            None => return true,
        };
        let left = match self.inserters[ii].drop.clone() {
            Target::Machine(m) => {
                // (fuel into the fuel slot first, the rest into the input)
                let f = self.fuel_room(m, s).min(n);
                if f > 0 {
                    inv_add(&mut self.machines[m].burner.as_mut().unwrap().fuel, s, f);
                }
                if n - f > 0 {
                    inv_add(&mut self.machines[m].input, s, n - f);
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
                if self.inserters[ii].bulk {
                    // (One item each time the belt has moved 0.217 tiles: 2.3 ticks on an express belt, 3.5 on a
                    // fast one, 6.9 on a yellow one. Sandbox, hand 12 from a chest onto a belt ending in a loader:
                    // 14.4, 11.3 and 6.9 items/s; swings 22 ticks there and back. The 6.8 ticks of 11-29 were a belt
                    // drained by one fast inserter at its end, 6.9/s, not the bulk inserter's own rate.)
                    let speed = self.belts.ents[b].speed.max(0.01) as f64;
                    let c = (self.inserters[ii].drop_credit + dt * speed / 0.217).min(n as f64 + 1.0);
                    let m = (c.floor() as i64).min(n).max(0);
                    let put = if m > 0 { self.belts.put_n(b, lane, s, m, dt as f32) } else { 0 };
                    self.inserters[ii].drop_credit = c - put as f64;
                    if put == n {
                        self.inserters[ii].drop_credit = 0.0;
                    }
                    n - put
                } else {
                    n - self.belts.put_n(b, lane, s, n, dt as f32)
                }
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
            // (Over the step the loader puts items on continuously: each lane's next item GAP behind the one before,
            // as far back as the belt moves in the step, since the belts move after this. Lanes in turn.)
            let mut next: [Option<f32>; 2] = [None, None];
            let mut lo: [f32; 2] = [0.0, 0.0];
            for lane in 0..2 {
                if let Some(p) = ld.out_paths[lane] {
                    let path = &self.belts.paths[p];
                    let adv = path.speed * dt as f32;
                    lo[lane] = -adv - 1e-4;
                    let start = match path.items.back() {
                        Some(&(_, b)) => (b - GAP).min(0.0),
                        None => 0.0,
                    };
                    if start >= lo[lane] {
                        next[lane] = Some(start);
                    }
                }
            }
            let mut turn = 0usize;
            'outer: for (s, v) in items {
                let mut v = v;
                while v > 0 && credit >= 1.0 {
                    let mut put = false;
                    for k in 0..2 {
                        let lane = (turn + k) % 2;
                        if let (Some(p), Some(q)) = (ld.out_paths[lane], next[lane]) {
                            if q >= lo[lane] {
                                self.belts.paths[p].items.push_back((s, q));
                                self.belts.paths[p].moving = true;
                                next[lane] = Some(q - GAP);
                                put = true;
                                credit -= 1.0;
                                v -= 1;
                                turn = lane + 1;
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
                    Some(c)
                        if containers[c].infinite
                            || containers[c].inv.values().sum::<i64>() < containers[c].slots as i64 * 50 =>
                    {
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
        }
    }

    /// The check's sources keep their chests stocked (50 of each kept item, every tick).
    /// The check's sinks (control.lua flows, CHECK_SCRIPTS.md 4.1): a target sink takes at most its planned rate
    /// (a budget per item, shared by its sinks, carried over at most max(5, rate)), its gate shut while 20 or more
    /// wait in the chest; any other item is taken whole. A sink whose last belt ever carries an overflow item is an
    /// overflow sink for good, and opens only while that belt is backed up (a lane of 3 or more, and 8 belts up with
    /// a lane of 2 or more each) and a maker of one of its items stands full.
    pub fn step_ports(&mut self, dt: f64) {
        for si in 0..self.sources.len() {
            let c = self.sources[si].chest;
            for &(s, n) in self.sources[si].keep.clone().iter() {
                let have = inv_get(&self.containers[c].inv, s);
                if have < n {
                    inv_add(&mut self.containers[c].inv, s, n - have);
                    inv_add(&mut self.given, s, n - have);
                    if self.measuring {
                        inv_add(&mut self.given_measure, s, n - have);
                    }
                }
            }
        }
        if self.makers_of.is_none() {
            self.build_makers();
        }
        for k in 0..self.sinks.len() {
            let c = self.sinks[k].chest;
            // emptying
            if !self.containers[c].inv.is_empty() {
                let items: Vec<(Sig, i64)> = self.containers[c].inv.iter().map(|(&a, &b)| (a, b)).collect();
                for (s, n) in items {
                    let mut take = n;
                    if let Some(b) = self.budget.get_mut(&s) {
                        take = take.min(b.floor().max(0.0) as i64);
                        *b -= take as f64;
                    }
                    if take > 0 {
                        inv_add(&mut self.containers[c].inv, s, -take);
                        inv_add(&mut self.sinks[k].taken, s, take);
                        if self.measuring {
                            inv_add(&mut self.sinks[k].taken_measure, s, take);
                        }
                    }
                }
                let left: i64 = self.containers[c].inv.values().sum();
                self.set_gate(k, left >= 20);
            }
            // overflow gating
            if self.overflow.is_empty() || self.sinks[k].mixed || self.sinks[k].target {
                continue;
            }
            let b = match self.sinks[k].belt {
                Some(b) => b,
                None => continue,
            };
            let mut mine = false;
            let mut extra = false;
            let mut full = false;
            let net = self.belts.ents[b].net;
            for lane in 0..2 {
                let (cnt, items) = self.lane_items(b, lane);
                if cnt >= 3 {
                    full = true;
                }
                for s in items {
                    if self.overflow.contains(&s) {
                        mine = true;
                        if self.surplus(s, net) {
                            extra = true;
                        }
                    }
                }
            }
            if mine || self.sinks[k].overflow {
                self.sinks[k].overflow = true;
                let left: i64 = self.containers[c].inv.values().sum();
                if !(full && extra && self.backed_up(b)) {
                    self.set_gate(k, true);
                } else if left < 20 {
                    self.set_gate(k, false);
                }
            }
        }
        // the budget
        let rates: Vec<(Sig, f64)> = self.sink_rates.iter().map(|(&a, &b)| (a, b)).collect();
        for (s, r) in rates {
            let b = self.budget.entry(s).or_insert(0.0);
            *b = (*b + r * dt / 60.0).min(r.max(5.0));
        }
    }

    fn set_gate(&mut self, k: usize, shut: bool) {
        if let Some(l) = self.sinks[k].loader {
            self.belts.loaders[l].disabled_by_script = shut;
        }
        if let Some(i) = self.sinks[k].gate_inserter {
            self.inserters[i].disabled_by_script = shut;
        }
    }

    /// Items on one lane of a belt entity: (count, the items).
    fn lane_items(&self, b: usize, lane: usize) -> (usize, Vec<Sig>) {
        let mut n = 0;
        let mut v = vec![];
        if let Some((p, a, z)) = self.belts.lane_range(b, lane) {
            for &(s, q) in self.belts.paths[p].items.iter() {
                if q >= a && q < z {
                    n += 1;
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
            }
        }
        (n, v)
    }

    fn backed_up(&self, b: usize) -> bool {
        let mut cur = Some(b);
        let mut n = 0;
        while let Some(c) = cur {
            if n >= 8 {
                break;
            }
            let lane_full = (0..2).any(|l| self.lane_items(c, l).0 >= 2);
            if !lane_full {
                return false;
            }
            n += 1;
            cur = self.belts.ents[c].up;
        }
        true
    }

    /// The makers of each overflow item: the machines whose recipe makes it, and burners whose fuel burns to it.
    fn build_makers(&mut self) {
        let mut mk: HashMap<Sig, Vec<usize>> = HashMap::default();
        for (mi, m) in self.machines.iter().enumerate() {
            if let Some(r) = m.recipe {
                for p in self.recipes[r].products.iter() {
                    if self.overflow.contains(&p.sig) {
                        mk.entry(p.sig).or_default().push(mi);
                    }
                }
            }
            if let Some(b) = &m.burner {
                for f in b.fuel.keys() {
                    if let Some(br) = self.burnt_result.get(f) {
                        if self.overflow.contains(br) {
                            let v = mk.entry(*br).or_default();
                            if !v.contains(&mi) {
                                v.push(mi);
                            }
                        }
                    }
                }
            }
        }
        self.makers_of = Some(mk);
    }

    fn full_of(&self, mi: usize, s: Sig) -> bool {
        let m = &self.machines[mi];
        if m.disabled_by_script || !(m.status == Status::FullOutput || m.status == Status::FullBurnt) {
            return false;
        }
        match m.recipe {
            None => true,
            Some(r) => {
                let ps = &self.recipes[r].products;
                ps.len() > 1 || !ps.iter().any(|p| p.sig == s)
            }
        }
    }

    fn surplus(&self, s: Sig, net: usize) -> bool {
        let ms = match self.makers_of.as_ref().and_then(|m| m.get(&s)) {
            Some(v) if !v.is_empty() => v,
            _ => return true,
        };
        let mut on = false;
        for &mi in ms.iter() {
            if self.drops.get(&mi).map(|d| d.contains(&net)).unwrap_or(false) {
                on = true;
                if self.full_of(mi, s) {
                    return true;
                }
            }
        }
        if on {
            return false;
        }
        ms.iter().any(|&mi| self.full_of(mi, s))
    }

    // ---- relief (control.lua relief, relief_scan; CHECK_SCRIPTS.md 4.5) ----------------------------------------

    /// Every 60 ticks (at 30): the relief exits' chests emptied; a machine standing full gets the products that stop
    /// it taken out by the script (down to `keep`), unless its exit does that, while one of its other used products
    /// can still leave.
    pub fn step_relief(&mut self, tick_from: u64, tick_to: u64) {
        let due = (tick_from + 1..=tick_to).any(|t| t % 60 == 30);
        if !due {
            return;
        }
        for &c in self.rx_chests.clone().iter() {
            let items: Vec<(Sig, i64)> = self.containers[c].inv.drain().collect();
            for (s, n) in items {
                inv_add(&mut self.relieved, s, n);
            }
        }
        if self.used_by.is_none() {
            let mut u: HashMap<Sig, usize> = HashMap::default();
            for m in self.machines.iter() {
                if let Some(r) = m.recipe {
                    for ing in self.recipes[r].ingredients.iter() {
                        *u.entry(ing.sig).or_insert(0) += 1;
                    }
                }
            }
            self.used_by = Some(u);
        }
        for mi in 0..self.machines.len() {
            let st = self.machines[mi].status;
            if self.machines[mi].disabled_by_script || !(st == Status::FullOutput || st == Status::FullBurnt) {
                continue;
            }
            let r = match self.machines[mi].recipe {
                Some(r) => r,
                None => continue,
            };
            let (want, blocking) = self.relief_scan(mi, r);
            if want {
                for (sig, fluid_box, keep) in blocking {
                    if self.void_except.contains(&sig) || self.target_items.contains(&sig) {
                        continue;
                    }
                    match fluid_box {
                        Some(bi) => {
                            let b = &mut self.machines[mi].boxes[bi];
                            if b.amount > keep {
                                b.amount = keep;
                            }
                        }
                        None => {
                            if self.rx_done.contains(&mi) {
                                continue;
                            }
                            let n = inv_get(&self.machines[mi].output, sig);
                            let k = keep.max(0.0) as i64;
                            if n > k {
                                inv_add(&mut self.machines[mi].output, sig, -(n - k));
                                inv_add(&mut self.relieved, sig, n - k);
                            }
                        }
                    }
                }
            }
            if st == Status::FullBurnt {
                if let Some(b) = self.machines[mi].burner.as_mut() {
                    b.burnt.clear();
                }
            }
        }
    }

    /// (want, blocking: (product, Some(output box) for a fluid, keep)).
    fn relief_scan(&self, mi: usize, r: usize) -> (bool, Vec<(Sig, Option<usize>, f64)>) {
        let m = &self.machines[mi];
        let rec = &self.recipes[r];
        let own: Vec<Sig> = rec.ingredients.iter().map(|i| i.sig).collect();
        let used = |s: Sig| -> bool {
            let n = self.used_by.as_ref().and_then(|u| u.get(&s)).cloned().unwrap_or(0);
            let mine = if own.contains(&s) { 1 } else { 0 };
            n > mine
        };
        let mult = if m.place_result { 1.0 } else { ((m.speed / rec.energy).ceil() + 1.0).max(2.0) };
        let mut want = false;
        let mut any_used = false;
        let mut blocking: Vec<(Sig, Option<usize>, f64)> = vec![];
        let mut most: Option<(Sig, f64, f64, f64)> = None; // item, ratio, n, amount
        for p in rec.products.iter() {
            if own.contains(&p.sig) {
                continue;
            }
            let amount = if p.amount > 0.0 { p.amount } else { (p.amount_min + p.amount_max) / 2.0 };
            let is_used = used(p.sig);
            if is_used {
                any_used = true;
            }
            if !p.fluid {
                let n = inv_get(&m.output, p.sig) as f64;
                let stack = self.stack_of(p.sig) as f64;
                let expected = amount * p.probability;
                let limit = mult * expected;
                let mut keep = (limit.ceil().min(stack) - amount.ceil().max(1.0)).max(0.0);
                if n > 0.0 && (n >= limit || n + amount > stack) {
                    keep = keep.min((stack - 2.0 * amount.ceil()).max(0.0));
                    blocking.push((p.sig, None, keep));
                } else if is_used {
                    want = true;
                }
                if expected > 0.0 {
                    let ratio = n / expected;
                    if most.map(|x| ratio > x.1).unwrap_or(true) {
                        most = Some((p.sig, ratio, n, amount));
                    }
                }
            } else {
                for (bi, b) in m.boxes.iter().enumerate() {
                    if !matches!(b.kind, BoxKind::Output | BoxKind::InputOutput) {
                        continue;
                    }
                    if b.fluid != Some(p.sig) && b.filter != Some(p.sig) {
                        continue;
                    }
                    if b.cap - b.amount < amount {
                        blocking.push((p.sig, Some(bi), (b.cap - 2.0 * amount).max(0.0)));
                    } else if is_used {
                        want = true;
                    }
                }
            }
        }
        if !any_used {
            want = true;
        }
        if blocking.is_empty() {
            if let Some((s, ratio, n, amount)) = most {
                if ratio >= 1.0 && m.status == Status::FullOutput {
                    blocking.push((s, None, (n - amount).ceil().max(0.0)));
                }
            }
        }
        (want, blocking)
    }

    // ---- loop starters and the carrier kit (CHECK_SCRIPTS.md 4.4, 4.8, 4.9) ------------------------------------

    fn is_short_status(st: Status) -> bool {
        st == Status::NoIngredients || st == Status::NoFluid
    }

    /// seed_tick: every 120 ticks in the warm-up (up to seed_stop), each primed machine standing short gets its loop
    /// items topped up (prime: items to 1 craft for a carrier, 5 for a seed, 2 for its own products; after its first
    /// craft its own products to one craft, seeds within their rate; fluids to twice a craft).
    pub fn step_seeds(&mut self, tick_from: u64, tick_to: u64) {
        let due: Vec<u64> = (tick_from + 1..=tick_to).filter(|t| t % 120 == 0).collect();
        if due.is_empty() {
            return;
        }
        let tick = *due.last().unwrap();
        if (tick >= self.warm_end && !self.seed_through) || tick.saturating_sub(self.t0) > self.seed_stop {
            return;
        }
        for pi in 0..self.primes.len() {
            let mi = self.primes[pi].machine;
            if !Self::is_short_status(self.machines[mi].status) {
                continue;
            }
            let crafted = self.machines[mi].finished > self.primes[pi].pf0;
            if !(crafted || self.primes[pi].topups < 10) {
                continue;
            }
            self.primes[pi].topups += 1;
            let r = match self.machines[mi].recipe {
                Some(r) => r,
                None => continue,
            };
            let rname = self.recipes[r].name.clone();
            let ings = self.recipes[r].ingredients.clone();
            let prods: Vec<String> =
                self.recipes[r].products.iter().map(|p| self.sig.bare(p.sig).to_string()).collect();
            for ing in ings.iter() {
                let name = self.sig.bare(ing.sig).to_string();
                let in_o = prods.contains(&name);
                let in_s = self.seeds.contains(&ing.sig);
                if !(in_o || in_s) {
                    continue;
                }
                let in_c = self.seed_carriers.contains(&ing.sig);
                if !ing.fluid {
                    if crafted && in_c {
                        continue;
                    }
                    let k = if in_c {
                        1.0
                    } else if in_s {
                        5.0
                    } else {
                        2.0
                    };
                    let mut want = (ing.amount * k).ceil() as i64;
                    if crafted && in_o {
                        want = ing.amount as i64;
                    }
                    let held = inv_get(&self.machines[mi].input, ing.sig);
                    let mut add = want - held;
                    if crafted {
                        if let Some(&rate) = self.seed_rates.get(&(rname.clone(), ing.sig)) {
                            let given = inv_get(&self.primes[pi].given, ing.sig);
                            let cap = (rate * 5.0 * (tick - self.t0) as f64 / 60.0 + want as f64 - given as f64).floor()
                                as i64;
                            add = add.min(cap);
                        }
                    }
                    if add > 0 {
                        inv_add(&mut self.machines[mi].input, ing.sig, add);
                        inv_add(&mut self.primes[pi].given, ing.sig, add);
                        inv_add(&mut self.seeded, ing.sig, add);
                    }
                } else {
                    // (the check's prime: the first candidate within the ingredient's range, of a product of the
                    // recipe with its name, the seed temperatures, the fluid's default where the recipe does not
                    // make it; none fits, no fluid)
                    let prods = &self.recipes[r].products;
                    let made = prods.iter().find(|p| p.fluid && p.sig == ing.sig);
                    let mut cands: Vec<f64> = vec![];
                    if let Some(p) = made {
                        cands.push(p.temperature.unwrap_or(*self.fluid_default.get(&ing.sig).unwrap_or(&15.0)));
                    }
                    cands.extend(self.seed_temps.get(&ing.sig).cloned().unwrap_or_default());
                    if made.is_none() {
                        cands.push(*self.fluid_default.get(&ing.sig).unwrap_or(&15.0));
                    }
                    let fits = |t: f64| {
                        ing.min_temp.map(|m| t >= m - 1e-6).unwrap_or(true)
                            && ing.max_temp.map(|m| t <= m + 1e-6).unwrap_or(true)
                    };
                    let temp = match cands.into_iter().find(|&t| fits(t)) {
                        Some(t) => t,
                        None => continue,
                    };
                    for b in self.machines[mi].boxes.iter_mut() {
                        if matches!(b.kind, BoxKind::Input | BoxKind::InputOutput)
                            && b.filter == Some(ing.sig)
                            && (b.amount < ing.amount || b.fluid.is_none())
                        {
                            let set = (2.0 * ing.amount).min(b.cap).max(ing.amount.min(b.cap));
                            inv_add(&mut self.seeded, ing.sig, (set - b.amount).max(0.0) as i64);
                            b.amount = set;
                            b.fluid = Some(ing.sig);
                            b.temp = temp;
                        }
                    }
                }
            }
        }
    }

    /// The carrier kit, every 60 ticks in the warm-up: a machine short of a base carrier (barrel, cage, brick) for
    /// two minutes, while no machine making it stands full of it, gets five minutes of its planned use (a craft at
    /// least).
    pub fn step_kit(&mut self, tick_from: u64, tick_to: u64) {
        if self.carrier_base.is_empty() {
            return;
        }
        let due: Vec<u64> = (tick_from + 1..=tick_to).filter(|t| t % 60 == 0).collect();
        if due.is_empty() {
            return;
        }
        let tick = *due.last().unwrap();
        if tick >= self.warm_end && !self.kit_through {
            return;
        }
        // full[x]
        let mut full: Vec<Sig> = vec![];
        for m in self.machines.iter() {
            if m.status == Status::FullOutput {
                if let Some(r) = m.recipe {
                    for p in self.recipes[r].products.iter() {
                        if p.fluid || inv_get(&m.output, p.sig) > 0 {
                            full.push(p.sig);
                        }
                    }
                }
            }
        }
        for mi in 0..self.machines.len() {
            let m = &self.machines[mi];
            let r = match m.recipe {
                Some(r) => r,
                None => continue,
            };
            // what it is short of now (the check's shortage scan)
            let mut wanted: Vec<Sig> = vec![];
            if !m.disabled_by_script && (Self::is_short_status(m.status) || m.status == Status::NoFuel) {
                for ing in self.recipes[r].ingredients.iter() {
                    if !ing.fluid && (inv_get(&m.input, ing.sig) as f64) < ing.amount {
                        wanted.push(ing.sig);
                    }
                }
            }
            let keys: Vec<(usize, Sig)> = self.cshort.keys().filter(|k| k.0 == mi).cloned().collect();
            for k in keys {
                if !wanted.contains(&k.1) {
                    self.cshort.remove(&k);
                }
            }
            for s in wanted {
                let since = *self.cshort.entry((mi, s)).or_insert(tick);
                if !self.carrier_base.contains(&s) {
                    continue;
                }
                if tick - since >= self.kit_after.unwrap_or(7200) && !full.contains(&s) {
                    let rname = self.recipes[r].name.clone();
                    let a = self.recipes[r].ingredients.iter().find(|i| i.sig == s).map(|i| i.amount).unwrap_or(1.0);
                    let rate = self.demand_of.get(&(rname, s)).cloned().unwrap_or(0.0);
                    let n = a.max((rate * 300.0).ceil()) as i64;
                    inv_add(&mut self.machines[mi].input, s, n);
                    inv_add(&mut self.bootstrapped, s, n);
                    self.cshort.insert((mi, s), tick);
                }
            }
        }
    }
}
