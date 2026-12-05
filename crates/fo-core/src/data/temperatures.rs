//! Port of src/main/kotlin/data/Temperatures.kt: fluid temperatures.
//!
//! In the game steam at 500° and steam at 250° are the same fluid at different temperatures, and a recipe may take
//! only steam of at least 500° (Pyanodon's `cool-steam-500-to-250` takes 500° steam and gives 250° steam). To the
//! planner, router and validator a fluid is its name, so such a recipe would take and give the same fluid on one pipe
//! network. Here a fluid that recipes make at more than one temperature becomes fluids of their own: at its default
//! temperature it keeps its plain name (so jobs and the base game are unchanged), at any other it is named
//! "name#temperature" ("steam#500"). A product takes its temperature's name; an ingredient that accepts a range
//! becomes recipe variants, one per temperature in its range that something makes ("cool-steam-500-to-250#1000"
//! takes steam#1000), or keeps the recipe's name when there is just one. Names go back to the game's with
//! [game_name] (blueprints, where an infinity pipe also gets the temperature, [temperature_of]).

use crate::data::data_model::{Ingredient, Recipe, RootData};
use crate::util::fmt::java_double;
use indexmap::IndexMap;
use std::collections::{BTreeMap, BTreeSet};

pub const TEMPERATURE_MARK: char = '#';

/// The game's name of a fluid or recipe named here with a temperature ("steam#500" -> "steam").
pub fn game_name(name: &str) -> &str {
    name.split(TEMPERATURE_MARK).next().unwrap_or(name)
}

/// The temperature in a fluid's name ("steam#500" -> 500.0), none for a plain name.
pub fn temperature_of(name: &str) -> Option<f64> {
    let (_, t) = name.split_once(TEMPERATURE_MARK)?;
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok()
}

fn fmt(t: f64) -> String {
    if t == t.floor() && t.abs() < 1e12 {
        (t as i64).to_string()
    } else {
        java_double(t)
    }
}

/// [name] at temperature [t] (its default temperature keeps the plain name).
pub fn fluid_at(name: &str, t: f64, default: f64) -> String {
    if t == default {
        name.to_string()
    } else {
        format!("{}{}{}", name, TEMPERATURE_MARK, fmt(t))
    }
}

/// A sorted set of temperatures (Kotlin `sortedSetOf<Double>()`).
#[derive(Default)]
struct Temps(BTreeSet<u64>);

impl Temps {
    fn key(t: f64) -> u64 {
        // An order-preserving key for doubles (no NaN here): flip the sign bit of positives, all bits of negatives.
        let b = t.to_bits();
        if b >> 63 == 0 {
            b | (1 << 63)
        } else {
            !b
        }
    }
    fn from_key(k: u64) -> f64 {
        f64::from_bits(if k >> 63 == 1 { k & !(1 << 63) } else { !k })
    }
    fn insert(&mut self, t: f64) {
        // (Like Kotlin's TreeSet<Double>: Double.compareTo orders -0.0 below 0.0, and keeps both.)
        self.0.insert(Self::key(t));
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn iter(&self) -> impl Iterator<Item = f64> + '_ {
        self.0.iter().map(|&k| Self::from_key(k))
    }
}

