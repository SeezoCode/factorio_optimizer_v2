//! Modules and beacons ([crate::config::BeaconConfig]); port of src/main/kotlin/plan/Modules.kt. A machine's speed is
//! its crafting speed times
//!   max(0.2, 1 + sum of its modules' speed + e * sqrt(n) * sum of one beacon's modules' speed),
//! n beacons in range, e the beacon's distribution effectivity (1.5), sqrt(n) = n * 1/sqrt(n) the 2.0 beacon profile;
//! productivity comes from the machine's own modules, capped with the rest at the recipe's maximum. An effect the
//! recipe or machine does not allow does not apply. [P] VERIFY (verify kit v20)

use crate::config::RunConfiguration;
use crate::data::data_model::{Item, ModuleEffects, Recipe, RootData};
use crate::data::game_constants::module_bonus_multiplier;
use crate::plan::lp::RECYCLING_CATEGORIES;
use crate::util::kotlin_list;
use anyhow::{bail, ensure, Result};
use std::collections::HashSet;

/// A beacon as placement, routing and validation see it.
#[derive(Clone, Debug, PartialEq)]
pub struct BeaconSpec {
    pub name: String,
    pub size: i32,
    /// Tiles the square supply area reaches beyond the beacon's edge.
    pub supply: i32,
    pub effectivity: f64,
    pub slots: i32,
    /// Modules in each beacon.
    pub modules: Vec<String>,
}

/// The job's beacon, or none when it places none. Errors on a beacon or modules the game data does not have.
pub fn beacon_spec(data: &RootData, config: &RunConfiguration) -> Result<Option<BeaconSpec>> {
    let Some(b) = &config.beacons else { return Ok(None) };
    if b.per_machine == 0 {
        return Ok(None);
    }
    let Some(e) = data.entities.get(&b.beacon).and_then(|e| e.as_beacon()) else {
        bail!("'{}' is not a beacon", b.beacon)
    };
    let slots = e.base.module_inventory_size;
    ensure!(
        b.modules.len() as i32 <= slots,
        "a {} holds {} modules, beacons.modules lists {}",
        b.beacon,
        slots,
        b.modules.len()
    );
    for m in &b.modules {
        let fx = try_module_effects(data, m)?;
        ensure!(
            fx.productivity.unwrap_or(0.0) <= 0.0,
            "beacons.modules: '{}' has productivity; productivity modules go in machine_modules",
            m
        );
        let off: Vec<&str> =
            effect_keys(&fx).into_iter().filter(|k| !e.allowed_effects.iter().any(|a| a == k)).collect();
        ensure!(off.is_empty(), "a {} does not take '{}' (effects {})", b.beacon, m, kotlin_list(&off));
    }
    // A better beacon passes on more (distribution effectivity per quality level, from recipes.json).
    let level = data.quality.get(&b.quality).map(|q| q.level).unwrap_or(0);
    Ok(Some(BeaconSpec {
        name: b.beacon.clone(),
        size: e.base.width,
        supply: e
            .supply_area_distance
            .get(&b.quality)
            .or_else(|| e.supply_area_distance.get("normal"))
            .copied()
            .unwrap_or(3),
        effectivity: e.distribution_effectivity + e.distribution_effectivity_bonus_per_quality_level * level as f64,
        slots,
        modules: b.modules.clone(),
    }))
}

/// The job's beacon where the job was checked already ([check_modules]).
fn spec(data: &RootData, config: &RunConfiguration) -> Option<BeaconSpec> {
    beacon_spec(data, config).ok().flatten()
}

/// A module's effects, or an error when [name] is no module.
pub fn try_module_effects(data: &RootData, name: &str) -> Result<ModuleEffects> {
    match data.items.get(name).and_then(|i| i.module_effects) {
        Some(fx) => Ok(fx),
        None => bail!("'{}' is not a module", name),
    }
}

/// A module's effects (the modules a job names are checked by [check_modules] before planning).
pub fn module_effects(data: &RootData, name: &str) -> ModuleEffects {
    try_module_effects(data, name).unwrap_or_else(|e| panic!("{}", e))
}

/// Every module and the beacon the job names exist in the game data (the Kotlin version failed on them on first use).
pub fn check_modules(data: &RootData, config: &RunConfiguration) -> Result<()> {
    beacon_spec(data, config)?;
    if let Some(b) = &config.beacons {
        for m in b.machine_modules.iter().chain(b.fallback_module.iter()) {
            try_module_effects(data, m)?;
        }
    }
    if let Some(qp) = &config.quality_production {
        for m in qp.modules.iter().chain(qp.recycler_modules.iter()) {
            try_module_effects(data, m)?;
        }
    }
    Ok(())
}

