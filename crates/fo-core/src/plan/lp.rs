//! Stage 1 rates as a linear program; port of src/main/kotlin/plan/Lp.kt. Crafts/s per recipe, supply per input,
//! output per item, minimising machine area plus small costs for inputs and larger ones for surplus by-products.
//! Handles recipes with several products (oil processing, cracking, Kovarex) and several recipes per item.
//!
//! The Kotlin version solved with OR-Tools (GLOP, and SCIP for the fixed-charge integer program); this one with HiGHS
//! for the linear programs and SCIP for the integer one ([crate::plan::solver]). Where a program has several optimal
//! solutions the two may pick different ones: plans are compared by cost and validity, not recipe by recipe
//! (docs/RUST_PORT.md).

use crate::config::{PlannerTuning, RunConfiguration, AUTO_MACHINES};
use crate::data::data_model::{Recipe, RootData};
use crate::data::game;
use crate::data::temperatures::game_name;
use crate::emit::split_quality;
use crate::plan::modules::{farm_module, module_productivity, module_speed, needs_modules, planned_beacons};
use crate::plan::solver::{Options, Program, Solution, Status, TracePoint, Tracer};
use crate::util::fmt::fixed;
use crate::util::kotlin_list;
use anyhow::{bail, Result};
use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Resources the base game mines or pumps; they may always be supplied through a port.
pub const BASE_RAW: [&str; 9] =
    ["iron-ore", "copper-ore", "stone", "coal", "wood", "crude-oil", "water", "uranium-ore", "raw-fish"];

/// Categories no base crafting machine should take even if listed (placeholders; recycling unless the job asks).
const EXCLUDED_CATEGORIES: [&str; 1] = ["parameters"];
pub const RECYCLING_CATEGORIES: [&str; 2] = ["recycling", "recycling-or-hand-crafting"];
/// Categories whose recipes only destroy an item (Py's burner: any item into a fifth of an ash).
pub const ITEM_VOID_CATEGORIES: [&str; 1] = ["py-incineration"];
// Emptying barrels gains nothing, except for a fluid nothing else makes (Py's milk: see solve_rates); filling them
// only when a recipe takes a filled barrel (Py does), which the program sees itself.
const EXCLUDED_SUBGROUPS: [&str; 1] = ["empty-barrel"];

/// Crafts/s every recipe a plan uses runs at least (see solve_rates).
pub const MIN_CRAFTS: f64 = 1e-4;
/// The price of each craft/s a used recipe runs below [MIN_CRAFTS] (a recipe that cannot be raised costs about as
/// much as a hundred machines for a full shortfall).
const FLOOR_PRICE: f64 = 1e6;

const EPS: f64 = 1e-9;
const INF: f64 = f64::INFINITY;

/// A recycling recipe that turns an item into a quarter of itself (the way recyclers destroy items).
pub fn self_recycling(r: &Recipe) -> bool {
    r.in_any(&RECYCLING_CATEGORIES)
        && r.ingredients.len() == 1
        && r.products.len() == 1
        && r.products[0].name == r.ingredients[0].name
}

/// Whether the job's recycling settings allow recycling recipe [r] (true for any other recipe).
pub fn recycling_allowed(r: &Recipe, config: &RunConfiguration) -> bool {
    if !r.in_any(&RECYCLING_CATEGORIES) {
        return true;
    }
    // Quality production climbs by recycling what is not wanted.
    if config.quality_production.as_ref().is_some_and(|q| q.recycle) && !self_recycling(r) {
        return true;
    }
    let rc = &config.recycling;
    match rc.mode.as_str() {
        "off" => false,
        "void" => self_recycling(r) && rc.void_items.contains(&r.ingredients[0].name),
        _ => {
            if self_recycling(r) {
                rc.void_items.contains(&r.ingredients[0].name)
            } else {
                true
            }
        }
    }
}

/// A recipe that only destroys one item, in the game's void building for items.
pub fn item_void(r: &Recipe) -> bool {
    r.in_any(&ITEM_VOID_CATEGORIES) && r.ingredients.len() == 1 && !r.ingredients[0].is_fluid()
}

/// Whether the job burns the surplus of the item [r] destroys (sinks.burn); false for any other recipe.
pub fn burn_allowed(r: &Recipe, config: &RunConfiguration) -> bool {
    item_void(r) && {
        let b = &config.sinks.burn;
        b.iter().any(|x| x == "*") || b.iter().any(|x| x == game_name(&r.ingredients[0].name))
    }
}

/// A recipe the planner may use, with the machine that will craft it.
#[derive(Clone, Debug)]
pub struct RecipeChoice<'a> {
    pub recipe: &'a Recipe,
    pub machine: String,
    pub speed: f64,
}

impl RecipeChoice<'_> {
    /// Seconds of one machine per craft.
    pub fn machine_time(&self) -> f64 {
        self.recipe.energy / self.speed
    }
}

#[derive(Clone, Debug)]
pub struct LpResult<'a> {
    /// Crafts per second per recipe used, in the order of the data's recipes.
    pub crafts: Vec<(RecipeChoice<'a>, f64)>,
    /// Items/s (fluids: units/s) supplied through ports, by name.
    pub supply: IndexMap<String, f64>,
    /// Items/s leaving the block beyond what stays inside: targets plus surplus by-products, by name.
    pub output: IndexMap<String, f64>,
    pub targets: IndexMap<String, f64>,
    pub fluids: HashSet<String>,
    /// With planner.margin: items that only go round (carriers), balanced exactly and never to overflow.
    pub rings: BTreeSet<String>,
}

/// The machines a job may use, in preference order (first machine able to craft a category wins).
pub fn effective_machines(config: &RunConfiguration, data: Option<&RootData>) -> Vec<String> {
    let listed: Vec<String> = config.machines.clone().unwrap_or_else(|| {
        vec![
            config.machine.clone(),
            "electric-furnace".into(),
            "chemical-plant".into(),
            "oil-refinery".into(),
            "centrifuge".into(),
        ]
    });
    let mut out: Vec<String> = Vec::new();
    for m in &listed {
        if m == AUTO_MACHINES {
            if let Some(d) = data {
                let others: Vec<String> =
                    config.machines.iter().flatten().filter(|x| x.as_str() != AUTO_MACHINES).cloned().collect();
                out.extend(auto_machines(d, config, &others));
            }
        } else {
            out.push(m.clone());
        }
    }
    let recycling = config.recycling.mode != "off" || config.quality_production.as_ref().is_some_and(|q| q.recycle);
    if recycling && !out.iter().any(|m| m == "recycler") {
        out.push("recycler".into());
    }
    let mut seen = HashSet::new();
    out.retain(|m| seen.insert(m.clone()));
    out
}

/// "auto" in a job's machines: per recipe category that [listed] machines do not craft, the game data's best machine
/// for it (machine_tier: fastest or slowest), electric machines and farms (with their modules) before burners, never
/// a hidden one, one with a fixed recipe, or one matching the job's skip list.
pub fn auto_machines(data: &RootData, config: &RunConfiguration, listed: &[String]) -> Vec<String> {
    let covered: HashSet<&str> = listed.iter().flat_map(|m| data.crafting_categories(m)).map(|s| s.as_str()).collect();
    // burner 0: electric (and farms), 1: burns a fuel fluid, 2: burns fuel items; +10 with a fixed recipe.
    struct Cand {
        name: String,
        cats: Vec<String>,
        burner: i32,
        speed: f64,
    }
    let mut cands: Vec<Cand> = Vec::new();
    for e in data.entities.values() {
        let (cats, source, hidden, fixed) = if let Some(m) = e.as_assembler() {
            (&m.crafting_categories, &m.energy_source, m.hidden, m.fixed_recipe.as_ref())
        } else if let Some(m) = e.as_furnace() {
            (&m.crafting_categories, &m.energy_source, m.hidden, None)
        } else if let Some(s) = e.as_rocket_silo() {
            // Rocket silos (for launch products, see with_launch_products); not Py's mega farm, a silo of one part.
            if s.rocket_parts_required > 1 {
                (&s.crafting_categories, &s.energy_source, s.hidden, s.fixed_recipe.as_ref())
            } else {
                continue;
            }
        } else {
            continue;
        };
        let name = e.name();
        if hidden == Some(true) || config.skip_recipes.iter().any(|s| name.contains(s.as_str())) {
            continue;
        }
        if source != "electric"
            && source != "burner"
            && !(source == "fluid" && fluid_fuel(data, name, config).is_some())
        {
            continue;
        }
        let base = data.crafting_speed(name, &config.quality);
        let speed = if needs_modules(data, name) {
            let Some(m) = farm_module(data, name, None) else { continue };
            base * e.module_inventory_size() as f64
                * data.items.get(&m).and_then(|i| i.module_effects).and_then(|fx| fx.speed).unwrap_or(0.0)
        } else {
            base
        };
        // A machine with a fixed recipe (Py's clay pit) makes only that one: after the others of its category.
        let burner = match source.as_str() {
            "burner" => 2,
            "fluid" => 1,
            _ => 0,
        } + if fixed.is_some() { 10 } else { 0 };
        cands.push(Cand {
            name: name.to_string(),
            cats: cats.iter().filter(|c| c.as_str() != "parameters").cloned().collect(),
            burner,
            speed,
        });
    }
    let mut cats: Vec<&str> = Vec::new();
    for c in &cands {
        for cat in &c.cats {
            if !cats.contains(&cat.as_str()) {
                cats.push(cat);
            }
        }
    }
    let mut cats: Vec<&str> = cats.into_iter().filter(|c| !covered.contains(c)).collect();
    cats.sort();
    let slowest = config.machine_tier == "slowest";
    let mut out: IndexSet<String> = IndexSet::new();
    for cat in cats {
        let mut ranked: Vec<&Cand> = cands.iter().filter(|c| c.cats.iter().any(|x| x == cat)).collect();
        ranked.sort_by(|a, b| {
            a.burner
                .cmp(&b.burner)
                .then_with(|| if slowest { a.speed.total_cmp(&b.speed) } else { (-a.speed).total_cmp(&-b.speed) })
                .then_with(|| a.name.cmp(&b.name))
        });
        if let Some(first) = ranked.first() {
            out.insert(first.name.clone());
        }
        // Fixed-recipe machines each make their own recipe, so every one of them is a choice.
        let mut groups: IndexMap<Option<String>, &Cand> = IndexMap::new();
        for c in ranked.iter().filter(|c| c.burner >= 10) {
            groups.entry(fixed_recipe_of(data, &c.name)).or_insert(c);
        }
        for c in groups.values() {
            out.insert(c.name.clone());
        }
    }
    out.into_iter().collect()
}

