//! Stage 1: targets -> recipe rates (a linear program) -> machine instances, ports, terminals and nets; port of
//! buildPlan and its helpers in src/main/kotlin/plan/Plan.kt.

use crate::config::{ConfigSource, MixedOutput, RunConfiguration, Tuning};
use crate::data::data_model::RootData;
use crate::data::game;
use crate::data::game_constants::{spoils, OVERFLOW_VALVE};
use crate::plan::launches::is_launch;
use crate::plan::lp::{burnt_per_craft, fuel_item, fuel_per_craft, products_per_craft, solve_rates_with, PlanRun};
use crate::plan::model::{
    belt_drop_rate, best_inserter_rate, inserter_count, MachineInstance, Net, Port, ProductionPlan, Rates, Role,
    Terminal, SUSHI_BELT,
};
use crate::plan::modules::{check_modules, module_speed, planned_beacons};
use crate::util::ksum;
use anyhow::Result;
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

/// [build_plan_with], warnings collected in the plan only.
pub fn build_plan(data: &RootData, config: &RunConfiguration, tuning: &Tuning) -> Result<ProductionPlan> {
    build_plan_with(data, config, tuning, &mut |_| {})
}

/// Stage 1: targets -> recipe rates (linear program) -> machine instances, ports, terminals and nets. Runs once per
/// job. Every warning goes to [on_warn] as it comes (and into the plan's warnings).
pub fn build_plan_with(
    data: &RootData,
    config: &RunConfiguration,
    tuning: &Tuning,
    on_warn: &mut dyn FnMut(&str),
) -> Result<ProductionPlan> {
    build_plan_run(data, config, tuning, &PlanRun::default(), on_warn)
}

