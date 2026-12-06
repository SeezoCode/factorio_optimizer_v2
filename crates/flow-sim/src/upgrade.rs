//! Old model exports read as the check's exporter writes them now: port of tools/flow-sim/fix_probs.py,
//! add_fuel_cats.py and add_util.py, which rewrote exports in place. Here the missing fields are filled in as an export
//! is read for a run ([read_model]); the file stays as it is.
//!
//! The export carries no version that tells these apart (every one says `version: 1`), so each step is taken when its
//! field is missing:
//!
//! - **Chances** (fix_probs.py). Factorio 2.0 gives a product's chance as `independent_probability` (and a
//!   `shared_probability` range); the exporter read only `probability` until 2026-12-03 03:36 UTC, so an export made
//!   before then took every product as given on every craft (chem's pu-238, 1 in 100 salt-solution crafts, came every
//!   craft). Such an export has no `probability` on any product: then each recipe's products get their chance from the
//!   game data (independent x (max - min) of the shared range), matched by position, so a recipe that gives one item
//!   twice keeps each one's own chance (moondrop-seeds-mk02: 2 seeds for sure, 2 more at 0.5). A recipe whose products
//!   differ from the data's is left as it is and named. (fix_probs.py also repaired models its first version had
//!   patched, matching by name; none of the exports at hand is such a model: every export with chances has the data's.)
//! - **Fuel categories** (add_fuel_cats.py). The exporter read Factorio 1.1's `fuel_category`, which 2.0 no longer
//!   has, so an export made before 2026-12-03 21:30 UTC has none, and the model put any fuel into any burner (chem's
//!   meat-to-phosphate atomizer burnt the meat it works instead of coal). An item with fuel and no `fuel_categories`
//!   gets the data's.
//! - **Util** (add_util.py). A flow cell's `params.util`, its machine's planned share of its speed (planned crafts a
//!   second x recipe energy / (speed x (1 + productivity))), which the check's builder writes since 2026-12-03: worked
//!   out from the model itself where it is missing. Only the flow program's opt-in busy_free rule reads it, so an old
//!   run replays as it ran; with it, busy_free works on old exports too (the bench models, sweeps).
//!
//! The game data is the one that knows every recipe of the model (the base game's built-in recipes.json, else
//! data/pyanodon.json, else data/krastorio2.json of the repository), or a file given ([Data::File]).
//!
//! Not ported as upgrades: add_share_hands.py and fix_crafts_mean.py. Both change what the export's flow cells were
//! told, not a field the exporter missed: share_hands is a build setting (the belts' shares shrink by what a maker
//! hands to its neighbours), which `flow-sim model` builds when params.circuit_set asks for it; fix_crafts_mean.py set
//! each cell's planned crafts to its recipe's mean where tag.py had written the maximum, which the game ran with (the
//! check's tagging writes the mean since, and the built model takes it from the plan).

use crate::json::canonical;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The game data an upgrade takes chances and fuel categories from.
#[derive(Clone, Debug, Default)]
pub enum Data {
    /// The data that knows every recipe of the model (see the module's doc).
    #[default]
    Auto,
    /// This game data file.
    File(PathBuf),
    /// No upgrade: the export as it is.
    Off,
}

/// The game data's products (name, chance) by recipe and fuel categories by item.
pub struct GameData {
    /// Where it came from (for the notes).
    pub source: String,
    products: HashMap<String, Vec<(String, f64)>>,
    fuel_categories: HashMap<String, Vec<Value>>,
}

/// A Lua table as JSON: a list, or an object of the entries (by name, or "1", "2", ...).
fn entries(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Array(a)) => a.iter().collect(),
        Some(Value::Object(o)) => o.values().collect(),
        _ => vec![],
    }
}

/// A product's chance as the game rolls it: fix_probs.py chance().
pub fn chance(p: &Value) -> f64 {
    if let Some(x) = p.get("probability").and_then(Value::as_f64) {
        return x;
    }
    let ind = p.get("independent_probability").and_then(Value::as_f64).unwrap_or(1.0);
    let shared = p.get("shared_probability").map(|s| {
        s.get("max").and_then(Value::as_f64).unwrap_or(0.0) - s.get("min").and_then(Value::as_f64).unwrap_or(0.0)
    });
    ind * shared.unwrap_or(1.0)
}