/// Effects a module has (quality is not modelled, so its quality penalty does not count).
fn effect_keys(fx: &ModuleEffects) -> Vec<&'static str> {
    let mut out = Vec::new();
    if fx.speed.unwrap_or(0.0) != 0.0 {
        out.push("speed");
    }
    if fx.productivity.unwrap_or(0.0) != 0.0 {
        out.push("productivity");
    }
    if fx.consumption.unwrap_or(0.0) != 0.0 {
        out.push("consumption");
    }
    if fx.pollution.unwrap_or(0.0) != 0.0 {
        out.push("pollution");
    }
    out
}

struct Receiver<'a> {
    slots: i32,
    allowed: &'a [String],
    modules: bool,
    beacons: bool,
}

impl Receiver<'_> {
    fn allows(&self, key: &str) -> bool {
        self.allowed.iter().any(|a| a == key)
    }
}

/// How a machine takes modules: electric crafting machines with module slots or beacon effects.
fn receiver<'a>(data: &'a RootData, machine: &str) -> Option<Receiver<'a>> {
    let e = data.entities.get(machine)?.as_machine()?;
    if e.energy_source != "electric" {
        return None;
    }
    Some(Receiver {
        slots: e.base.module_inventory_size,
        allowed: &e.allowed_effects,
        modules: e.effect_receiver.uses_module_effects,
        beacons: e.effect_receiver.uses_beacon_effects,
    })
}

fn recipe_allows(r: &Recipe, key: &str) -> bool {
    match key {
        "speed" => r.allowed_effects.speed,
        "productivity" => r.allowed_effects.productivity,
        "consumption" => r.allowed_effects.consumption,
        "pollution" => r.allowed_effects.pollution,
        _ => r.allowed_effects.quality,
    }
}

/// Can [module] go into a machine ([rc]) crafting [recipe]?
fn fits(data: &RootData, recipe: &Recipe, rc: &Receiver, module: &str) -> bool {
    effect_keys(&module_effects(data, module)).iter().all(|k| rc.allows(k) && recipe_allows(recipe, k))
}

/// A machine's base speed effect (Py's farms: -1, so they work only with modules).
fn base_speed_effect(data: &RootData, machine: &str) -> f64 {
    data.entities
        .get(machine)
        .and_then(|e| e.as_machine())
        .and_then(|m| m.effect_receiver.base_effect.get("speed").copied())
        .unwrap_or(0.0)
}

/// Whether [machine] works only with modules in its slots (a base speed effect of -100%: Pyanodon's farms).
pub fn needs_modules(data: &RootData, machine: &str) -> bool {
    base_speed_effect(data, machine) <= -0.99
}