/// Whether [machine] has a fluid box for each of [r]'s fluids: the game will not set a recipe with more fluids than
/// boxes (Py's fish farm has two output boxes; its doused fish-egg recipe makes three fluids, and the router never
/// found a pipe for the third). Machines whose boxes were not exported pass.
pub fn fluids_fit(data: &RootData, r: &Recipe, machine: &str) -> bool {
    let Some(boxes) = data.entities.get(machine).and_then(|e| e.fluid_boxes()) else { return true };
    let ins =
        boxes.iter().filter(|b| b.production_type == "input" || b.production_type == "input-output").count() as i32;
    let outs =
        boxes.iter().filter(|b| b.production_type == "output" || b.production_type == "input-output").count() as i32;
    let (fi, fo) = data.fluid_boxes(r, Some(machine));
    fi.values().copied().max().unwrap_or(0) <= ins && fo.values().copied().max().unwrap_or(0) <= outs
}

/// The one recipe a machine is built to make, if any (Py's clay pit, the rocket silo).
pub fn fixed_recipe_of(data: &RootData, machine: &str) -> Option<String> {
    let e = data.entities.get(machine)?;
    if let Some(a) = e.as_assembler() {
        return a.fixed_recipe.clone();
    }
    e.as_rocket_silo().and_then(|s| s.fixed_recipe.clone())
}

/// Raw resources when the job lists none: the game data's mined and pumped resources (exporter data), else the base
/// game's.
pub fn default_raw(data: &RootData) -> HashSet<String> {
    let mut out: HashSet<String> = BASE_RAW.iter().map(|s| s.to_string()).collect();
    if let Some(res) = &data.resources {
        for r in res.values() {
            for p in r.products.iter().flatten() {
                out.insert(p.name.clone());
            }
        }
    }
    out
}

/// The job's raw resources (raw_resources, else [default_raw]).
fn raw_of(data: &RootData, config: &RunConfiguration) -> HashSet<String> {
    match &config.raw_resources {
        Some(r) => r.iter().cloned().collect(),
        None => default_raw(data),
    }
}

/// The fuel fluid a machine burning one takes (Py's glassworks): the job's fluid_fuel, else the raw fluid that holds
/// the most energy, else any fuel fluid. None for other machines, or when none burns.
pub fn fluid_fuel(data: &RootData, machine: &str, config: &RunConfiguration) -> Option<String> {
    let m = data.entities.get(machine)?.as_machine()?;
    if m.energy_source != "fluid" {
        return None;
    }
    let fe = m.fluid_energy.as_ref()?;
    if fe.burns_fluid == Some(false) {
        return None;
    }
    if let Some(f) = &fe.fluid_box.filter {
        return Some(f.clone());
    }
    if let Some(f) = &config.fluid_fuel {
        return Some(f.clone());
    }
    let raw = raw_of(data, config);
    let fuels: Vec<_> = data.fluids.values().filter(|f| f.fuel_value > 0).collect();
    let raw_fuels: Vec<_> = fuels.iter().filter(|f| raw.contains(&f.name)).copied().collect();
    let pool = if raw_fuels.is_empty() { fuels } else { raw_fuels };
    let mut best: Option<&crate::data::data_model::Fluid> = None;
    for f in pool {
        if best.is_none_or(|b| (f.fuel_value, &f.name) > (b.fuel_value, &b.name)) {
            best = Some(f);
        }
    }
    best.map(|f| f.name.clone())
}

/// The fuel a burner machine burns: the job's fuel when the machine takes its category (coal for furnaces), else the
/// item named after one of the machine's fuel categories (nutrients for a biochamber), else any item of such a
/// category; a machine burning a fluid: [fluid_fuel]. None for electric machines.
pub fn fuel_item(data: &RootData, machine: &str, config: &RunConfiguration) -> Result<Option<String>> {
    if let Some(f) = fluid_fuel(data, machine, config) {
        return Ok(Some(f));
    }
    let Some(m) = data.entities.get(machine).and_then(|e| e.as_machine()) else { return Ok(None) };
    if m.energy_source != "burner" {
        return Ok(None);
    }
    let cats: Vec<String> = m.fuel_categories.clone().unwrap_or_else(|| vec!["chemical".into()]);
    if data.items.get(&config.fuel).is_some_and(|i| i.all_fuel_categories().iter().any(|c| cats.contains(c))) {
        return Ok(Some(config.fuel.clone()));
    }
    for c in &cats {
        if data.items.get(c).is_some_and(|i| i.all_fuel_categories().contains(c)) {
            return Ok(Some(c.clone()));
        }
    }
    let any = data
        .items
        .values()
        .filter(|i| i.all_fuel_categories().iter().any(|c| cats.contains(c)) && i.fuel_value > 0)
        .min_by(|a, b| a.name.cmp(&b.name));
    match any {
        Some(i) => Ok(Some(i.name.clone())),
        None => bail!("no fuel for '{}' (fuel categories {})", machine, kotlin_list(&cats)),
    }
}

/// Fuel per craft for burner machines (items of [fuel_item]); 0 for electric machines.
pub fn fuel_per_craft(data: &RootData, choice: &RecipeChoice, fuel_item: Option<&str>) -> Result<f64> {
    let Some(fuel_item) = fuel_item else { return Ok(0.0) };
    let Some(m) = data.entities.get(&choice.machine).and_then(|e| e.as_machine()) else {
        bail!("'{}' burns fuel but is no crafting machine", choice.machine)
    };
    let watts = m.energy_consumption;
    // A fuel fluid burns at the machine's effectivity.
    if let Some(f) = data.fluids.get(fuel_item) {
        let eff = m.fluid_energy.as_ref().and_then(|fe| fe.effectivity).unwrap_or(1.0);
        if f.fuel_value <= 0 {
            bail!("'{}' is not a fuel", fuel_item);
        }
        return Ok(watts * choice.machine_time() / (f.fuel_value as f64 * eff));
    }
    match data.items.get(fuel_item).map(|i| i.fuel_value).filter(|v| *v > 0) {
        Some(v) => Ok(watts * choice.machine_time() / v as f64),
        None => bail!("'{}' is not a fuel", fuel_item),
    }
}

/// Productivity of a recipe in its machine: the machine's own bonus (+50% in a foundry, electromagnetic plant or
/// biochamber) plus research bonuses from the job, capped at the recipe's maximum; none if the recipe allows none.
pub fn productivity(data: &RootData, c: &RecipeChoice, config: &RunConfiguration) -> f64 {
    if !c.recipe.allowed_effects.productivity {
        return 0.0;
    }
    let base = data
        .entities
        .get(&c.machine)
        .and_then(|e| e.as_machine())
        .and_then(|m| m.effect_receiver.base_effect.get("productivity").copied())
        .unwrap_or(0.0);
    let researched = config.research.productivity.get(&split_quality(&c.recipe.name).0).copied().unwrap_or(0.0);
    f64::min(
        base + researched + module_productivity(data, config, c.recipe, &c.machine),
        c.recipe.maximum_productivity as f64,
    )
}

/// What burning [fuel] of [fuel_item] per craft leaves behind (Py's ash), or none: the fuel's burnt result, one per
/// fuel item.
pub fn burnt_per_craft(data: &RootData, fuel_item: Option<&str>, fuel: f64) -> Option<(String, f64)> {
    if fuel <= 0.0 {
        return None;
    }
    data.items.get(fuel_item?)?.burnt_result.clone().map(|b| (b, fuel))
}