/// Splits fluids made at more than one temperature into fluids of their own (see the module documentation).
///
/// One difference from the Kotlin version: the new fluids are added to [RootData::fluids] in the order of their
/// names (Kotlin: Java's hash order of the names). Only their position in the map differs.
pub fn with_fluid_temperatures(mut data: RootData) -> RootData {
    let defaults: BTreeMap<String, f64> = data
        .fluids
        .iter()
        .map(|(k, f)| (k.clone(), f.default_temperature.unwrap_or(15.0)))
        .collect();
    let default = |f: &str| -> f64 { defaults.get(f).copied().unwrap_or(15.0) };
    // Temperatures each fluid is made at (products without one come out at the fluid's default).
    let mut made: BTreeMap<String, Temps> = BTreeMap::new();
    for r in data.recipes.values() {
        for p in r.products.iter().filter(|p| p.type_ == "fluid") {
            made.entry(p.name.clone())
                .or_default()
                .insert(p.temperature.unwrap_or_else(|| default(&p.name)));
        }
    }
    // Pumped or mined fluids come out at the resource's temperature (Py's geothermal water at 3000°).
    if let Some(res) = &data.resources {
        for r in res.values() {
            for p in r.products.iter().flatten().filter(|p| p.type_ == "fluid") {
                made.entry(p.name.clone())
                    .or_default()
                    .insert(p.temperature.unwrap_or_else(|| default(&p.name)));
            }
        }
    }
    // Only fluids whose data gives a default temperature (older data files have none: left as they are).
    let split: BTreeSet<String> = made
        .iter()
        .filter(|(f, ts)| {
            ts.len() > 1
                && data
                    .fluids
                    .get(*f)
                    .and_then(|x| x.default_temperature)
                    .is_some()
        })
        .map(|(f, _)| f.clone())
        .collect();
    if split.is_empty() {
        return data;
    }
    // Raw fluids (pumped or mined, or from no recipe) are at their default temperature.
    for f in &split {
        let d = default(f);
        made.get_mut(f).expect("made").insert(d);
    }

    fn accepts(ing: &Ingredient, t: f64) -> bool {
        if let Some(x) = ing.temperature {
            return t == x;
        }
        t >= ing.minimum_temperature.unwrap_or(f64::NEG_INFINITY)
            && t <= ing.maximum_temperature.unwrap_or(f64::INFINITY)
    }

    let mut recipes: IndexMap<String, Recipe> = IndexMap::new();
    for r in data.recipes.values() {
        let products: Vec<_> = r
            .products
            .iter()
            .map(|p| {
                if p.type_ == "fluid" && split.contains(&p.name) {
                    let mut q = p.clone();
                    q.name = fluid_at(
                        &p.name,
                        p.temperature.unwrap_or_else(|| default(&p.name)),
                        default(&p.name),
                    );
                    q
                } else {
                    p.clone()
                }
            })
            .collect();
        let main = r.main_product.as_ref().map(|m| {
            products
                .iter()
                .find(|it| game_name(&it.name) == m.name && it.type_ == m.type_)
                .cloned()
                .unwrap_or_else(|| m.clone())
        });
        // Per ingredient of a split fluid: the temperatures it may take.
        let choices: Vec<Vec<Ingredient>> = r
            .ingredients
            .iter()
            .map(|ing| {
                if !ing.is_fluid() || !split.contains(&ing.name) {
                    vec![ing.clone()]
                } else {
                    let d = default(&ing.name);
                    let opts: Vec<Ingredient> = made[&ing.name]
                        .iter()
                        .filter(|&t| accepts(ing, t))
                        .map(|t| Ingredient {
                            name: fluid_at(&ing.name, t, d),
                            ..ing.clone()
                        })
                        .collect();
                    if opts.is_empty() {
                        // Nothing made in range: a temperature nothing makes, so the recipe is never planned without a source.
                        let t = ing.temperature.or(ing.minimum_temperature).unwrap_or(d);
                        vec![Ingredient {
                            name: fluid_at(&ing.name, t, d),
                            ..ing.clone()
                        }]
                    } else {
                        opts
                    }
                }
            })
            .collect();
        let mut combos: Vec<Vec<Ingredient>> = vec![vec![]];
        for opts in &choices {
            combos = combos
                .iter()
                .flat_map(|c| {
                    opts.iter().map(move |o| {
                        let mut n = c.clone();
                        n.push(o.clone());
                        n
                    })
                })
                .take(16)
                .collect();
        }
        let single = combos.len() == 1;
        for ings in combos {
            let temps: Vec<f64> = ings
                .iter()
                .filter(|i| i.is_fluid())
                .filter_map(|i| temperature_of(&i.name))
                .collect();
            let name = if single || temps.is_empty() {
                r.name.clone()
            } else {
                let t: Vec<String> = temps.iter().map(|&t| fmt(t)).collect();
                format!(
                    "{}{}{}",
                    r.name,
                    TEMPERATURE_MARK,
                    t.join(&TEMPERATURE_MARK.to_string())
                )
            };
            let nr = Recipe {
                name: name.clone(),
                ingredients: ings,
                products: products.clone(),
                main_product: main.clone(),
                ..r.clone()
            };
            recipes.insert(name, nr);
        }
    }
    let mut fluids = data.fluids.clone();
    for f in &split {
        let Some(base) = data.fluids.get(f) else {
            continue;
        };
        let d = default(f);
        for t in made[f].iter() {
            let n = fluid_at(f, t, d);
            if &n != f {
                let mut nf = base.clone();
                nf.name = n.clone();
                nf.translated_name = format!("{} {}°", base.translated_name, fmt(t));
                fluids.insert(n, nf);
            }
        }
    }
    // Resources name their fluids the same way, so raw inputs from them match.
    if let Some(res) = data.resources.as_mut() {
        for r in res.values_mut() {
            if let Some(ps) = r.products.as_mut() {
                for p in ps.iter_mut() {
                    if p.type_ == "fluid" && split.contains(&p.name) {
                        p.name = fluid_at(
                            &p.name,
                            p.temperature.unwrap_or_else(|| default(&p.name)),
                            default(&p.name),
                        );
                    }
                }
            }
        }
    }
    data.recipes = recipes;
    data.fluids = fluids;
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(game_name("steam#500"), "steam");
        assert_eq!(game_name("steam"), "steam");
        assert_eq!(temperature_of("steam#500"), Some(500.0));
        assert_eq!(temperature_of("steam"), None);
        assert_eq!(fluid_at("steam", 500.0, 15.0), "steam#500");
        assert_eq!(fluid_at("steam", 15.0, 15.0), "steam");
        assert_eq!(fluid_at("x", 12.5, 15.0), "x#12.5");
    }
}