/// The module a farm is filled with: the mod's default for that farm (Pyanodon's mod-data "farm_buildings", keyed by
/// the building's name without its tier), when the farm and [recipe] take it; else the slowest speed module of a
/// category both take (the plainest animal or plant). None when none fits. A recipe that limits its module
/// categories (Py's breeding in the reproductive complex: its own animal only) refuses any other in game, and the
/// machine then crafts at 0.01% speed (Py science 2: every reproductive complex had kmauts).
pub fn farm_module(data: &RootData, machine: &str, recipe: Option<&Recipe>) -> Option<String> {
    let e = data.entities.get(machine)?.as_assembler()?;
    // (Recipe variants, at a temperature or a quality, are copies: they keep the field.)
    let by_recipe: Option<HashSet<&str>> =
        recipe.and_then(|r| r.allowed_module_categories.as_ref()).map(|c| c.iter().map(|s| s.as_str()).collect());
    let allowed: Option<HashSet<&str>> = match e.allowed_module_categories.as_ref() {
        Some(a) => {
            let a: HashSet<&str> = a.iter().map(|s| s.as_str()).collect();
            Some(match &by_recipe {
                Some(r) => a.intersection(r).copied().collect(),
                None => a,
            })
        }
        None => by_recipe,
    };
    let takes = |m: &Item| {
        m.type_ == "module"
            && allowed.as_ref().is_none_or(|a| m.category.as_deref().is_some_and(|c| a.contains(c)))
            && m.module_effects.and_then(|fx| fx.speed).unwrap_or(0.0) > 0.0
    };
    let takes_name = |n: &str| data.items.get(n).is_some_and(&takes);
    let farms = data
        .mod_data
        .as_ref()
        .and_then(|m| m.get("pyanodons"))
        .and_then(|m| m.data.as_ref())
        .and_then(|d| d.as_object())
        .and_then(|d| d.get("farm_buildings"))
        .and_then(|f| f.as_object());
    // The longest key the machine's name starts with (the first of the longest).
    let mut best: Option<(&String, &serde_json::Value)> = None;
    if let Some(farms) = farms {
        for (k, v) in farms {
            if machine.starts_with(k.as_str()) && best.is_none_or(|(bk, _)| k.len() > bk.len()) {
                best = Some((k, v));
            }
        }
    }
    let default = best.and_then(|(_, v)| v.as_object()).and_then(|o| o.get("default_module")).and_then(|d| match d {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        serde_json::Value::Bool(b) => Some(b.to_string()),
        _ => None,
    });
    if let Some(d) = default {
        if takes_name(&d) {
            return Some(d);
        }
    }
    allowed.as_ref()?;
    // The plainest: an animal or plant that only speeds the farm up before one with more to it (Py's special modules,
    // geooxidation +100% productivity each: eight in a farm made a recipe give nine times its products, and the
    // planner's linear program came back ABNORMAL on Py science 1).
    let special = |m: &Item| {
        let fx = m.module_effects.unwrap_or_default();
        fx.productivity.unwrap_or(0.0) != 0.0 || fx.quality.unwrap_or(0.0) != 0.0
    };
    let speed = |m: &Item| m.module_effects.and_then(|fx| fx.speed).unwrap_or(0.0);
    let mut pick: Option<&Item> = None;
    for m in data.items.values().filter(|m| takes(m)) {
        let better = match pick {
            None => true,
            Some(p) => {
                (special(m), speed(m), &m.name).partial_cmp(&(special(p), speed(p), &p.name))
                    == Some(std::cmp::Ordering::Less)
            }
        };
        if better {
            pick = Some(m);
        }
    }
    pick.map(|m| m.name.clone())
}

/// The modules in a machine's own slots: [crate::config::BeaconConfig::machine_modules], one the recipe refuses
/// replaced by the fallback.
pub fn machine_modules(data: &RootData, config: &RunConfiguration, recipe: &Recipe, machine: &str) -> Vec<String> {
    // A farm is full of its animals or plants, whatever the job says about modules.
    if needs_modules(data, machine) {
        let Some(m) = farm_module(data, machine, Some(recipe)) else { return Vec::new() };
        let slots = data
            .entities
            .get(machine)
            .and_then(|e| e.as_assembler())
            .map(|a| a.base.module_inventory_size)
            .unwrap_or(0);
        return vec![m; slots.max(0) as usize];
    }
    // Quality production: quality modules in every machine that takes them (recyclers their own), whatever else.
    if let Some(qp) = &config.quality_production {
        let Some(rc) = receiver(data, machine).filter(|r| r.modules && r.slots > 0) else { return Vec::new() };
        if !recipe.allowed_effects.quality || !rc.allows("quality") {
            return Vec::new();
        }
        let mods = if recipe.in_any(&RECYCLING_CATEGORIES) { &qp.recycler_modules } else { &qp.modules };
        return mods
            .iter()
            .take(rc.slots as usize)
            .filter(|m| {
                module_effects(data, m).speed.unwrap_or(0.0) == 0.0
                    || (rc.allows("speed") && recipe.allowed_effects.speed)
            })
            .cloned()
            .collect();
    }
    let Some(b) = &config.beacons else { return Vec::new() };
    let Some(rc) = receiver(data, machine).filter(|r| r.modules && r.slots > 0) else { return Vec::new() };
    b.machine_modules
        .iter()
        .take(rc.slots as usize)
        .filter_map(|m| {
            if fits(data, recipe, &rc, m) {
                Some(m.clone())
            } else {
                b.fallback_module.as_ref().filter(|f| fits(data, recipe, &rc, f)).cloned()
            }
        })
        .collect()
}

/// Beacons a machine crafting [recipe] is planned with: per_machine when it takes some effect they give, else 0.
pub fn planned_beacons(data: &RootData, config: &RunConfiguration, recipe: &Recipe, machine: &str) -> i32 {
    let Some(b) = &config.beacons else { return 0 };
    if b.per_machine == 0 || b.recipes.as_ref().is_some_and(|rs| !rs.contains(&recipe.name)) {
        return 0;
    }
    let Some(rc) = receiver(data, machine).filter(|r| r.beacons) else { return 0 };
    let useful = b.modules.iter().any(|m| {
        effect_keys(&module_effects(data, m)).iter().any(|k| rc.allows(k) && recipe_allows(recipe, k) && *k == "speed")
    });
    if useful {
        b.per_machine
    } else {
        0
    }
}