/// Products per craft with productivity. The bonus applies to the part of a product above the same item's ingredient
/// amount, so catalysts (Kovarex, asteroid chunks) gain nothing from it. [P] VERIFY
pub fn products_per_craft(data: &RootData, c: &RecipeChoice, config: &RunConfiguration) -> IndexMap<String, f64> {
    let p = productivity(data, c, config);
    let mut ingredients: HashMap<&str, f64> = HashMap::new();
    for i in &c.recipe.ingredients {
        *ingredients.entry(i.name.as_str()).or_insert(0.0) += i.amount;
    }
    let mut amounts: IndexMap<String, f64> = IndexMap::new();
    for pr in &c.recipe.products {
        *amounts.entry(pr.name.clone()).or_insert(0.0) += pr.expected_amount();
    }
    for (name, amount) in amounts.iter_mut() {
        *amount += p * f64::max(0.0, *amount - ingredients.get(name.as_str()).copied().unwrap_or(0.0));
    }
    amounts
}

/// Whether another recipe [machine] (a furnace: it picks its recipe from its input) can make takes the same items
/// as [r].
fn furnace_ambiguous(data: &RootData, r: &Recipe, machine: &str) -> bool {
    let cats = data.crafting_categories(machine);
    // Fluids count: Py's barrel machine fills a barrel with whatever fluid it is given.
    fn takes(x: &Recipe) -> HashSet<&str> {
        x.ingredients.iter().map(|i| game_name(&i.name)).collect()
    }
    if r.ingredients.iter().all(|i| i.is_fluid()) {
        return false;
    }
    let mine = takes(r);
    data.recipes.values().any(|o| {
        o.name != r.name
            && game_name(&o.name) != game_name(&r.name)
            && o.hidden != Some(true)
            && o.in_any(cats)
            && takes(o) == mine
    })
}

/// The program's values: crafts per choice, supply and output per item.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Sol {
    x: Vec<f64>,
    s: IndexMap<String, f64>,
    out: IndexMap<String, f64>,
}

fn solved(st: Status) -> bool {
    st == Status::Optimal || st == Status::Feasible
}

/// How the planner runs, not what it plans: the plan is the same whatever these are.
#[derive(Clone, Debug, Default)]
pub struct PlanRun {
    /// The integer program's searches ([PlannerTuning::fixed_charge_searches]) at once; 0: one per core.
    pub threads: usize,
    /// Where the planner reports its steps as it goes ([PlanStep]).
    pub on_step: Option<StepSink>,
    /// Set to stop early (the plan phase's stop): the integer program's searches end at once with their best so far
    /// ([Options::stop]), no more rounds start, and the plan is balanced from the best found by then. The plan is
    /// then not the same as without the stop.
    pub stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

/// A sink for [PlanStep]s, called from the planner's threads.
#[derive(Clone)]
pub struct StepSink(pub std::sync::Arc<dyn Fn(PlanStep) + Send + Sync>);

impl std::fmt::Debug for StepSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StepSink")
    }
}

impl PlanRun {
    fn step(&self, step: PlanStep) {
        if let Some(s) = &self.on_step {
            (s.0)(step);
        }
    }

    /// Was the planner told to stop ([PlanRun::stop])?
    pub fn stopped(&self) -> bool {
        self.stop.as_ref().is_some_and(|s| s.load(std::sync::atomic::Ordering::Relaxed))
    }

    fn threads(&self) -> usize {
        if self.threads > 0 {
            self.threads
        } else {
            std::thread::available_parallelism().map_or(1, |n| n.get())
        }
    }
}

/// A step of the planner, for the plan phase's live view and plan/trace.jsonl. Costs are whole-machine costs (each
/// recipe's machines rounded up, times their area, plus inputs and leftovers: the planner's measure), except a
/// search's, which are its program's own objective.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PlanStep {
    /// "relaxed": the plain program, fractional machines; its objective is a lower bound on every plan's cost.
    /// "round": a round of the plain program re-weighted by whole machines. "search": a search of the integer program
    /// ([point]). "searched": a round of searches done, the best of them. "balanced": a solution balanced exactly
    /// (each the planner tried). "chosen": the solution the plan takes.
    pub kind: &'static str,
    /// The re-weighting round or the integer program's round (1, 2, ...); 0 for the rest.
    pub round: usize,
    /// What it is ("the rounds'", "the integer program's", ...).
    pub label: String,
    /// Cost (see above); the relaxed program's objective for "relaxed".
    pub cost: f64,
    /// Recipes used (a search: the recipes the program chooses from).
    pub recipes: usize,
    /// Whole machines (0 where not counted).
    pub machines: f64,
    /// A search's progress.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub point: Option<TracePoint>,
}

impl PlanStep {
    fn new(kind: &'static str, round: usize, label: impl Into<String>, cost: f64, recipes: usize) -> PlanStep {
        PlanStep { kind, round, label: label.into(), cost, recipes, machines: 0.0, point: None }
    }
}

/// Stage 1 rates: crafts/s per recipe, supply per input, output per item (see the module's description).
pub fn solve_rates<'a>(
    data: &'a RootData,
    config: &RunConfiguration,
    tun: &PlannerTuning,
    warn: &mut dyn FnMut(String),
) -> Result<LpResult<'a>> {
    solve_rates_with(data, config, tun, &PlanRun::default(), warn)
}