/// [build_plan_with], run as [run] says (its threads, where its steps go).
pub fn build_plan_run(
    data: &RootData,
    config: &RunConfiguration,
    tuning: &Tuning,
    run: &PlanRun,
    on_warn: &mut dyn FnMut(&str),
) -> Result<ProductionPlan> {
    check_modules(data, config)?;
    let g = game();
    let mut warnings: Vec<String> = Vec::new();
    let mut warn = |w: String| {
        on_warn(&w);
        warnings.push(w);
    };
    let pt = &tuning.planner;
    let lp = solve_rates_with(data, config, pt, run, &mut warn)?;
    let is_fluid = |name: &str| lp.fluids.contains(name);
    let output_of = |item: &str| lp.output.get(item).copied().unwrap_or(0.0);

    // Mixed outputs: surplus items no recipe of the plan uses leave together on one belt per group. (Fuel too: a
    // burner's fuel is no ingredient. Py science 2's fuel rods, burnt by a bhoddos culture, went onto the mixed belt
    // as a leftover and the culture got none.)
    let mut used: HashSet<String> = HashSet::new();
    for (c, _) in &lp.crafts {
        used.extend(c.recipe.ingredients.iter().map(|i| i.name.clone()));
    }
    for (c, _) in &lp.crafts {
        if let Some(f) = fuel_item(data, &c.machine, config)? {
            used.insert(f);
        }
    }
    let listed: HashSet<&str> = config.mixed_outputs.iter().flat_map(|m| m.items.iter().map(|s| s.as_str())).collect();
    // byproducts_mixed: one more group with every item that only leaves.
    let mut mixed_groups: Vec<MixedOutput> = config.mixed_outputs.clone();
    if config.byproducts_mixed {
        let mut items: Vec<String> = lp
            .output
            .iter()
            .filter(|(item, v)| {
                **v > 1e-9
                    && !lp.targets.contains_key(*item)
                    && !used.contains(*item)
                    && !lp.fluids.contains(*item)
                    && !listed.contains(item.as_str())
            })
            .map(|(k, _)| k.clone())
            .collect();
        items.sort();
        mixed_groups.push(MixedOutput { items, edge: "any".into() });
    }
    mixed_groups.retain(|m| !m.items.is_empty());
    let mut mixed: IndexMap<String, String> = IndexMap::new();
    for (k, grp) in mixed_groups.iter().enumerate() {
        for item in &grp.items {
            if output_of(item) <= 1e-9 {
            } else if lp.targets.contains_key(item) {
                warn(format!("mixed output: {} is a target; it leaves on a belt of its own", item));
            } else if used.contains(item) {
                warn(format!("mixed output: {} is also used inside the block; it leaves on a belt of its own", item));
            } else if lp.fluids.contains(item) {
                warn(format!("mixed output: {} is a fluid; it leaves through a pipe", item));
            } else {
                mixed.insert(item.clone(), format!("mixed-{}", k + 1));
            }
        }
    }
    let belt_tier = g.belt_tier_stacked(&config.belt_tier, config.belt_stack_size);

    // 1. Machine instances: ceil(machine-seconds), each with an equal share of its recipe's crafts; more when one
    //    machine would need more inserters than fit around it (a foundry or electromagnetic plant is fast).
    let mut machines: Vec<MachineInstance> = Vec::new();
    let pick_rate0 = best_inserter_rate(&g, config, true, false);
    let drop_rate0 = belt_drop_rate(&g, config);
    let mut crafts: Vec<&(crate::plan::lp::RecipeChoice, f64)> = lp.crafts.iter().collect();
    crafts.sort_by(|a, b| a.0.recipe.name.cmp(&b.0.recipe.name));
    // Utilization per recipe: max_utilization for what makes the targets, times upstream_utilization per level
    // further up the chain (a recipe's level is its longest way down to a target), so a supplier flat out more than
    // covers its consumers flat out.
    let mut level: HashMap<&str, i32> = HashMap::new();
    {
        let makes: Vec<HashSet<&str>> =
            crafts.iter().map(|(c, _)| c.recipe.products.iter().map(|p| p.name.as_str()).collect()).collect();
        let uses: Vec<HashSet<&str>> =
            crafts.iter().map(|(c, _)| c.recipe.ingredients.iter().map(|i| i.name.as_str()).collect()).collect();
        for (k, (c, _)) in crafts.iter().enumerate() {
            if makes[k].iter().any(|p| lp.targets.contains_key(*p)) {
                level.insert(c.recipe.name.as_str(), 0);
            }
        }
        for _ in 0..12 {
            for (k, (c, _)) in crafts.iter().enumerate() {
                let r = c.recipe.name.as_str();
                let down = crafts
                    .iter()
                    .enumerate()
                    .filter_map(|(j, (d, _))| {
                        level
                            .get(d.recipe.name.as_str())
                            .copied()
                            .filter(|_| makes[k].iter().any(|p| uses[j].contains(p)))
                    })
                    .max();
                if let Some(l) = down {
                    if level.get(r).copied().unwrap_or(-1) < (l + 1).min(12) {
                        level.insert(r, (l + 1).min(12));
                    }
                }
            }
        }
    }
    let util_of = |recipe: &str| {
        pt.max_utilization * pt.upstream_utilization.powf(level.get(recipe).copied().unwrap_or(0) as f64)
    };
    let mut extra_for: HashMap<&str, i32> = HashMap::new();
    let duos = tuning.place.duos && config.beacons.is_none() && config.heat.mode == "off";
    let per = pt.di_consumers_per_producer;
    if per > 0 || duos {
        // Counts with the extra machines so far: more consumers above want more producers below (until stable).
        let mut count: HashMap<&str, i32> = crafts
            .iter()
            .map(|(c, x)| {
                let n = 1.max((x * c.machine_time() / util_of(&c.recipe.name) - 1e-6).ceil() as i32);
                (c.recipe.name.as_str(), n)
            })
            .collect();
        // Consumers of each main product, in the crafts' order.
        let users_of = |main: &str| -> Vec<usize> {
            crafts
                .iter()
                .enumerate()
                .filter(|(_, (d, _))| d.recipe.ingredients.iter().any(|i| i.name == main && !i.is_fluid()))
                .map(|(j, _)| j)
                .collect()
        };
        for _ in 0..crafts.len() {
            let mut changed = false;
            for (c, _) in crafts.iter() {
                let Some(main) = c.recipe.main_product.as_ref().map(|m| m.name.as_str()) else { continue };
                if is_fluid(main)
                    || lp.targets.contains_key(main)
                    || output_of(main) > 1e-9
                    || c.recipe.products.len() > 1
                {
                    continue;
                }
                let users = users_of(main);
                let consumers: i32 = users.iter().map(|&j| count[crafts[j].0.recipe.name.as_str()]).sum();
                let mut want = if per > 0 { (consumers as f64 / per as f64 - 1e-9).ceil() as i32 } else { 0 };
                // A producer that cannot feed two consumers (an engine for chemical science) gets one consumer to
                // itself: shared, it would also put its spare on a belt for another, and that belt's inserter takes
                // from the machine whenever the belt has room, starving the consumer beside it.
                if users.len() == 1 {
                    let (d, xd) = crafts[users[0]];
                    let nd = count[d.recipe.name.as_str()];
                    let amount: f64 = d.recipe.ingredients.iter().filter(|i| i.name == main).map(|i| i.amount).sum();
                    let per_consumer = xd / nd as f64 * amount;
                    let full = products_per_craft(data, c, config).get(main).copied().unwrap_or(0.0) / c.machine_time();
                    if per > 0 && per_consumer > full / 2.0 + 1e-9 && per_consumer <= full + 1e-9 {
                        want = want.max(nd);
                    } else if per_consumer > full + 1e-9 && per_consumer <= 2.0 * full + 1e-9 {
                        // A consumer that needs more than one producer's full output (a circuit assembler needs 1.5
                        // cable assemblers) gets two of its own, one on each side: cable, circuit, cable.
                        want = want.max(2 * nd);
                    }
                }
                let r = c.recipe.name.as_str();
                if want > count[r] {
                    extra_for.insert(r, want);
                    count.insert(r, want);
                    changed = true;
                }
            }
            // (A pass that changes nothing leaves every later pass the same.)
            if !changed {
                break;
            }
        }
    }
    for (c, x) in crafts.iter().map(|e| (&e.0, e.1)) {
        let r = c.recipe;
        let e = &data.entities[&c.machine];
        let fluid_ingredients: Vec<_> = r.ingredients.iter().filter(|i| i.is_fluid()).collect();
        let fluid_products: Vec<_> = r.products.iter().filter(|p| p.type_ == "fluid").collect();
        let fi = fuel_item(data, &c.machine, config)?;
        let fuel = fuel_per_craft(data, c, fi.as_deref())?;
        let main = r.main_product.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| r.products[0].name.clone());
        // A burner's fuel leaves its burnt result (Py: ash), taken out like any product.
        let mut products_per = products_per_craft(data, c, config);
        if let Some((b, n)) = burnt_per_craft(data, fi.as_deref(), fuel) {
            *products_per.entry(b).or_insert(0.0) += n;
        }
        // A fuel fluid (a machine that burns one) comes by pipe into its own box; fuel items by inserter.
        let fuel_fluid = fi.clone().filter(|f| fuel > 0.0 && is_fluid(f));
        let mut demand_per: Rates = IndexMap::new();
        for i in r.ingredients.iter().filter(|i| !i.is_fluid()) {
            *demand_per.entry(i.name.clone()).or_insert(0.0) += i.amount;
        }
        if fuel > 0.0 && fuel_fluid.is_none() {
            *demand_per.entry(fi.clone().unwrap()).or_insert(0.0) += fuel;
        }
        // A rocket silo launches what it builds: no product leaves it. A silo's parts are launched; a payload's
        // launch products come back out (see with_launch_products).
        let launched = g.launches(&c.machine) && !is_launch(&r.name);
        let mut item_out: Rates = IndexMap::new();
        if !launched {
            for (p, v) in &products_per {
                if fluid_products.iter().any(|f| f.name == *p) || *v <= 1e-12 {
                    continue;
                }
                // Products that go on one mixed belt leave through one inserter (count them as one).
                *item_out.entry(mixed.get(p).cloned().unwrap_or_else(|| p.clone())).or_insert(0.0) += v;
            }
        }
        let inserters = |n: i32| -> i32 {
            demand_per.values().map(|a| inserter_count(x * a / n as f64, pick_rate0)).sum::<i32>()
                + item_out.values().map(|a| inserter_count(x * a / n as f64, drop_rate0)).sum::<i32>()
        };
        // A beaconed machine in the lattice has one side against its beacon row: no belt-fed inserter goes there.
        let beacon_side = if pt.beacon_side
            && config.beacons.as_ref().is_some_and(|b| b.mode == "lattice")
            && planned_beacons(data, config, r, &c.machine) > 0
        {
            e.width().max(e.height())
        } else {
            0
        };
        let room = ((demand_per.len() + item_out.len()) as i32).max(
            (pt.access_share
                * (2 * (e.width() + e.height())
                    - beacon_side
                    - fluid_ingredients.len() as i32
                    - fluid_products.len() as i32) as f64) as i32,
        );
        let base = 1.max((x * c.machine_time() / util_of(&r.name) - 1e-6).ceil() as i32);
        let di = base.max(extra_for.get(r.name.as_str()).copied().unwrap_or(0));
        if di > base {
            warn(format!("{}: {} more {} than its rate needs, for direct insertion", r.name, di - base, c.machine));
        }
        let mut n = di;
        while inserters(n) > room && n < base * 20 {
            n += 1;
        }
        if n > di {
            warn(format!(
                "{}: {} more {} than its rate needs, so each one's inserters fit around it",
                r.name,
                n - di,
                c.machine
            ));
        }
        let crafts_each = x / n as f64;
        let ins_cap: Vec<f64> = demand_per
            .values()
            .filter(|a| **a > 1e-12)
            .map(|a| inserter_count(crafts_each * a, pick_rate0) as f64 * pick_rate0 / a)
            .chain(item_out.values().map(|a| inserter_count(crafts_each * a, drop_rate0) as f64 * drop_rate0 / a))
            .collect();
        let cap = ins_cap.iter().copied().fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.min(v))));
        let max_crafts = crafts_each.max((1.0 / c.machine_time()).min(cap.unwrap_or(f64::MAX)));
        let products: Rates = if launched {
            IndexMap::new()
        } else {
            products_per.iter().map(|(k, v)| (k.clone(), crafts_each * v)).collect()
        };
        let demand: Rates = demand_per.iter().map(|(k, v)| (k.clone(), crafts_each * v)).collect();
        let beacons = planned_beacons(data, config, r, &c.machine);
        let beacon_crafts: Vec<f64> = if beacons == 0 {
            Vec::new()
        } else {
            (0..=beacons).map(|k| module_speed(data, config, r, &c.machine, k) / r.energy).collect()
        };
        let mut fluid_demand: Rates = IndexMap::new();
        for i in &fluid_ingredients {
            *fluid_demand.entry(i.name.clone()).or_insert(0.0) += i.amount;
        }
        for v in fluid_demand.values_mut() {
            *v *= crafts_each;
        }
        if let Some(ff) = &fuel_fluid {
            *fluid_demand.entry(ff.clone()).or_insert(0.0) += crafts_each * fuel;
        }
        let (mut fluid_in, fluid_out) = data.fluid_boxes(r, Some(&c.machine));
        if let (Some(ff), Some(bx)) = (&fuel_fluid, g.fuel_input_index(&c.machine)) {
            fluid_in.insert(ff.clone(), bx);
        }
        for _ in 0..n {
            machines.push(MachineInstance {
                id: machines.len() as i32,
                recipe: r.name.clone(),
                machine: c.machine.clone(),
                w: e.width(),
                h: e.height(),
                needs_fluid: fluid_ingredients.first().map(|i| i.name.clone()),
                output_rate: products.get(&main).copied().unwrap_or(0.0),
                product: main.clone(),
                demand: demand.clone(),
                products: products.clone(),
                fluid_demand: fluid_demand.clone(),
                fluid_in: fluid_in.clone(),
                fluid_out: fluid_out.clone(),
                crafts: crafts_each,
                max_crafts,
                beacons,
                beacon_crafts: beacon_crafts.clone(),
            });
        }
    }

    // 2. Ports: one per supplied item or fluid, the union of its configured sources (whole perimeter if none); and,
    //    in port mode, one per item or fluid leaving the block (fluids always leave through a port).
    let mut ports: Vec<Port> = Vec::new();
    let specs_or_any = |list: &[ConfigSource], item: &str| -> Vec<ConfigSource> {
        let specs: Vec<ConfigSource> = list.iter().filter(|s| s.name == item).cloned().collect();
        if specs.is_empty() {
            vec![ConfigSource { edge: Some("any".into()), ..ConfigSource::new(item) }]
        } else {
            specs
        }
    };
    let mut supplied: Vec<&String> = lp.supply.keys().collect();
    supplied.sort();
    for item in supplied {
        if !config.sources.iter().any(|s| s.name == *item) {
            warn(format!("no source configured for input '{}'; it may enter anywhere on the box edge", item));
        }
        let mut p = Port::new(ports.len() as i32, item.clone(), specs_or_any(&config.sources, item));
        p.fluid = is_fluid(item);
        ports.push(p);
    }
    let port_mode = config.sinks.mode == "port";
    // Launched in rocket silos (rocket parts): counted, but nothing to carry.
    let mut launched: Rates = IndexMap::new();
    for (c, _) in &crafts {
        if g.launches(&c.machine) && !is_launch(&c.recipe.name) {
            for p in &c.recipe.products {
                launched.insert(p.name.clone(), output_of(&p.name));
            }
        }
    }
    launched.retain(|_, v| *v > 1e-12);
    let outputs: Rates =
        lp.output.iter().filter(|(k, _)| !launched.contains_key(*k)).map(|(k, v)| (k.clone(), *v)).collect();
    // The sushi loop (SushiConfig): items the machines make and use up, fewer than max_rate per second made in all. A
    // machine puts at most one of them on it (its inserter's gate is on that item): the rarest first. They get nets
    // like any item here; plan::sushi folds them into the loop, for the whole box or block by block.
    let mut sushi: IndexMap<String, String> = IndexMap::new();
    if let Some(s) = &config.sushi {
        let made_of = |i: &str| ksum(machines.iter().map(|m| m.products.get(i).copied().unwrap_or(0.0)));
        let used: BTreeSet<&str> = machines.iter().flat_map(|m| m.demand.keys().map(|k| k.as_str())).collect();
        let makers = |i: &str| -> Vec<&MachineInstance> {
            machines.iter().filter(|m| m.products.get(i).copied().unwrap_or(0.0) > 1e-12).collect()
        };
        // Every maker also takes it: a catalyst, which gets a priming input instead.
        let catalyst = |i: &str| makers(i).iter().all(|m| m.demand.contains_key(i));
        // A recycler takes whatever reaches it: its inserters are filtered to its own item.
        let recycled = |i: &str| machines.iter().any(|m| m.machine == "recycler" && m.demand.contains_key(i));
        let mut candidates: Vec<(f64, &str)> = used
            .into_iter()
            .map(|i| (made_of(i), i))
            .filter(|&(made, item)| {
                made > 1e-12
                    && made < s.max_rate
                    && output_of(item) <= 1e-9
                    && !is_fluid(item)
                    && !lp.targets.contains_key(item)
                    && !lp.supply.contains_key(item)
                    && !mixed.contains_key(item)
                    && !lp.rings.contains(item)
                    && !spoils(item)
                    && !catalyst(item)
                    && !recycled(item)
            })
            .collect();
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        let mut gated: HashSet<i32> = HashSet::new();
        for (_, item) in candidates {
            let by = makers(item);
            if by.iter().any(|m| gated.contains(&m.id)) {
                continue;
            }
            gated.extend(by.iter().map(|m| m.id));
            sushi.insert(item.to_string(), SUSHI_BELT.to_string());
        }
        sushi.sort_keys();
    }
    let mut out_items: Vec<&String> = outputs.keys().collect();
    out_items.sort();
    for item in out_items
        .into_iter()
        .filter(|i| (port_mode || is_fluid(i)) && !mixed.contains_key(*i) && !sushi.contains_key(*i))
    {
        let mut p = Port::new(ports.len() as i32, item.clone(), specs_or_any(&config.outputs, item));
        p.fluid = is_fluid(item);
        p.output = true;
        ports.push(p);
    }
    let mixed_names: Vec<String> = mixed.values().cloned().collect::<IndexSet<_>>().into_iter().collect();
    for name in &mixed_names {
        let k: usize = name.trim_start_matches("mixed-").parse::<usize>().expect("mixed belt name") - 1;
        let mut p = Port::new(
            ports.len() as i32,
            name.clone(),
            vec![ConfigSource { edge: Some(mixed_groups[k].edge.clone()), ..ConfigSource::new(name.clone()) }],
        );
        p.output = true;
        ports.push(p);
    }
    // Overflows: a 0/s output for by-products of production loops (see [overflow_items]).
    let overflow: BTreeSet<String> = if config.byproduct_overflow == "off" {
        BTreeSet::new()
    } else {
        let leaving: HashSet<&str> =
            outputs.keys().chain(mixed.keys()).chain(sushi.keys()).map(|s| s.as_str()).collect();
        let supplied: HashSet<&str> = lp.supply.keys().map(|s| s.as_str()).collect();
        overflow_items(&machines, &supplied, &leaving, config.byproduct_overflow == "all")
            .into_iter()
            .filter(|it| {
                if is_fluid(it) {
                    data.items.contains_key(OVERFLOW_VALVE)
                } else {
                    port_mode && config.byproduct_overflow == "all"
                }
            })
            .collect()
    };
    for item in &overflow {
        let mut p = Port::new(ports.len() as i32, item.clone(), specs_or_any(&config.outputs, item));
        p.fluid = is_fluid(item);
        p.output = true;
        ports.push(p);
    }
    if !overflow.is_empty() {
        warn(format!(
            "overflow outputs (0/s; what their users do not take leaves{}): {}",
            if overflow.iter().any(|i| is_fluid(i)) { ", fluids through an overflow valve" } else { "" },
            overflow.iter().cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    // Catalysts nobody else makes or brings: a 0/s input to fill the loop once (see [Port::priming]).
    {
        let made: BTreeSet<&String> = machines.iter().flat_map(|m| m.products.keys()).collect();
        let candidates: Vec<String> = made
            .into_iter()
            .filter(|i| {
                !lp.supply.contains_key(*i)
                    && !outputs.contains_key(*i)
                    && !mixed.contains_key(*i)
                    && !sushi.contains_key(*i)
            })
            .cloned()
            .collect();
        for item in candidates {
            let producers = machines.iter().filter(|m| m.products.get(&item).copied().unwrap_or(0.0) > 1e-12);
            let all_take = producers
                .into_iter()
                .all(|m| m.demand.get(&item).or(m.fluid_demand.get(&item)).copied().unwrap_or(0.0) > 1e-12);
            if all_take {
                let mut p = Port::new(ports.len() as i32, item.clone(), specs_or_any(&config.sources, &item));
                p.fluid = is_fluid(&item);
                p.priming = true;
                ports.push(p);
                warn(format!("{} is a catalyst nothing else makes: fill its loop once through its 0/s input", item));
            }
        }
    }
    let mut seen_sources: IndexSet<&str> = IndexSet::new();
    for s in &config.sources {
        seen_sources.insert(s.name.as_str());
    }
    for s in seen_sources {
        if !lp.supply.contains_key(s) && !ports.iter().any(|p| p.item == s) {
            warn(format!("source '{}' is configured but not an input of this job", s));
        }
    }

    // 3. Terminals and nets per item and fluid.
    let mut terminals: Vec<Terminal> = Vec::new();
    let mut nets: Vec<Net> = Vec::new();
    let drop_rate = belt_drop_rate(&g, config);
    let pick_rate = best_inserter_rate(&g, config, true, false);
    let add_terminal = |terminals: &mut Vec<Terminal>,
                        role: Role,
                        item: &str,
                        rate: f64,
                        k: i32,
                        machine: Option<i32>,
                        port: Option<i32>| {
        let t = Terminal {
            id: terminals.len() as i32,
            role,
            item: item.to_string(),
            rate,
            k,
            machine,
            port,
            fluid: is_fluid(item),
        };
        terminals.push(t);
        terminals.len() as i32 - 1
    };
    let mut items: IndexSet<String> = IndexSet::new();
    for m in &machines {
        items.extend(m.products.keys().cloned());
    }
    for m in &machines {
        items.extend(m.demand.keys().cloned());
        items.extend(m.fluid_demand.keys().cloned());
    }
    items.extend(lp.supply.keys().cloned());
    let belts_for =
        |flow: f64| 1.max((flow / (tuning.net.belt_utilisation * belt_tier.throughput) - 1e-9).ceil() as i32);
    for item in items.iter().filter(|i| !mixed.contains_key(*i)) {
        let fluid = is_fluid(item);
        let takes = |m: &MachineInstance| m.demand.get(item).or(m.fluid_demand.get(item)).copied().unwrap_or(0.0);
        let producers: Vec<&MachineInstance> =
            machines.iter().filter(|m| m.products.get(item).copied().unwrap_or(0.0) > 1e-12).collect();
        let consumers: Vec<&MachineInstance> = machines.iter().filter(|m| takes(m) > 1e-12).collect();
        let out_total = outputs.get(item).copied().unwrap_or(0.0);
        let mut net_terminals: Vec<i32> = Vec::new();
        let produced: f64 = producers.iter().map(|m| m.products[item]).sum();
        let out_port = ports.iter().find(|p| p.item == *item && p.output).map(|p| p.id);
        for m in &producers {
            let made = m.products[item];
            // Chest mode: what leaves the block is split over producers in proportion to what they make.
            let chest_share = if out_port.is_none() && produced > 0.0 { out_total * made / produced } else { 0.0 };
            if chest_share > 1e-9 {
                add_terminal(
                    &mut terminals,
                    Role::Sink,
                    item,
                    chest_share,
                    inserter_count(chest_share, drop_rate),
                    Some(m.id),
                    None,
                );
            }
            let belt_share = made - chest_share;
            if (!consumers.is_empty() || out_port.is_some()) && belt_share > 1e-9 {
                let k = if fluid { 1 } else { inserter_count(belt_share, drop_rate) };
                net_terminals.push(add_terminal(&mut terminals, Role::Producer, item, belt_share, k, Some(m.id), None));
            }
        }
        if let Some(p) = ports.iter().find(|p| p.item == *item && !p.output) {
            let rate = lp.supply.get(item).copied().unwrap_or(0.0);
            net_terminals.push(add_terminal(&mut terminals, Role::Source, item, rate, 1, None, Some(p.id)));
        }
        if let Some(op) = out_port {
            if out_total > 1e-9 || overflow.contains(item) {
                net_terminals.push(add_terminal(&mut terminals, Role::Output, item, out_total, 1, None, Some(op)));
            }
        }
        for m in &consumers {
            let need = takes(m);
            let k = if fluid { 1 } else { inserter_count(need, pick_rate) };
            net_terminals.push(add_terminal(&mut terminals, Role::Consumer, item, need, k, Some(m.id), None));
        }
        let is_taker = |t: &Terminal| t.role == Role::Consumer || t.role == Role::Output;
        let takers = net_terminals.iter().any(|&t| is_taker(&terminals[t as usize]));
        if net_terminals.len() >= 2 && takers {
            let flow: f64 =
                net_terminals.iter().map(|&t| &terminals[t as usize]).filter(|t| is_taker(t)).map(|t| t.rate).sum();
            let belts = if fluid { 1 } else { belts_for(flow) };
            nets.push(Net {
                id: nets.len() as i32,
                item: item.clone(),
                flow,
                terminals: net_terminals,
                belt_count: belts,
                lane_pair: None,
                fluid,
            });
        }
    }

    // Each mixed belt: every machine making some of its items puts them all on it; it ends at its port.
    for name in &mixed_names {
        let mut net_terminals: Vec<i32> = Vec::new();
        for m in &machines {
            let made: f64 = m.products.iter().filter(|(k, _)| mixed.get(*k) == Some(name)).map(|(_, v)| *v).sum();
            if made > 1e-9 {
                net_terminals.push(add_terminal(
                    &mut terminals,
                    Role::Producer,
                    name,
                    made,
                    inserter_count(made, drop_rate),
                    Some(m.id),
                    None,
                ));
            }
        }
        let total: f64 = mixed.iter().filter(|(_, v)| *v == name).map(|(k, _)| output_of(k)).sum();
        let port = ports.iter().find(|p| p.item == *name).expect("mixed belt port").id;
        net_terminals.push(add_terminal(&mut terminals, Role::Output, name, total, 1, None, Some(port)));
        nets.push(Net {
            id: nets.len() as i32,
            item: name.clone(),
            flow: total,
            terminals: net_terminals,
            belt_count: belts_for(total),
            lane_pair: None,
            fluid: false,
        });
    }

    let supplied: HashSet<&str> = lp.supply.keys().map(|s| s.as_str()).collect();
    let seeds = loop_seeds(&machines, &supplied, &|m| !g.takes_recipe(m));
    if !seeds.is_empty() {
        warn(format!("production loops start only with some {} in them: put a few in by hand once", seeds.join(", ")));
    }
    let carriers = loop_carriers(&machines, &supplied);
    let fluid_rates: Rates = lp.supply.iter().filter(|(k, _)| is_fluid(k)).map(|(k, v)| (k.clone(), *v)).collect();
    let recipe_rates: Rates = lp
        .crafts
        .iter()
        .map(|(c, x)| {
            (c.recipe.name.clone(), x * c.recipe.main_product.as_ref().map(|m| m.expected_amount()).unwrap_or(1.0))
        })
        .collect();
    let utilization: Rates = crafts.iter().map(|(c, _)| (c.recipe.name.clone(), util_of(&c.recipe.name))).collect();
    let seed_carriers: Vec<String> = seeds.iter().filter(|s| carriers.contains(s.as_str())).cloned().collect();
    let margin = if !lp.rings.is_empty() || pt.margin > 0.0 { pt.margin } else { 0.0 };
    Ok(ProductionPlan {
        machines,
        ports,
        terminals,
        nets,
        raw_rates: lp.supply.clone(),
        fluid_rates,
        recipe_rates,
        belt_tier: config.belt_tier.clone(),
        warnings,
        outputs,
        belt_stack: config.belt_stack_size,
        mixed,
        sushi: IndexMap::new(),
        sushi_items: sushi.into_keys().collect(),
        utilization,
        headroom: if pt.headroom_check { pt.max_utilization } else { 1.0 },
        launched,
        seeds,
        seed_carriers,
        margin,
        rings: lp.rings.iter().cloned().collect(),
    })
}

/// What a machine takes of [item] per second (items, else fluids), 0 for none.
fn takes_of(m: &MachineInstance, item: &str) -> f64 {
    m.demand.get(item).or(m.fluid_demand.get(item)).copied().unwrap_or(0.0)
}

/// Items and fluids a machine takes.
fn takes_set(m: &MachineInstance) -> impl Iterator<Item = &String> {
    m.demand.keys().chain(m.fluid_demand.keys())
}

type Graph = HashMap<String, BTreeSet<String>>;

/// Items made inside (less [supplied]) and the graph ingredient -> product over them (a recipe's own catalysts left
/// out).
fn loop_graph(machines: &[MachineInstance], supplied: &HashSet<&str>) -> (BTreeSet<String>, Graph) {
    let made: BTreeSet<String> = machines
        .iter()
        .flat_map(|m| m.products.iter().filter(|(_, v)| **v > 1e-12).map(|(k, _)| k.clone()))
        .filter(|k| !supplied.contains(k.as_str()))
        .collect();
    let mut next: Graph = HashMap::new();
    for m in machines {
        let ins: Vec<&String> = takes_set(m).filter(|i| made.contains(*i)).collect();
        let outs: Vec<&String> =
            m.products.iter().filter(|(k, v)| **v > 1e-12 && made.contains(*k)).map(|(k, _)| k).collect();
        for i in &ins {
            for o in &outs {
                if o != i {
                    next.entry((*i).clone()).or_default().insert((*o).clone());
                }
            }
        }
    }
    (made, next)
}

/// Strongly connected parts of the graph [next] over [nodes] with more than one item (Tarjan).
fn strongly_connected(nodes: &BTreeSet<String>, next: &Graph) -> Vec<BTreeSet<String>> {
    struct T<'g> {
        nodes: &'g BTreeSet<String>,
        next: &'g Graph,
        counter: i32,
        index: HashMap<&'g str, i32>,
        low: HashMap<&'g str, i32>,
        stack: Vec<&'g str>,
        on: HashSet<&'g str>,
        out: Vec<BTreeSet<String>>,
    }
    impl<'g> T<'g> {
        fn visit(&mut self, v: &'g str) {
            self.index.insert(v, self.counter);
            self.low.insert(v, self.counter);
            self.counter += 1;
            self.stack.push(v);
            self.on.insert(v);
            let next: &'g Graph = self.next;
            if let Some(ws) = next.get(v) {
                for w in ws {
                    let w = w.as_str();
                    if !self.nodes.contains(w) {
                        continue;
                    }
                    if !self.index.contains_key(w) {
                        self.visit(w);
                        let lw = self.low[w];
                        let lv = self.low.get_mut(v).unwrap();
                        *lv = (*lv).min(lw);
                    } else if self.on.contains(w) {
                        let iw = self.index[w];
                        let lv = self.low.get_mut(v).unwrap();
                        *lv = (*lv).min(iw);
                    }
                }
            }
            if self.low[v] == self.index[v] {
                let mut part = BTreeSet::new();
                loop {
                    let w = self.stack.pop().unwrap();
                    self.on.remove(w);
                    part.insert(w.to_string());
                    if w == v {
                        break;
                    }
                }
                if part.len() > 1 {
                    self.out.push(part);
                }
            }
        }
    }
    // Nodes are in the graph's own key space; [next] holds owned strings for every node it names.
    let mut t = T {
        nodes,
        next,
        counter: 0,
        index: HashMap::new(),
        low: HashMap::new(),
        stack: Vec::new(),
        on: HashSet::new(),
        out: Vec::new(),
    };
    for v in nodes {
        if !t.index.contains_key(v.as_str()) {
            t.visit(v.as_str());
        }
    }
    t.out
}

/// Items of production loops that their loop only passes round one for one (see [carrier]).
pub fn loop_carriers(machines: &[MachineInstance], supplied: &HashSet<&str>) -> HashSet<String> {
    let (made, next) = loop_graph(machines, supplied);
    let mut loop_of: HashMap<String, BTreeSet<String>> = HashMap::new();
    for s in strongly_connected(&made, &next) {
        for i in &s {
            loop_of.insert(i.clone(), s.clone());
        }
    }
    loop_of.keys().filter(|p| carrier(p, machines, &loop_of)).cloned().collect()
}

/// Seeds for production loops. Pyanodon's farms feed each other: fertilizer needs bones, bones come from zipir
/// carcasses, carcasses need fawogae substrate, its moss needs limestone from seaweed, and seaweed needs fertilizer. A
/// new build of such a loop has none of it anywhere and never starts (a 58-machine Py science 1 layout stood with
/// every machine idle). Items made inside, by several recipes in turn, form loops (strongly connected parts of the
/// graph ingredient -> product over the [machines], leaving out what also comes in through [supplied] and a recipe's
/// own catalysts, which get priming inputs instead); per loop, items are taken out, the one most loops run through
/// first, until no loop is left: a few of each of those, put in once, start every loop.
pub fn loop_seeds(
    machines: &[MachineInstance],
    supplied: &HashSet<&str>,
    recipe_less: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let (made, next) = loop_graph(machines, supplied);
    // An item only machines without a set recipe take (Py's barrel machine is a furnace: it picks its recipe from
    // what it is given) cannot be put in by hand or by the in-game check: another item of the loop is the seed.
    let mut takers: HashMap<&str, Vec<&MachineInstance>> = HashMap::new();
    for m in machines {
        for i in takes_set(m) {
            takers.entry(i.as_str()).or_default().push(m);
        }
    }
    let placeable = |item: &str| takers.get(item).is_some_and(|ms| ms.iter().any(|m| !recipe_less(&m.machine)));
    let mut seeds: BTreeSet<String> = BTreeSet::new();
    let mut todo: VecDeque<BTreeSet<String>> = strongly_connected(&made, &next).into();
    while let Some(part) = todo.pop_front() {
        let key = |v: &String| {
            let in_deg = part.iter().filter(|u| next.get(*u).is_some_and(|n| n.contains(v))).count();
            let out_deg = next.get(v).map(|n| n.iter().filter(|w| part.contains(*w)).count()).unwrap_or(0);
            (placeable(v), in_deg * out_deg)
        };
        // The greatest by (placeable, in x out degree, name).
        let seed = part.iter().max_by(|a, b| key(a).cmp(&key(b)).then_with(|| a.cmp(b))).unwrap().clone();
        let rest: BTreeSet<String> = part.iter().filter(|v| **v != seed).cloned().collect();
        seeds.insert(seed);
        todo.extend(strongly_connected(&rest, &next));
    }
    seeds.into_iter().collect()
}

/// Overflows. A machine with several products stops when any of them backs up. Where one of them goes into a
/// production loop (or comes out of one) its users may not take it for a long while: the loop has not started yet,
/// or runs slower for a time. Pyanodon's tar distillation gives carbon dioxide besides the aromatics a loop needs;
/// the CO2's users were in loops not yet running, so its pipe filled, tar distillation stopped, and so did every
/// loop. Such an item also gets an output of 0/s that takes only what its users leave (a belt past them that ends at
/// the port; for a fluid, an overflow valve at the port, which lets fluid out only above 80% full). Items a machine
/// also takes back (its catalysts) and items already leaving are left out. With [coupled], also every product of a
/// machine whose other products have users, loops or not: Py science 1's moss farm makes moss and coarse in one
/// craft; its moss backed up behind a science lab waiting for flasks, and the coarse it then stopped making was where
/// the flasks' iron oxide came from.
pub fn overflow_items(
    machines: &[MachineInstance],
    supplied: &HashSet<&str>,
    leaving: &HashSet<&str>,
    coupled: bool,
) -> BTreeSet<String> {
    let (made, next) = loop_graph(machines, supplied);
    let loops = strongly_connected(&made, &next);
    let in_loops: HashSet<&str> = loops.iter().flatten().map(|s| s.as_str()).collect();
    if in_loops.is_empty() && !coupled {
        return BTreeSet::new();
    }
    let in_loop = |m: &MachineInstance| {
        m.products.keys().any(|p| in_loops.contains(p.as_str())) && takes_set(m).any(|i| in_loops.contains(i.as_str()))
    };
    let mut loop_of: HashMap<String, BTreeSet<String>> = HashMap::new();
    for s in &loops {
        for i in s {
            loop_of.insert(i.clone(), s.clone());
        }
    }
    let users_of = |p: &str| -> Vec<&MachineInstance> { machines.iter().filter(|m| takes_of(m, p) > 1e-12).collect() };
    // Items made from [x], directly or further on.
    let mut downstream: HashMap<String, HashSet<String>> = HashMap::new();
    let mut below = |x: &str| -> HashSet<String> {
        downstream
            .entry(x.to_string())
            .or_insert_with(|| {
                let mut seen: HashSet<String> = HashSet::from([x.to_string()]);
                let mut todo: VecDeque<String> = VecDeque::from([x.to_string()]);
                while let Some(v) = todo.pop_front() {
                    for w in next.get(&v).into_iter().flatten() {
                        if seen.insert(w.clone()) {
                            todo.push_back(w.clone());
                        }
                    }
                }
                seen
            })
            .clone()
    };
    // The product that stops [m] when it backs up (no overflow for being made beside the others): else nothing ever
    // does, and a machine whose every product has a way out runs flat out on inputs it shares (Py logistic science: a
    // sand washer at 16 times its plan, its pure sand overflowing, its sand extractor eating the iron sticks the other
    // extractor needed). The main product, else the most used, all of it used, whose users do not wait on anything
    // made from the machine's other products: when it stops them too, its users wait for ever (Py science 1's moss
    // farm). None such: every product keeps its way out.
    let mut stopper = |m: &MachineInstance, products: &[&String]| -> Option<String> {
        let mut order: Vec<&String> = products.to_vec();
        let used = |p: &str| -> f64 { users_of(p).iter().map(|u| takes_of(u, p)).sum() };
        // (Stable, most used first, as Kotlin's sortedByDescending.)
        order.sort_by(|a, b| used(b).partial_cmp(&used(a)).unwrap_or(std::cmp::Ordering::Equal));
        let mut cands: Vec<&String> = vec![&m.product];
        for p in order {
            if !cands.contains(&p) {
                cands.push(p);
            }
        }
        for d in cands {
            let ok = products.contains(&d)
                && !leaving.contains(d.as_str())
                && !takes_set(m).any(|i| i == d)
                && !users_of(d).is_empty()
                // (nor into a loop, whose users may not run for a long while: Py's tar distillation stopped by its CO2)
                && !in_loops.contains(d.as_str())
                && !users_of(d).iter().any(|u| in_loop(u))
                && products.iter().filter(|o| **o != d).all(|o| {
                    let b = below(o);
                    !users_of(d).iter().any(|u| takes_set(u).any(|i| b.contains(i)))
                });
            if ok {
                return Some(d.clone());
            }
        }
        None
    };
    let multi: Vec<(&MachineInstance, Vec<&String>)> = machines
        .iter()
        .filter_map(|m| {
            let ps: Vec<&String> = m.products.iter().filter(|(_, v)| **v > 1e-12).map(|(k, _)| k).collect();
            (ps.len() >= 2).then_some((m, ps))
        })
        .collect();
    // An item that stops every machine making it beside others (one that is another machine's co-product keeps its
    // way out: a machine standing for good is worse than one running ahead).
    let mut by_item: HashMap<String, bool> = HashMap::new();
    for (m, ps) in &multi {
        let s = stopper(m, ps);
        for p in ps {
            let e = by_item.entry((*p).clone()).or_insert(true);
            *e = *e && s.as_deref() == Some(p.as_str());
        }
    }
    let stoppers: HashSet<String> = by_item.into_iter().filter(|(_, v)| *v).map(|(k, _)| k).collect();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for (m, products) in &multi {
        for p in products {
            if takes_set(m).any(|i| i == *p)
                || leaving.contains(p.as_str())
                || supplied.contains(p.as_str())
                || carrier(p, machines, &loop_of)
            {
                continue;
            }
            let users = users_of(p);
            let stops = stoppers.contains(*p) && !in_loops.contains(p.as_str());
            let others_used = coupled && products.iter().any(|o| o != p && !users_of(o).is_empty());
            if !users.is_empty()
                && (in_loops.contains(p.as_str())
                    || (!stops && (in_loop(m) || users.iter().any(|u| in_loop(u)) || others_used)))
            {
                out.insert((*p).clone());
            }
        }
    }
    out
}

/// Whether [p] only goes round its loop: every machine that makes it turns another item of the same loop into it one
/// for one (Py's heat bricks: stone -> warm -> warmer -> hot -> stone; barrels filled and emptied; cages). The loop
/// holds as many as were put in, so an overflow would only drain it: the belt runs on past its users to the edge,
/// and whatever passes them while they are full is gone for good (Py science 2's brick ring starved that way).
fn carrier(p: &str, machines: &[MachineInstance], loop_of: &HashMap<String, BTreeSet<String>>) -> bool {
    let Some(ring) = loop_of.get(p) else { return false };
    let same = |a: f64, b: f64| (a - b).abs() <= 1e-6 * a.max(b) + 1e-12;
    let takes_loop = |m: &MachineInstance| takes_set(m).any(|i| i != p && ring.contains(i));
    let makers: Vec<&MachineInstance> =
        machines.iter().filter(|m| m.products.get(p).copied().unwrap_or(0.0) > 1e-12).collect();
    // Makers off the loop (taking none of its items) are fine while users off the loop take all they make: the ring
    // stays closed (Py chemical science's bricks: a stone brick furnace feeding planter boxes beside the heat-brick
    // ring).
    let (ring_makers, outside): (Vec<&MachineInstance>, Vec<&MachineInstance>) =
        makers.into_iter().partition(|m| takes_loop(m));
    if !outside.is_empty() {
        let used_off: f64 =
            machines.iter().filter(|m| !m.products.keys().any(|k| ring.contains(k))).map(|m| takes_of(m, p)).sum();
        let made_off: f64 = outside.iter().map(|m| m.products[p]).sum();
        if made_off > used_off * (1.0 + 1e-6) + 1e-12 {
            return false;
        }
    }
    let ring_ok = ring_makers.iter().all(|m| {
        let r = m.products[p];
        // (Kotlin: demand + fluidDemand, a fluid's rate where both name an item.)
        let mut all: IndexMap<&String, f64> = m.demand.iter().map(|(k, v)| (k, *v)).collect();
        for (k, v) in &m.fluid_demand {
            all.insert(k, *v);
        }
        all.iter().any(|(q, rq)| q.as_str() != p && ring.contains(*q) && same(*rq, r))
    });
    if ring_makers.is_empty() || !ring_ok {
        return false;
    }
    // And back round to itself through one-for-one steps: machines each taking x and giving y at one rate (a sap tree
    // mulched gives one sap seed, but a tree takes five: the loop grows, and its trees are no carrier). A step may be
    // split over machines (Py science 1's bricks are warmed by two recipe variants at their own rates).
    let mut seen: HashSet<String> = HashSet::from([p.to_string()]);
    let mut queue: VecDeque<String> = VecDeque::from([p.to_string()]);
    while let Some(x) = queue.pop_front() {
        for m in machines {
            let Some(rx) = m.demand.get(&x).or(m.fluid_demand.get(&x)).copied() else { continue };
            for (y, ry) in &m.products {
                if ring.contains(y) && same(rx, *ry) {
                    if y == p {
                        return true;
                    }
                    if seen.insert(y.clone()) {
                        queue.push_back(y.clone());
                    }
                }
            }
        }
    }
    false
}