/// What a module of the job's module quality does more than a normal one: its bonuses times this.
fn module_multiplier(data: &RootData, config: &RunConfiguration) -> f64 {
    module_bonus_multiplier(data.quality.get(config.module_quality()).map(|q| q.level).unwrap_or(0))
}

/// [key]'s effect of [modules], bonuses (more speed or productivity, less consumption) times [mult], penalties as
/// they are.
fn sum_effect(data: &RootData, modules: &[String], key: &str, recipe: &Recipe, rc: &Receiver, mult: f64) -> f64 {
    if !rc.allows(key) || !recipe_allows(recipe, key) {
        return 0.0;
    }
    let mut sum = 0.0;
    for m in modules {
        let fx = module_effects(data, m);
        let v = match key {
            "speed" => fx.speed,
            "productivity" => fx.productivity,
            _ => fx.consumption,
        }
        .unwrap_or(0.0);
        let bonus = if key == "consumption" { v < 0.0 } else { v > 0.0 };
        sum += if bonus { v * mult } else { v };
    }
    sum
}

/// Crafting speed of [machine] on [recipe] with its modules and [beacons] beacons in range.
pub fn module_speed(data: &RootData, config: &RunConfiguration, recipe: &Recipe, machine: &str, beacons: i32) -> f64 {
    let base = data.crafting_speed(machine, &config.quality);
    let Some(rc) = receiver(data, machine) else { return base };
    let mult = module_multiplier(data, config);
    let mut bonus = sum_effect(data, &machine_modules(data, config, recipe, machine), "speed", recipe, &rc, mult);
    if beacons > 0 && rc.beacons {
        let Some(spec) = spec(data, config) else { return base * f64::max(0.2, 1.0 + bonus) };
        bonus +=
            spec.effectivity * (beacons as f64).sqrt() * sum_effect(data, &spec.modules, "speed", recipe, &rc, mult);
    }
    // A farm's -100% base speed is made up by its modules (each animal or plant +100%: Py's farm_speed).
    let base_fx = base_speed_effect(data, machine);
    if base_fx == 0.0 {
        base * f64::max(0.2, 1.0 + bonus)
    } else {
        base * f64::max(1e-4, 1.0 + base_fx + bonus)
    }
}

/// Productivity the machine's own modules add.
pub fn module_productivity(data: &RootData, config: &RunConfiguration, recipe: &Recipe, machine: &str) -> f64 {
    let Some(rc) = receiver(data, machine) else { return 0.0 };
    sum_effect(
        data,
        &machine_modules(data, config, recipe, machine),
        "productivity",
        recipe,
        &rc,
        module_multiplier(data, config),
    )
}

/// Quality effect of a module, its bonus times [mult].
pub(crate) fn quality_effect(data: &RootData, module: &str, mult: f64) -> f64 {
    let q = module_effects(data, module).quality.unwrap_or(0.0);
    if q > 0.0 {
        q * mult
    } else {
        q
    }
}

/// The job's beacon spec for code that runs after the job was checked.
pub(crate) fn checked_beacon_spec(data: &RootData, config: &RunConfiguration) -> Option<BeaconSpec> {
    spec(data, config)
}

/// Module multiplier for code in this module's crate.
pub(crate) fn job_module_multiplier(data: &RootData, config: &RunConfiguration) -> f64 {
    module_multiplier(data, config)
}

/// Fewest beacons, of at most the machine's planned beacons, that let it run its planned [crafts].
pub fn beacon_need(crafts: f64, beacon_crafts: &[f64]) -> i32 {
    if beacon_crafts.is_empty() {
        return 0;
    }
    match beacon_crafts.iter().position(|&c| c >= crafts * (1.0 - 1e-9)) {
        Some(i) => i as i32,
        None => beacon_crafts.len() as i32 - 1,
    }
}

/// Is a [mw] x [mh] machine at (mx, my) in the supply area of a beacon at (bx, by)? Strict overlap.
#[allow(clippy::too_many_arguments)]
pub fn in_beacon_range(spec: &BeaconSpec, bx: i32, by: i32, mx: i32, my: i32, mw: i32, mh: i32) -> bool {
    mx < bx + spec.size + spec.supply
        && mx + mw > bx - spec.supply
        && my < by + spec.size + spec.supply
        && my + mh > by - spec.supply
}