/// [solve_rates], run as [run] says.
pub fn solve_rates_with<'a>(
    data: &'a RootData,
    config: &RunConfiguration,
    tun: &PlannerTuning,
    run: &PlanRun,
    warn: &mut dyn FnMut(String),
) -> Result<LpResult<'a>> {
    let g = game();
    let machines = effective_machines(config, Some(data));
    let sourced: HashSet<&str> = config.sources.iter().map(|s| s.name.as_str()).collect();
    let overrides = &config.recipe_overrides;
    let category_filter: Option<&Vec<String>> = config.recipe_categories.as_ref();
    let excluded_sub = |r: &Recipe| EXCLUDED_SUBGROUPS.contains(&r.subgroup.as_str());

    // Fluids only a barrel holds: Py's milk and arqad jelly come from emptying barrels the animals fill.
    let only_barrelled: HashSet<&str> = {
        let made_otherwise: HashSet<&str> = data
            .recipes
            .values()
            .filter(|r| !excluded_sub(r))
            .flat_map(|r| r.products.iter().map(|p| p.name.as_str()))
            .collect();
        data.recipes
            .values()
            .filter(|r| excluded_sub(r))
            .flat_map(|r| r.products.iter().filter(|p| p.type_ == "fluid").map(|p| p.name.as_str()))
            .filter(|f| !made_otherwise.contains(f))
            .collect()
    };
    let override_values: HashSet<&str> = overrides.values().map(|s| s.as_str()).collect();
    let mut choices: Vec<RecipeChoice<'a>> = Vec::new();
    for r in data.recipes.values() {
        let barrel_only = excluded_sub(r) && r.products.iter().any(|p| only_barrelled.contains(p.name.as_str()));
        if r.in_any(&EXCLUDED_CATEGORIES)
            || (excluded_sub(r) && !barrel_only)
            || config.forbidden_recipes.contains(&r.name)
        {
            continue;
        }
        // Hidden recipes (recycling excepted) and the job's skip list (Py's upgrade and voiding recipes), unless a
        // recipe override names it. (sinks.burn: the void recipes of the items it names, hidden and on Py's skip
        // list as they are.)
        let named = override_values.contains(r.name.as_str()) || burn_allowed(r, config);
        if !named && r.hidden == Some(true) && !r.in_any(&RECYCLING_CATEGORIES) {
            continue;
        }
        if !named && config.skip_recipes.iter().any(|s| r.name.contains(s.as_str())) {
            continue;
        }
        if !recycling_allowed(r, config) {
            continue;
        }
        if category_filter.is_some_and(|f| !r.in_any(f)) {
            continue;
        }
        if r.products.is_empty() {
            continue;
        }
        // Items the job supplies are not made inside the block.
        if r.main_product.as_ref().is_some_and(|m| sourced.contains(m.name.as_str())) {
            continue;
        }
        // recipe_overrides: only the chosen recipe may make that item.
        if overrides.iter().any(|(item, chosen)| *chosen != r.name && r.products.iter().any(|p| p.name == *item)) {
            continue;
        }
        // A farm with no module it can take does not work. A furnace-type machine picks its recipe from what comes
        // in: a recipe it shares its ingredients with another of the machine's is not one it can be told to make
        // (Py's compost plant took sporopollenin for biomass, not the planned fungal substrate).
        let m = machines.iter().find(|m| {
            r.in_any(data.crafting_categories(m))
                && (!needs_modules(data, m) || farm_module(data, m, Some(r)).is_some())
                && fixed_recipe_of(data, m).is_none_or(|f| f == game_name(&r.name))
                && (g.takes_recipe(m) || !furnace_ambiguous(data, r, m))
                && fluids_fit(data, r, m)
        });
        let Some(m) = m else { continue };
        // Modules and the planned beacons make the machine faster (see modules.rs).
        let speed = module_speed(data, config, r, m, planned_beacons(data, config, r, m));
        choices.push(RecipeChoice { recipe: r, machine: m.clone(), speed });
    }

    let mut fluids: HashSet<String> = HashSet::new();
    for r in data.recipes.values() {
        fluids.extend(r.ingredients.iter().filter(|i| i.is_fluid()).map(|i| i.name.clone()));
        fluids.extend(r.products.iter().filter(|p| p.type_ == "fluid").map(|p| p.name.clone()));
    }
    let mut targets: IndexMap<String, f64> = IndexMap::new();
    for t in &config.targets {
        *targets.entry(t.name.clone()).or_insert(0.0) += t.amount;
    }

    // Net amount per craft for every item a recipe touches (catalysts cancel).
    let mut net: Vec<IndexMap<String, f64>> = Vec::with_capacity(choices.len());
    for c in &choices {
        let mut m = products_per_craft(data, c, config);
        for i in &c.recipe.ingredients {
            *m.entry(i.name.clone()).or_insert(0.0) -= i.amount;
        }
        let fi = fuel_item(data, &c.machine, config)?;
        let fuel = fuel_per_craft(data, c, fi.as_deref())?;
        if fuel > 0.0 {
            *m.entry(fi.clone().unwrap()).or_insert(0.0) -= fuel;
        }
        if let Some((b, n)) = burnt_per_craft(data, fi.as_deref(), fuel) {
            *m.entry(b).or_insert(0.0) += n;
        }
        net.push(m);
    }
    let items: Vec<String> = {
        let mut s: BTreeSet<String> = BTreeSet::new();
        for m in &net {
            s.extend(m.keys().cloned());
        }
        s.extend(targets.keys().cloned());
        s.extend(sourced.iter().map(|s| s.to_string()));
        s.into_iter().collect()
    };

    let mut prog = Program::new();
    let area = |c: &RecipeChoice| {
        let e = &data.entities[&c.machine];
        c.machine_time() * e.width() as f64 * e.height() as f64 / 9.0
    };
    let x: Vec<usize> = choices.iter().map(|c| prog.add_col(0.0, INF, area(c))).collect();
    let raw = raw_of(data, config);
    // A target the block can make is made, not passed through from a raw input (sulfuric acid on Vulcanus).
    let makeable: HashSet<&str> =
        choices.iter().flat_map(|c| c.recipe.products.iter().map(|p| p.name.as_str())).collect();
    let supply_allowed: IndexSet<String> = items
        .iter()
        .filter(|i| {
            sourced.contains(i.as_str())
                || (raw.contains(*i) && !(targets.contains_key(*i) && makeable.contains(i.as_str())))
        })
        .cloned()
        .collect();
    let supply_cost = |i: &str| if fluids.contains(i) { tun.supply_cost_fluid } else { tun.supply_cost_item };
    let s: IndexMap<String, usize> =
        supply_allowed.iter().map(|i| (i.clone(), prog.add_col(0.0, INF, supply_cost(i)))).collect();
    // Items the job voids by recycling may not leave the block (unless they are targets): their surplus is
    // destroyed. (And the items sinks.burn names, where a void recipe for them was among the choices.)
    let mut voided: HashSet<String> = if config.recycling.mode == "off" {
        HashSet::new()
    } else {
        config.recycling.void_items.iter().cloned().collect()
    };
    voided.extend(
        choices.iter().filter(|c| burn_allowed(c.recipe, config)).map(|c| c.recipe.ingredients[0].name.clone()),
    );
    // Items the job lets leave on a mixed belt (quality production's other qualities among them) leave almost free:
    // otherwise the planner would rather turn them into something else that leaves in smaller numbers.
    let may_leave: HashSet<&str> =
        config.mixed_outputs.iter().flat_map(|m| m.items.iter().map(|s| s.as_str())).collect();
    let surplus_cost = |i: &str| {
        (if fluids.contains(i) { tun.surplus_cost_fluid } else { tun.surplus_cost_item })
            * if may_leave.contains(i) { 0.01 } else { 1.0 }
    };
    let out: IndexMap<String, usize> = items
        .iter()
        .map(|i| {
            let hi = if voided.contains(i) && !targets.contains_key(i) { 0.0 } else { INF };
            let cost = if targets.contains_key(i) { 0.0 } else { surplus_cost(i) };
            (i.clone(), prog.add_col(0.0, hi, cost))
        })
        .collect();
    let row_of: HashMap<&str, usize> = items.iter().enumerate().map(|(k, i)| (i.as_str(), k)).collect();
    let mut rows: Vec<Vec<(usize, f64)>> = vec![Vec::new(); items.len()];
    for (k, m) in net.iter().enumerate() {
        for (item, v) in m {
            rows[row_of[item.as_str()]].push((x[k], *v));
        }
    }
    for (k, item) in items.iter().enumerate() {
        let t = targets.get(item).copied().unwrap_or(0.0);
        let mut coefs = std::mem::take(&mut rows[k]);
        if let Some(&sc) = s.get(item) {
            coefs.push((sc, 1.0));
        }
        coefs.push((out[item], -1.0));
        prog.add_row(t, t, coefs);
    }
    let snapshot = |sol: &Solution| Sol {
        x: x.iter().map(|&c| sol.value(c)).collect(),
        s: s.iter().map(|(i, &c)| (i.clone(), sol.value(c))).collect(),
        out: out.iter().map(|(i, &c)| (i.clone(), sol.value(c))).collect(),
    };
    // GLOP's primal simplex could cycle on this program (Py science 2 without olechemicals-from-skin ran an hour);
    // HiGHS gets two minutes as well, then the interior point method.
    let mut opts =
        Options { time_limit: Some(120.0), write_mps: std::env::var("FO_LP_DUMP").ok(), ..Default::default() };
    let mut sol = prog.solve(&opts);
    opts.write_mps = None;
    if !solved(sol.status) {
        warn(format!(
            "planner: the simplex gave up on the program ({}); solving it again with the interior point method",
            sol.status
        ));
        sol = prog.solve(&Options { ipm: true, ..opts.clone() });
    }
    if !solved(sol.status) {
        bail!("{}", no_plan_message(&choices, &targets, &supply_allowed, sol.status));
    }
    run.step(PlanStep::new(
        "relaxed",
        0,
        "the plain program's (fractional machines)",
        sol.objective,
        x.iter().filter(|&&c| sol.value(c) > EPS).count(),
    ));
    // Machines are whole: a recipe run at 1% of a machine costs a machine, not 1% of one. With many recipes to choose
    // from (Pyanodon's 10,000) the program above would rather run hundreds of recipes at slivers of a machine, each to
    // use up some by-product. So, for big recipe sets, it is solved again a few times with each recipe it used costed
    // per craft at its whole machines (ceil(m) / m times as much at m machines' worth); the solution whose whole
    // machines, inputs and leftovers cost least is kept.
    let true_cost = |sol: &Sol| -> f64 {
        let a: f64 = choices
            .iter()
            .zip(&sol.x)
            .map(
                |(c, &v)| {
                    if v <= EPS {
                        0.0
                    } else {
                        (v * c.machine_time() - 1e-6).ceil() / c.machine_time() * area(c)
                    }
                },
            )
            .sum();
        let b: f64 = sol.s.iter().map(|(i, v)| v * supply_cost(i)).sum();
        let d: f64 = sol.out.iter().map(|(i, v)| if targets.contains_key(i) { 0.0 } else { v * surplus_cost(i) }).sum();
        a + b + d
    };
    let used_of = |sol: &Sol| -> Vec<usize> { (0..choices.len()).filter(|&k| sol.x[k] > EPS).collect() };
    let machines_of = |sol: &Sol| -> f64 {
        choices.iter().zip(&sol.x).filter(|(_, &v)| v > EPS).map(|(c, &v)| (v * c.machine_time() - 1e-6).ceil()).sum()
    };
    let step = |kind: &'static str, round: usize, label: &str, sol: &Sol| {
        let cost = true_cost(sol);
        PlanStep { machines: machines_of(sol), ..PlanStep::new(kind, round, label, cost, used_of(sol).len()) }
    };
    let mut best = snapshot(&sol);
    let mut best_name = "the plain program's";
    run.step(step("round", 0, best_name, &best));
    // Other solutions balanced exactly beside [best] below: the one whose balance costs least is kept (a solution's
    // cost before the balance is not its cost after: the integer program's can lean on slivers the balance has to
    // replace with whole chains of recipes).
    let mut others: Vec<(&str, Sol)> = Vec::new();
    if choices.len() > 1000 {
        let mut best_cost = true_cost(&best);
        let mut cur = best.clone();
        let mut touched: IndexSet<usize> = used_of(&best).into_iter().collect();
        let first_used = touched.len();
        // Each round at most 2 minutes (a re-weighted program can stall the simplex); one that runs out ends the
        // rounds.
        let round_opts = Options { time_limit: Some(120.0), ..Default::default() };
        for round in 1..=6 {
            if run.stopped() {
                break;
            }
            for (k, c) in choices.iter().enumerate() {
                let v = cur.x[k];
                let m = v * c.machine_time();
                // At most 1,000 times a machine's area (a sliver of 1e-6 of a machine would weigh a million times and
                // leave the simplex with numbers it cannot handle).
                let cost =
                    if v > EPS { area(c) * f64::max((m - 1e-6).ceil(), 1.0) / f64::max(m, 1e-3) } else { area(c) };
                prog.set_cost(x[k], cost);
            }
            let st = prog.solve(&round_opts);
            if st.status != Status::Optimal {
                break;
            }
            let next = snapshot(&st);
            let used = used_of(&next);
            touched.extend(used.iter().copied());
            if used == used_of(&cur) {
                cur = next;
                continue;
            }
            cur = next;
            let cost = true_cost(&cur);
            run.step(step("round", round, "the rounds'", &cur));
            if cost < best_cost {
                best = cur.clone();
                best_cost = cost;
                best_name = "the rounds'";
            }
        }
        // Then a fixed charge per recipe: among the recipes those rounds touched, an integer program where a recipe
        // used at all costs at least one machine. Kept if its whole machines, inputs and leftovers cost less. Only
        // worth it when the rounds found other recipes to use: otherwise every recipe used is needed.
        let before = best_cost;
        let fc = if touched.len() == first_used || run.stopped() {
            None
        } else {
            let cands: Vec<usize> = touched.iter().copied().collect();
            fixed_charge(FixedCharge {
                choices: &choices,
                cands: &cands,
                net: &net,
                items: &items,
                targets: &targets,
                supply_allowed: &supply_allowed,
                voided: &voided,
                supply_cost: &supply_cost,
                surplus_cost: &surplus_cost,
                area: &area,
                start: &best,
                nodes: tun.fixed_charge_nodes,
                rounds: tun.fixed_charge_rounds,
                searches: tun.fixed_charge_searches,
                round: 1,
                run,
            })
        };
        if let Some(fc) = &fc {
            run.step(step("round", 0, "the integer program's", &fc.on));
            let cost = true_cost(&fc.on);
            if cost < best_cost {
                others.push((best_name, std::mem::replace(&mut best, fc.on.clone())));
                best_cost = cost;
                best_name = "the integer program's";
                if fc.all.x.iter().zip(&fc.on.x).any(|(a, o)| *a > EPS && *o <= EPS) {
                    others.push(("the integer program's with its slivers", fc.all.clone()));
                }
            }
        }
        if touched.len() > first_used {
            warn(format!(
                "planner: {} recipes tried; whole-machine cost {} -> {}{}, {} recipes used",
                touched.len(),
                fixed(before, 1),
                fixed(best_cost, 1),
                match (&fc, run.stopped()) {
                    (None, true) => " (stopped before or during the integer program)",
                    (None, false) => " (integer program: no solution in time)",
                    (Some(_), true) => " (the integer program stopped early: its best by then)",
                    (Some(_), false) => "",
                },
                used_of(&best).len()
            ));
        }
    }
    // The chosen recipes, solved again exactly ([balance_exactly]): [best]'s and each of the others', the cheapest
    // balance kept.
    if choices.len() > 1000 || best.x.iter().any(|&v| v > EPS && v < MIN_CRAFTS) {
        let mut balanced: Vec<(&str, f64, Exact)> = Vec::new();
        let mut failed: Option<Status> = None;
        let trace = std::env::var("FO_PLAN_TRACE").is_ok();
        for (name, from) in std::iter::once((best_name, &best)).chain(others.iter().map(|(n, s)| (*n, s))) {
            if trace {
                eprintln!(
                    "planner: {name}: {} recipes above 0, {} above {EPS:e}, whole-machine cost {}",
                    from.x.iter().filter(|&&v| v > 0.0).count(),
                    from.x.iter().filter(|&&v| v > EPS).count(),
                    fixed(true_cost(from), 1)
                );
            }
            match balance_exactly(&prog, &x, &choices, &area, from, &snapshot) {
                Ok(e) => {
                    run.step(step("balanced", 0, name, &e.sol));
                    balanced.push((name, true_cost(&e.sol), e))
                }
                Err(st) => {
                    failed.get_or_insert(st);
                }
            }
        }
        // The cheapest balanced (the first of equals: [best] before the others).
        balanced.sort_by(|a, b| a.1.total_cmp(&b.1));
        if balanced.len() > 1 {
            let each: Vec<String> = balanced
                .iter()
                .map(|(n, c, e)| format!("{n} {} ({} recipes)", fixed(*c, 1), used_of(&e.sol).len()))
                .collect();
            warn(format!("planner: balanced exactly, whole-machine cost: {}; {} kept", each.join(", "), balanced[0].0));
        }
        if balanced.is_empty() {
            warn(format!(
                "planner: solving the chosen recipes exactly failed ({}); the plan may be off by rounding",
                failed.unwrap_or(Status::Failed)
            ));
        } else {
            let (_, _, e) = balanced.swap_remove(0);
            for n in e.notes {
                warn(n);
            }
            best = e.sol;
        }
    }
    run.step(step("chosen", 0, best_name, &best));
    let crafts: Vec<(RecipeChoice<'a>, f64)> =
        choices.iter().zip(&best.x).filter(|(_, v)| **v > EPS).map(|(c, v)| (c.clone(), *v)).collect();
    let supply: IndexMap<String, f64> =
        best.s.iter().filter(|(_, v)| **v > EPS).map(|(k, v)| (k.clone(), *v)).collect();
    // What leaves the block: each target plus any surplus.
    let output: IndexMap<String, f64> = best
        .out
        .iter()
        .map(|(k, v)| (k.clone(), v + targets.get(k).copied().unwrap_or(0.0)))
        .filter(|(_, v)| *v > EPS)
        .collect();
    if tun.margin > 0.0 {
        let net_of: Vec<&IndexMap<String, f64>> =
            choices.iter().enumerate().filter(|(k, _)| best.x[*k] > EPS).map(|(k, _)| &net[k]).collect();
        let m = MarginIn {
            crafts: &crafts,
            net: &net_of,
            targets: &targets,
            supply_allowed: &supply_allowed,
            fluids: &fluids,
            tun,
            area: &area,
        };
        if let Some(r) = margin_rates(m, warn) {
            return Ok(r);
        }
    }
    for (k, v) in &output {
        if !targets.contains_key(k) && *v > 1e-6 {
            warn(format!("by-product {} leaves the block at {}/s", k, fixed(*v, 3)));
        }
    }
    Ok(LpResult { crafts, supply, output, targets, fluids, rings: BTreeSet::new() })
}