impl GameData {
    /// From a game data document (the optimizer's data files: recipes and items as lists or objects).
    pub fn from_value(v: &Value, source: &str) -> GameData {
        let mut products = HashMap::new();
        let named = |x: &Value| x.get("name").and_then(Value::as_str).map(str::to_string);
        let recipes = v.get("recipes");
        let by_key: Vec<(String, &Value)> = match recipes {
            Some(Value::Object(o)) => o.iter().map(|(k, r)| (k.clone(), r)).collect(),
            _ => entries(recipes).into_iter().filter_map(|r| Some((named(r)?, r))).collect(),
        };
        for (name, r) in by_key {
            let ps = entries(r.get("products"))
                .into_iter()
                .map(|p| (p.get("name").and_then(Value::as_str).unwrap_or_default().to_string(), chance(p)))
                .collect();
            products.insert(name, ps);
        }
        let mut fuel_categories = HashMap::new();
        let items = v.get("items");
        let by_key: Vec<(String, &Value)> = match items {
            Some(Value::Object(o)) => o.iter().map(|(k, i)| (k.clone(), i)).collect(),
            _ => entries(items).into_iter().filter_map(|i| Some((named(i)?, i))).collect(),
        };
        for (name, it) in by_key {
            let cs: Vec<Value> = entries(it.get("fuel_categories")).into_iter().cloned().collect();
            if !cs.is_empty() {
                fuel_categories.insert(name, cs);
            }
        }
        GameData { source: source.to_string(), products, fuel_categories }
    }

    /// Does it know every recipe of [model]?
    fn knows(&self, model: &Value) -> bool {
        model
            .get("recipes")
            .and_then(Value::as_object)
            .is_some_and(|rs| rs.keys().all(|k| self.products.contains_key(k)))
    }
}

/// The repository (FO_REPO, else the one this was built in): where data/ is.
pub fn repo() -> PathBuf {
    match std::env::var("FO_REPO") {
        Ok(r) => PathBuf::from(r),
        Err(_) => {
            let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            p.canonicalize().unwrap_or(p)
        }
    }
}

fn read_data(path: &Path) -> Result<GameData> {
    let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
    let v: Value = serde_json::from_str(&text).with_context(|| path.display().to_string())?;
    Ok(GameData::from_value(&v, &path.display().to_string()))
}

/// The game data for [model] by [data]: the given file, or the first of the base game's, Pyanodon's and Krastorio's
/// that knows all of its recipes (none: no data knows them all).
pub fn data_for(model: &Value, data: &Data) -> Result<Option<GameData>> {
    match data {
        Data::Off => Ok(None),
        Data::File(p) => read_data(p).map(Some),
        Data::Auto => {
            let base = fo_core::data::loader::read_resource_or_file("recipes.json")?;
            let v: Value = serde_json::from_str(&base).context("the built-in recipes.json")?;
            let g = GameData::from_value(&v, "the built-in recipes.json");
            if g.knows(model) {
                return Ok(Some(g));
            }
            let repo = repo();
            for f in ["data/pyanodon.json", "data/krastorio2.json"] {
                let p = repo.join(f);
                if p.is_file() {
                    let g = read_data(&p)?;
                    if g.knows(model) {
                        return Ok(Some(GameData { source: f.to_string(), ..g }));
                    }
                }
            }
            Ok(None)
        }
    }
}

/// What the upgrade did (or would need).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    /// Products given their chance ("recipe->product:old->new").
    pub chances: Vec<String>,
    /// Recipes whose products are not the data's (left as they are).
    pub unmatched: Vec<String>,
    /// Items given their fuel categories.
    pub fuel_categories: Vec<String>,
    /// Flow cells given params.util.
    pub util: usize,
    /// The game data used, if any was needed.
    pub source: Option<String>,
    /// Chances or fuel categories were missing but no game data knows the model's recipes.
    pub no_data: bool,
}