/// Why there is no plan: targets nothing can make, and what the targets need that nothing can make from what may
/// enter (walking down from each target through recipes whose ingredients cannot all be made, to items no usable
/// recipe makes at all).
fn no_plan_message(
    choices: &[RecipeChoice],
    targets: &IndexMap<String, f64>,
    supply_allowed: &IndexSet<String>,
    status: Status,
) -> String {
    let makes = |c: &RecipeChoice, t: &str| c.recipe.products.iter().any(|p| p.name == t);
    let missing: Vec<&String> =
        targets.keys().filter(|t| !choices.iter().any(|c| makes(c, t)) && !supply_allowed.contains(*t)).collect();
    let mut reach: HashSet<String> = supply_allowed.iter().cloned().collect();
    let mut grew = true;
    while grew {
        grew = false;
        for c in choices {
            if c.recipe.ingredients.iter().all(|i| reach.contains(&i.name)) {
                for p in &c.recipe.products {
                    if reach.insert(p.name.clone()) {
                        grew = true;
                    }
                }
            }
        }
    }
    let mut leaves: BTreeSet<String> = BTreeSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    fn down(
        item: &str,
        depth: i32,
        choices: &[RecipeChoice],
        reach: &HashSet<String>,
        seen: &mut HashSet<String>,
        leaves: &mut BTreeSet<String>,
    ) {
        if reach.contains(item) || !seen.insert(item.to_string()) || depth > 40 || leaves.len() >= 12 {
            return;
        }
        let makers: Vec<&RecipeChoice> =
            choices.iter().filter(|c| c.recipe.products.iter().any(|p| p.name == item)).collect();
        if makers.is_empty() {
            leaves.insert(item.to_string());
            return;
        }
        let unreached = |c: &RecipeChoice| c.recipe.ingredients.iter().filter(|i| !reach.contains(&i.name)).count();
        let mut pick = makers[0];
        for m in &makers[1..] {
            if unreached(m) < unreached(pick) {
                pick = m;
            }
        }
        let next: Vec<String> =
            pick.recipe.ingredients.iter().filter(|i| !reach.contains(&i.name)).map(|i| i.name.clone()).collect();
        for n in next {
            down(&n, depth + 1, choices, reach, seen, leaves);
        }
    }
    for t in targets.keys() {
        down(t, 0, choices, &reach, &mut seen, &mut leaves);
    }
    let mut msg = format!("No production plan: LP status {}", status);
    if !missing.is_empty() {
        msg += &format!("; nothing can make {}", kotlin_list(&missing));
    }
    if !leaves.is_empty() {
        msg += &format!(
            "; it needs, and nothing it may use makes: {} (add them to raw_resources or sources, or allow a machine that \
             makes them)",
            kotlin_list(&leaves)
        );
    }
    msg
}

#[derive(Clone, Copy)]
struct FixedCharge<'s, 'a> {
    choices: &'s [RecipeChoice<'a>],
    cands: &'s [usize],
    net: &'s [IndexMap<String, f64>],
    items: &'s [String],
    targets: &'s IndexMap<String, f64>,
    supply_allowed: &'s IndexSet<String>,
    voided: &'s HashSet<String>,
    supply_cost: &'s dyn Fn(&str) -> f64,
    surplus_cost: &'s dyn Fn(&str) -> f64,
    area: &'s dyn Fn(&RecipeChoice) -> f64,
    start: &'s Sol,
    nodes: i64,
    /// Searches at most (see [fixed_charge]).
    rounds: usize,
    /// Searches of each round, each with its own seed ([Options::searches]).
    searches: usize,
    /// This round (1, 2, ...).
    round: usize,
    run: &'s PlanRun,
}

/// The planner's balance as a mixed-integer program over the candidates only: each recipe's crafts x, and y = 1 if
/// it is used at all, x <= big * y, at a cost of one machine's area for y. The best solution found within the node
/// limit (a work limit, not a clock: the same plan whatever else the machine is doing), or none.
fn fixed_charge(f: FixedCharge) -> Option<FixedChargeSol> {
    // (FO_FC_CACHE=<file.json>: the solution read from the file when it is there, else written to it: to try what
    // comes after the program without solving it again. Only for the same job and version.)
    let cache = std::env::var("FO_FC_CACHE").ok();
    if let Some(c) = &cache {
        if let Some(sol) = std::fs::read_to_string(c).ok().and_then(|t| serde_json::from_str::<FixedChargeSol>(&t).ok()) {
            if sol.on.x.len() == f.choices.len() {
                eprintln!("planner: the fixed-charge solution from {c}");
                return Some(sol);
            }
        }
    }
    // (FO_FC_RESUME=<file.json>: a first round's solution, as FO_FC_CACHE writes it, to go on from.)
    let resumed = std::env::var("FO_FC_RESUME")
        .ok()
        .and_then(|c| std::fs::read_to_string(c).ok())
        .and_then(|t| serde_json::from_str::<FixedChargeSol>(&t).ok())
        .filter(|s| s.on.x.len() == f.choices.len());
    let mut cur = match resumed {
        Some(s) => s,
        None => fixed_charge_solved(f)?,
    };
    // Again from the best so far while that improves: its cost bounds each recipe's machines (see the program) far
    // more tightly than the rounds' start did, so the next search starts from a relaxation closer to whole machines.
    // Each time with the best's substitutes beside the candidates ([substitutes]).
    let mut cands: Vec<usize> = f.cands.to_vec();
    for round in 2..=f.rounds {
        if f.run.stopped() {
            break;
        }
        let added = substitutes(&cur.on, &cands, f);
        if std::env::var("FO_PLAN_TRACE").is_ok() {
            let names: Vec<&str> = added.iter().map(|&k| f.choices[k].recipe.name.as_str()).collect();
            eprintln!("planner: fixed charge, round {round}: {} substitutes [{}]", added.len(), names.join(", "));
        }
        cands.extend(added);
        let Some(next) = fixed_charge_solved(FixedCharge { start: &cur.all, cands: &cands, round, ..f }) else { break };
        if std::env::var("FO_PLAN_TRACE").is_ok() {
            eprintln!("planner: fixed charge, round {round}: objective {} -> {}", cur.objective, next.objective);
        }
        if next.objective >= cur.objective - 1e-6 * cur.objective.abs().max(1.0) {
            break;
        }
        cur = next;
    }
    if let Some(c) = &cache {
        let _ = std::fs::write(c, serde_json::to_string(&cur).unwrap_or_default());
    }
    Some(cur)
}

/// The recipes not among [cands] that could stand in for some of [sol]'s: each takes only what [sol]'s recipes make
/// or the block is supplied, and makes something they use or a target. Needing nothing new, one of them can replace a
/// chain at one machine (Py science 1: sap-01, a sap extractor its trees are put in once, for the four recipes of a
/// sap tree farm). The plain program never runs such a one when the chain costs less a sap in fractions of machines,
/// so the rounds never touch it. Py science 1, from the searches' best without them (58 recipes, objective 303.7): 87
/// substitutes, and the next search 170.3 with 27 recipes (Kotlin's plan: 50 recipes, its sap-01 a lucky touch of its
/// rounds). Those of the rounds' best instead (217 recipes) were 1331, a program twice the size that found no better
/// than 337.4 in 50 minutes.
fn substitutes(sol: &Sol, cands: &[usize], f: FixedCharge) -> Vec<usize> {
    let mut made: HashSet<&str> = f.supply_allowed.iter().map(|s| s.as_str()).collect();
    let mut used: HashSet<&str> = f.targets.keys().map(|s| s.as_str()).collect();
    for (k, &v) in sol.x.iter().enumerate() {
        if v <= EPS {
            continue;
        }
        for (i, &n) in &f.net[k] {
            if n > 0.0 {
                made.insert(i.as_str());
            } else if n < 0.0 {
                used.insert(i.as_str());
            }
        }
    }
    let known: HashSet<usize> = cands.iter().copied().collect();
    (0..f.choices.len())
        .filter(|k| !known.contains(k))
        .filter(|&k| {
            f.net[k].iter().all(|(i, &n)| n >= 0.0 || made.contains(i.as_str()))
                && f.net[k].iter().any(|(i, &n)| n > 0.0 && used.contains(i.as_str()))
        })
        .collect()
}