impl Done {
    pub fn changed(&self) -> bool {
        !self.chances.is_empty() || !self.fuel_categories.is_empty() || self.util > 0
    }

    /// One line on what was done, for the log (none when nothing was).
    pub fn note(&self) -> Option<String> {
        let mut parts = vec![];
        if !self.chances.is_empty() {
            parts.push(format!("chances on {} products", self.chances.len()));
        }
        if !self.fuel_categories.is_empty() {
            parts.push(format!("fuel categories on {} items", self.fuel_categories.len()));
        }
        if self.util > 0 {
            parts.push(format!("util on {} flow cells", self.util));
        }
        let mut s =
            if parts.is_empty() { String::new() } else { format!("an old export upgraded: {}", parts.join(", ")) };
        if let Some(src) = self.source.as_ref().filter(|_| !self.chances.is_empty() || !self.fuel_categories.is_empty())
        {
            s += &format!(" (from {src})");
        }
        if !self.unmatched.is_empty() {
            s += &format!(
                "{}{} recipes unmatched in the game data: {:?}",
                if s.is_empty() { "" } else { "; " },
                self.unmatched.len(),
                &self.unmatched[..self.unmatched.len().min(5)]
            );
        }
        if self.no_data {
            s += &format!(
                "{}an old export without chances or fuel categories, and no game data knows all of its recipes: read as it is",
                if s.is_empty() { "" } else { "; " }
            );
        }
        (!s.is_empty()).then_some(s)
    }
}

/// Does an export lack chances (no product of any recipe has a `probability`)?
fn lacks_chances(model: &Value) -> bool {
    let Some(rs) = model.get("recipes").and_then(Value::as_object) else { return false };
    !rs.values().any(|r| entries(r.get("products")).iter().any(|p| p.get("probability").is_some()))
}

/// The items with fuel and no fuel categories.
fn lacking_fuel_categories(model: &Value) -> Vec<String> {
    let Some(items) = model.get("items").and_then(Value::as_object) else { return vec![] };
    items
        .iter()
        .filter(|(_, it)| {
            it.get("fuel").and_then(Value::as_f64).unwrap_or(0.0) > 0.0 && it.get("fuel_categories").is_none()
        })
        .map(|(n, _)| n.clone())
        .collect()
}

/// An object with [k] set, its keys in sorted order again (the loader reads models in sorted key order).
fn set_sorted(obj: &mut Value, k: &str, v: Value) {
    if let Value::Object(m) = obj {
        m.insert(k.to_string(), v);
        let taken = std::mem::take(m);
        *obj = canonical(Value::Object(taken));
    }
}

/// The model's recipes' products as a mutable list (a Lua table comes as a list, or an object keyed "1", "2", ...).
fn products_mut(r: &mut Value) -> Vec<&mut Value> {
    match r.get_mut("products") {
        Some(Value::Array(a)) => a.iter_mut().collect(),
        Some(Value::Object(o)) => {
            let mut kv: Vec<(usize, &mut Value)> =
                o.iter_mut().filter_map(|(k, x)| k.parse::<usize>().ok().map(|i| (i, x))).collect();
            kv.sort_by_key(|p| p.0);
            kv.into_iter().map(|p| p.1).collect()
        }
        _ => vec![],
    }
}

/// Fills in what an old export lacks (see the module's doc), with the game data [data] gives when chances or fuel
/// categories are missing. Objects it changes keep their keys in sorted order.
pub fn upgrade(model: &mut Value, data: &Data) -> Result<Done> {
    let mut done = Done::default();
    if matches!(data, Data::Off) {
        return Ok(done);
    }
    let need_chances = lacks_chances(model);
    let need_fuel = lacking_fuel_categories(model);
    if need_chances || !need_fuel.is_empty() {
        match data_for(model, data)? {
            None => done.no_data = true,
            Some(g) => {
                done.source = Some(g.source.clone());
                if need_chances {
                    chances(model, &g, &mut done);
                }
                if let Some(items) = model.get_mut("items").and_then(Value::as_object_mut) {
                    for n in need_fuel {
                        if let (Some(cs), Some(it)) = (g.fuel_categories.get(&n), items.get_mut(&n)) {
                            set_sorted(it, "fuel_categories", Value::Array(cs.clone()));
                            done.fuel_categories.push(n);
                        }
                    }
                }
            }
        }
    }
    done.util = util(model);
    Ok(done)
}