fn fixed_charge_solved(f: FixedCharge) -> Option<FixedChargeSol> {
    let mut p = Program::new();
    let x: Vec<usize> = f.cands.iter().map(|&k| p.add_col(0.0, INF, (f.area)(&f.choices[k]))).collect();
    let y: Vec<usize> = f
        .cands
        .iter()
        .map(|&k| p.add_int_col(0.0, 1.0, (f.area)(&f.choices[k]) / f.choices[k].machine_time()))
        .collect();
    let mut used: HashSet<&str> = f.targets.keys().map(|s| s.as_str()).collect();
    for &k in f.cands {
        used.extend(f.net[k].keys().map(|s| s.as_str()));
    }
    let its: Vec<&String> = f.items.iter().filter(|i| used.contains(i.as_str())).collect();
    let s: IndexMap<&String, usize> = f
        .supply_allowed
        .iter()
        .filter(|i| used.contains(i.as_str()))
        .map(|i| (i, p.add_col(0.0, INF, (f.supply_cost)(i))))
        .collect();
    let out: IndexMap<&String, usize> = its
        .iter()
        .map(|&i| {
            let hi = if f.voided.contains(i) && !f.targets.contains_key(i) { 0.0 } else { INF };
            let cost = if f.targets.contains_key(i) { 0.0 } else { (f.surplus_cost)(i) };
            (i, p.add_col(0.0, hi, cost))
        })
        .collect();
    for &item in &its {
        let t = f.targets.get(item).copied().unwrap_or(0.0);
        let mut coefs: Vec<(usize, f64)> = Vec::new();
        for (j, &k) in f.cands.iter().enumerate() {
            if let Some(v) = f.net[k].get(item) {
                coefs.push((x[j], *v));
            }
        }
        if let Some(&c) = s.get(item) {
            coefs.push((c, 1.0));
        }
        coefs.push((out[item], -1.0));
        p.add_row(t, t, coefs);
    }
    // The best solution so far as a start, so the solver has one to improve on (its supply and outputs as they were:
    // the start's recipes are all among the candidates).
    let mut start = vec![0.0; p.num_cols()];
    for (j, &k) in f.cands.iter().enumerate() {
        let v = f.start.x[k];
        start[x[j]] = v;
        start[y[j]] = if v > 1e-9 { 1.0 } else { 0.0 };
    }
    for (i, &c) in &s {
        start[c] = f.start.s.get(*i).copied().unwrap_or(0.0);
    }
    for (i, &c) in &out {
        start[c] = f.start.out.get(*i).copied().unwrap_or(0.0);
    }
    // x <= big * y, big as small as it can be without cutting off a solution better than the start: every cost is
    // positive or zero, so a recipe of a better solution costs (its crafts and its fixed charge) no more than the start's
    // whole objective. At most 500 machines all the same. The smaller big is, the closer the relaxation the solver
    // branches on is to whole machines (at 500 machines for every recipe, a recipe's fixed charge in the relaxation was
    // 1/500 of a machine for each machine it ran). Py science 1's first search (HiGHS, 5000 nodes): 515.8 with 500,
    // 339.9 with this bound; the next from there 303.7 (Kotlin's SCIP at 20000 nodes: 278.7, with sap-01 among its
    // recipes).
    let start_cost: f64 = start.iter().enumerate().map(|(c, v)| p.cost(c) * v).sum();
    for (j, &k) in f.cands.iter().enumerate() {
        let mt = f.choices[k].machine_time();
        let room = (start_cost - p.cost(y[j])).max(0.0) / p.cost(x[j]).max(1e-12);
        let big = (500.0 / mt).min(room * (1.0 + 1e-6) + 1e-9).max(start[x[j]]);
        p.add_row(-INF, 0.0, vec![(x[j], 1.0), (y[j], -big)]);
    }
    // A recipe switched on runs at least [MIN_CRAFTS], as the exact balance after it asks ([balance_exactly]), at the
    // same price for each craft/s it falls short (soft: a loop that cannot be raised stays below). Without it, Py
    // science 1's best ran carbon-black-phytoplankton at half the floor; raised there by the balance, its by-products
    // and inputs took 19 more recipes (53 recipes, whole-machine cost 281.1 -> 72 recipes, 380.9).
    for j in 0..f.cands.len() {
        let u = p.add_col(0.0, MIN_CRAFTS, FLOOR_PRICE);
        p.add_row(0.0, INF, vec![(x[j], 1.0), (u, 1.0), (y[j], -MIN_CRAFTS)]);
        debug_assert_eq!(u, start.len());
        start.push(if start[y[j]] > 0.5 { (MIN_CRAFTS - start[x[j]]).max(0.0) } else { 0.0 });
    }
    // (Beside FO_MIP_DUMP's file, <file>.names: what each column is, one a line, to read a solution of it by name.)
    if let Ok(dump) = std::env::var("FO_MIP_DUMP") {
        let mut names = vec![String::new(); p.num_cols()];
        for (j, &k) in f.cands.iter().enumerate() {
            let c = &f.choices[k];
            names[x[j]] = format!("x {} {}", c.recipe.name, c.machine);
            names[y[j]] = format!("y {} {}", c.recipe.name, c.machine);
            names[x.len() + y.len() + s.len() + out.len() + j] = format!("u {} {}", c.recipe.name, c.machine);
        }
        for (i, &c) in &s {
            names[c] = format!("s {i}");
        }
        for (i, &c) in &out {
            names[c] = format!("o {i}");
        }
        let _ = std::fs::write(format!("{dump}.names"), names.join("\n") + "\n");
    }
    // The clock stays only as a safety net. Whole means within 1e-9: at the solvers' default of 1e-6 (HiGHS's then)
    // the program ran Py logistic science's 424 recipes at y below 1e-6, 0.03 machines' worth that each cost a whole
    // machine in the plan (objective 1321, its recipes' whole machines 4376; at 1e-9: 2097 and 2088).
    // The solver is given the start's crafts and switches (as the Kotlin version hinted them) and completes the rest.
    // Py science 1's first search at 5000 nodes (SCIP, an Apple M5): 302.0 so; with the switches alone 382.7, with no
    // start 358.0; the whole start (a hair off somewhere under 1e-9) it dropped.
    let mut hint = vec![f64::NAN; start.len()];
    for (&xj, &yj) in x.iter().zip(&y) {
        hint[xj] = start[xj];
        hint[yj] = start[yj];
    }
    let label = format!("the integer program's, round {} ({} recipes to choose from)", f.round, f.cands.len());
    let trace = f.run.on_step.clone().map(|sink| {
        let (round, recipes, label) = (f.round, f.cands.len(), label.clone());
        Tracer(std::sync::Arc::new(move |p: TracePoint| {
            (sink.0)(PlanStep { point: Some(p), ..PlanStep::new("search", round, label.clone(), p.primal, recipes) })
        }))
    });
    let sol = p.solve(&Options {
        time_limit: Some(1800.0),
        mip_nodes: Some(f.nodes),
        mip_integrality: Some(1e-9),
        start: Some(hint),
        searches: f.searches,
        threads: f.run.threads(),
        trace,
        stop: f.run.stop.clone(),
        // (FO_MIP_DUMP=<file.mps>: the program written out, to try solver settings on it outside.)
        write_mps: std::env::var("FO_MIP_DUMP").ok(),
        ..Default::default()
    });
    if std::env::var("FO_PLAN_TRACE").is_ok() {
        eprintln!(
            "planner: fixed charge over {} recipes (the start at {:.1}): {} objective {}",
            f.cands.len(),
            start_cost,
            sol.status,
            sol.objective
        );
    }
    if !sol.status.has_solution() {
        return None;
    }
    f.run.step(PlanStep::new("searched", f.round, label, sol.objective, f.cands.len()));
    // A recipe the program left off (y = 0 within the solver's integrality tolerance, which solvers fill: y = 1e-10)
    // can still carry crafts of up to 500 machines times that y, a sliver it paid nothing for, that would cost a whole
    // machine in the plan (Pyanodon's chem_margin: 45 of them, 380 tiles of machines). So the solution is read both
    // ways, without them (what they made then made up by the exact balance) and with them, and both are balanced
    // exactly: without them can be far worse (Py logistic science: the balance took 445 more recipes).
    let mut on = vec![0.0; f.choices.len()];
    let mut all = vec![0.0; f.choices.len()];
    for (j, &k) in f.cands.iter().enumerate() {
        all[k] = sol.value(x[j]);
        if sol.value(y[j]) >= 0.5 {
            on[k] = sol.value(x[j]);
        }
    }
    let s: IndexMap<String, f64> = s.iter().map(|(i, &c)| ((*i).clone(), sol.value(c))).collect();
    let out: IndexMap<String, f64> = out.iter().map(|(i, &c)| ((*i).clone(), sol.value(c))).collect();
    Some(FixedChargeSol {
        on: Sol { x: on, s: s.clone(), out: out.clone() },
        all: Sol { x: all, s, out },
        objective: sol.objective,
    })
}

/// The fixed-charge program's solution, read two ways: [on] the recipes it switched on (y = 1), [all] every recipe it
/// ran, the slivers it left switched off included.
#[derive(serde::Serialize, serde::Deserialize)]
struct FixedChargeSol {
    on: Sol,
    all: Sol,
    /// The program's objective (infinite when read from a file that lacks it).
    #[serde(default = "infinite")]
    objective: f64,
}

fn infinite() -> f64 {
    f64::INFINITY
}

/// A solution's recipes balanced exactly, and the planner's notes on it.
struct Exact {
    sol: Sol,
    notes: Vec<String>,
}

/// The recipes [from] uses, solved again exactly (on a copy of [prog], the planner's plain program, [x] its recipe
/// columns). The integer program accepts balances off by up to about 1e-6/s, which at Py's rates makes items from
/// nothing (Py science 2: biofilm for nickel at 1.2e-7 crafts/s, its fibres from no recipe at all), and the rounds'
/// solution can carry slivers. Here the plain program balances every item exactly with the chosen recipes, others
/// allowed at 100 times their machine cost where the chosen cannot; and every recipe used runs at least [MIN_CRAFTS]
/// (a craft every 2.8 hours), so no flow is one the split, router and validator take for rounding (soft: a loop that
/// cannot be raised stays below, at a high cost). The solver's status when the program fails.
fn balance_exactly(
    prog: &Program,
    x: &[usize],
    choices: &[RecipeChoice],
    area: &dyn Fn(&RecipeChoice) -> f64,
    from: &Sol,
    snapshot: &dyn Fn(&Solution) -> Sol,
) -> std::result::Result<Exact, Status> {
    let mut prog = prog.clone();
    let chosen: HashSet<usize> = (0..choices.len()).filter(|&k| from.x[k] > 0.0).collect();
    for (k, c) in choices.iter().enumerate() {
        let ch = chosen.contains(&k);
        prog.set_cost(x[k], area(c) * if ch { 1.0 } else { 100.0 } + if ch { 0.0 } else { 1.0 });
        prog.set_bounds(x[k], 0.0, INF);
    }
    let mut slack: Vec<(usize, usize)> = Vec::new(); // (choice, its slack column)
    for k in (0..choices.len()).filter(|k| chosen.contains(k) && from.x[*k] > EPS) {
        let v = prog.add_col(0.0, MIN_CRAFTS, FLOOR_PRICE);
        prog.add_row(MIN_CRAFTS, INF, vec![(x[k], 1.0), (v, 1.0)]);
        slack.push((k, v));
    }
    let exact_opts = Options { time_limit: Some(60.0), ..Default::default() };
    // A recipe the exact balance brings in at a sliver is left out and the balance solved again (flooring it instead
    // snowballed: each floor needs more inputs, which bring more slivers; Py science 1 went from 63 recipes to 819).
    // One that cannot be left out (the balance fails without it) stays, as thin as it is.
    let mut forbidden: Vec<usize> = Vec::new();
    let mut round = 0;
    let mut st;
    loop {
        st = prog.solve(&exact_opts);
        if st.status != Status::Optimal {
            if forbidden.is_empty() {
                break;
            }
            // Leaving the last ones out broke the balance: let them back in and settle for the slivers.
            for &k in &forbidden {
                prog.set_bounds(x[k], 0.0, INF);
            }
            forbidden.clear();
            st = prog.solve(&exact_opts);
            break;
        }
        let thin_new: Vec<usize> = (0..choices.len())
            .filter(|k| {
                !chosen.contains(k) && {
                    let v = st.value(x[*k]);
                    v > EPS && v < MIN_CRAFTS
                }
            })
            .collect();
        if thin_new.is_empty() || round == 3 {
            break;
        }
        round += 1;
        for k in thin_new {
            prog.set_bounds(x[k], 0.0, 0.0);
            forbidden.push(k);
        }
    }
    if st.status != Status::Optimal {
        return Err(st.status);
    }
    let before = (0..choices.len()).filter(|&k| from.x[k] > EPS).count();
    let sol = snapshot(&st);
    if std::env::var("FO_PLAN_TRACE").is_ok() {
        // Each recipe the balance changed: its machines (crafts x machine time) before and after.
        for k in 0..choices.len() {
            let (a, b) = (from.x[k] * choices[k].machine_time(), sol.x[k] * choices[k].machine_time());
            if (a > EPS || b > EPS) && ((a - 1e-6).ceil() != (b - 1e-6).ceil() || (a > EPS) != (b > EPS)) {
                eprintln!("  balance: {} {:.4} -> {:.4} machines", choices[k].recipe.name, a, b);
            }
        }
        for k in (0..choices.len()).filter(|&k| from.x[k] > EPS && from.x[k] < MIN_CRAFTS) {
            eprintln!("  balance: below the floor: {} at {:e} crafts/s -> {:e}", choices[k].recipe.name, from.x[k], sol.x[k]);
        }
        for (i, v) in &sol.s {
            let was = from.s.get(i).copied().unwrap_or(0.0);
            if (v - was).abs() > 1e-6 {
                eprintln!("  balance: supply {i} {was:.6} -> {v:.6}/s");
            }
        }
    }
    let mut notes = Vec::new();
    let added: Vec<&str> =
        (0..choices.len()).filter(|k| sol.x[*k] > EPS && !chosen.contains(k)).map(|k| choices[k].recipe.name.as_str()).collect();
    let under: Vec<&str> =
        slack.iter().filter(|(_, v)| st.value(*v) > 1e-9).map(|(k, _)| choices[*k].recipe.name.as_str()).collect();
    if !added.is_empty() {
        notes.push(format!(
            "planner: balancing exactly took {} more recipes: {}",
            added.len(),
            added.iter().take(6).copied().collect::<Vec<_>>().join(", ")
        ));
    }
    if !under.is_empty() {
        notes.push(format!(
            "planner: {} recipes stay below {} crafts/s: {}",
            under.len(),
            crate::util::fmt::java_double(MIN_CRAFTS),
            under.iter().take(6).copied().collect::<Vec<_>>().join(", ")
        ));
    }
    let after = (0..choices.len()).filter(|&k| sol.x[k] > EPS).count();
    if before != after {
        notes.push(format!("planner: {} recipes -> {} balanced exactly", before, after));
    }
    Ok(Exact { sol, notes })
}

struct MarginIn<'s, 'a> {
    crafts: &'s [(RecipeChoice<'a>, f64)],
    /// Net amounts per craft of [crafts], in their order.
    net: &'s [&'s IndexMap<String, f64>],
    targets: &'s IndexMap<String, f64>,
    supply_allowed: &'s IndexSet<String>,
    fluids: &'s HashSet<String>,
    tun: &'s PlannerTuning,
    area: &'s dyn Fn(&RecipeChoice) -> f64,
}

/// planner.margin: the rates of the recipes in [crafts] raised (never lowered) until every item they make and use is
/// in surplus with makers slow and users fast by the margin, at the least machines and raw input. An item that cannot
/// be (it only goes round: a barrel, a cage, a heat brick) is found by solving for the least shortfall until nothing
/// else falls short, and is balanced exactly instead. None (with a warning) when the program fails.
fn margin_rates<'a>(m: MarginIn<'_, 'a>, warn: &mut dyn FnMut(String)) -> Option<LpResult<'a>> {
    let d = m.tun.margin;
    let n_used = m.crafts.len();
    let crafts_of = |k: usize| m.crafts[k].1;
    let made: HashSet<&str> =
        m.net.iter().flat_map(|n| n.iter().filter(|(_, v)| **v > 0.0).map(|(k, _)| k.as_str())).collect();
    let taken: HashSet<&str> =
        m.net.iter().flat_map(|n| n.iter().filter(|(_, v)| **v < 0.0).map(|(k, _)| k.as_str())).collect();
    // What may come in from outside is as good as raw: no surplus asked of it.
    let rows: Vec<String> = {
        let mut r: BTreeSet<&str> = made.intersection(&taken).copied().collect();
        r.extend(m.targets.keys().map(|s| s.as_str()).filter(|t| made.contains(t)));
        r.into_iter().filter(|i| !m.supply_allowed.contains(*i)).map(|s| s.to_string()).collect()
    };
    let flow: HashMap<&str, f64> = rows
        .iter()
        .map(|i| {
            let f: f64 =
                (0..n_used).map(|k| f64::max(-m.net[k].get(i).copied().unwrap_or(0.0), 0.0) * crafts_of(k)).sum();
            (i.as_str(), f + m.targets.get(i).copied().unwrap_or(0.0))
        })
        .collect();
    let supply_cost = |i: &str| if m.fluids.contains(i) { m.tun.supply_cost_fluid } else { m.tun.supply_cost_item };
    let mut rings: BTreeSet<String> = BTreeSet::new();
    // Variables are rates against the exact plan's and rows are divided by the item's flow: Py's rates span six
    // orders of magnitude and the plain program came back "abnormal".
    // Crafts per recipe, and the shortfall per item (stage 1).
    type Solved = (Vec<f64>, Vec<(String, f64)>);
    let solve = |stage: i32, rings: &BTreeSet<String>| -> Option<Solved> {
        let mut p = Program::new();
        let u: Vec<usize> = (0..n_used).map(|_| p.add_col(1.0, INF, 0.0)).collect();
        let mut slack: Vec<(String, usize)> = Vec::new();
        for i in &rows {
            let f = f64::max(flow[i.as_str()], 1e-12);
            let ring = rings.contains(i);
            let t = m.targets.get(i).copied().unwrap_or(0.0) / f;
            let mut coefs: Vec<(usize, f64)> = Vec::new();
            for (k, &uk) in u.iter().enumerate() {
                let Some(&n) = m.net[k].get(i) else { continue };
                let factor = if ring {
                    1.0
                } else if n > 0.0 {
                    1.0 - d
                } else {
                    1.0 + d
                };
                coefs.push((uk, n * crafts_of(k) / f * factor));
            }
            if stage == 1 && !ring {
                let v = p.add_col(0.0, INF, 1.0);
                coefs.push((v, 1.0));
                slack.push((i.clone(), v));
            }
            p.add_row(t, if ring { t } else { INF }, coefs);
        }
        if stage == 2 {
            for (k, &uk) in u.iter().enumerate() {
                let raw_use: f64 = m.net[k]
                    .iter()
                    .map(|(i, n)| if *n < 0.0 && m.supply_allowed.contains(i) { -n * supply_cost(i) } else { 0.0 })
                    .sum();
                p.set_cost(uk, crafts_of(k) * ((m.area)(&m.crafts[k].0) + raw_use));
            }
        }
        let sol = p.solve(&Options { time_limit: Some(60.0), ..Default::default() });
        if sol.status != Status::Optimal {
            return None;
        }
        Some((
            (0..n_used).map(|k| sol.value(u[k]) * crafts_of(k)).collect(),
            slack.into_iter().map(|(i, v)| (i, sol.value(v))).collect(),
        ))
    };
    let failed = |warn: &mut dyn FnMut(String)| {
        warn("planner: rates with a margin: the program failed; the plan stays balanced exactly".to_string());
    };
    for _ in 0..12 {
        let Some((_, slack)) = solve(1, &rings) else {
            failed(warn);
            return None;
        };
        let short: Vec<String> = slack.into_iter().filter(|(_, v)| *v > 1e-6).map(|(i, _)| i).collect();
        if short.is_empty() {
            break;
        }
        rings.extend(short);
    }
    let Some((x, _)) = solve(2, &rings) else {
        failed(warn);
        return None;
    };
    let mut balance: IndexMap<String, f64> = IndexMap::new();
    for (k, xk) in x.iter().enumerate() {
        for (i, n) in m.net[k] {
            *balance.entry(i.clone()).or_insert(0.0) += n * xk;
        }
    }
    let mut supply: Vec<(String, f64)> = balance
        .iter()
        .filter(|(i, v)| m.supply_allowed.contains(*i) && **v < -1e-9)
        .map(|(i, v)| (i.clone(), -v))
        .collect();
    supply.sort_by(|a, b| a.0.cmp(&b.0));
    let mut output: Vec<(String, f64)> = balance
        .iter()
        .filter(|(i, v)| **v > 1e-9 && (!rings.contains(*i) || m.targets.contains_key(*i)))
        .map(|(i, v)| (i.clone(), *v))
        .collect();
    output.sort_by(|a, b| a.0.cmp(&b.0));
    let before: f64 = m.crafts.iter().map(|(c, v)| v * (m.area)(c)).sum();
    let after: f64 = m.crafts.iter().zip(&x).map(|((c, _), v)| v * (m.area)(c)).sum();
    warn(format!(
        "planner: rates with a margin of {}%: machine time {} times the exact plan's; {} carriers balanced exactly{}",
        fixed(d * 100.0, 1),
        fixed(after / before, 2),
        rings.len(),
        if rings.is_empty() {
            String::new()
        } else {
            format!(": {}", rings.iter().take(8).cloned().collect::<Vec<_>>().join(", "))
        }
    ));
    Some(LpResult {
        crafts: m.crafts.iter().zip(x).map(|((c, _), v)| (c.clone(), v)).collect(),
        supply: supply.into_iter().collect(),
        output: output.into_iter().collect(),
        targets: m.targets.clone(),
        fluids: m.fluids.clone(),
        rings,
    })
}