/// fix_probs.py fix(): every product given its chance from [g], by position, where the recipe's products are the
/// data's.
fn chances(model: &mut Value, g: &GameData, done: &mut Done) {
    let Some(rs) = model.get_mut("recipes").and_then(Value::as_object_mut) else { return };
    let mut names: Vec<String> = rs.keys().cloned().collect();
    names.sort();
    for name in names {
        let Some(game) = g.products.get(&name) else { continue };
        let r = rs.get_mut(&name).expect("a recipe of the model");
        let mut prods = products_mut(r);
        let same = prods.len() == game.len()
            && prods.iter().zip(game).all(|(p, (n, _))| p.get("name").and_then(Value::as_str) == Some(n.as_str()));
        if !same {
            done.unmatched.push(name);
            continue;
        }
        for (p, (pn, c)) in prods.iter_mut().zip(game) {
            let old = p.get("probability").and_then(Value::as_f64).unwrap_or(1.0);
            if (old - c).abs() > 1e-12 {
                if *c >= 1.0 {
                    if let Value::Object(m) = p {
                        m.shift_remove("probability");
                    }
                } else {
                    set_sorted(p, "probability", serde_json::json!(c));
                }
                done.chances.push(format!("{name}->{pn}:{}->{}", fmt_g(old), fmt_g(*c)));
            }
        }
    }
}

/// Python's format(x, 'g') for the notes.
fn fmt_g(x: f64) -> String {
    fo_check::py::fmt_g(x)
}

/// add_util.py: each flow cell (an entity's `cell` with a flow_cfg) whose params lack util gets its machine's planned
/// share of its speed. Returns how many did.
fn util(model: &mut Value) -> usize {
    let Some(ents) = model.get("entities").and_then(Value::as_array) else { return 0 };
    let energy =
        |r: &str| model.get("recipes").and_then(|rs| rs.get(r)).and_then(|x| x.get("energy")).and_then(Value::as_f64);
    let idx: HashMap<u64, usize> =
        ents.iter().enumerate().filter_map(|(i, e)| e.get("id").and_then(Value::as_u64).map(|id| (id, i))).collect();
    let mut set: Vec<(usize, f64)> = vec![];
    for e in ents {
        let (Some(cid), Some(r)) = (e.get("cell").and_then(Value::as_u64), e.get("recipe").and_then(Value::as_str))
        else {
            continue;
        };
        let speed = e.get("speed").and_then(Value::as_f64).unwrap_or(0.0);
        let Some(&ci) = idx.get(&cid) else { continue };
        // (a cell without params has no planned crafts either)
        let Some(p) = ents[ci].get("flow_cfg").and_then(|c| c.get("params")) else { continue };
        if speed == 0.0 || p.get("util").is_some() {
            continue;
        }
        let crafts = p.get("crafts").and_then(Value::as_f64).unwrap_or(0.0);
        let Some(en) = energy(r).filter(|x| *x != 0.0) else { continue };
        if crafts == 0.0 {
            continue;
        }
        let prod = e.get("productivity").and_then(Value::as_f64).unwrap_or(0.0);
        set.push((ci, crafts * en / (speed * (1.0 + prod))));
    }
    let ents = model.get_mut("entities").and_then(Value::as_array_mut).expect("entities");
    let n = set.len();
    for (ci, u) in set {
        let p = ents[ci].get_mut("flow_cfg").and_then(|c| c.get_mut("params")).expect("a flow cell's params");
        set_sorted(p, "util", serde_json::json!(u));
    }
    n
}

/// A model document read for a run: the file (plain or gzipped, keys in sorted order) with what an old export lacks
/// filled in by [data] (see [upgrade]).
pub fn read_model(path: &Path, data: &Data) -> Result<(Value, Done)> {
    let mut m = crate::json::read_file(path)?;
    let done = upgrade(&mut m, data).with_context(|| format!("upgrading {}", path.display()))?;
    Ok((m, done))
}
