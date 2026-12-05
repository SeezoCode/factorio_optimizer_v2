//! Rocket launch products; port of src/main/kotlin/plan/Launches.kt.

use crate::data::data_model::{Ingredient, Product, RootData};
use crate::data::temperatures::TEMPERATURE_MARK;
use serde_json::Value;

/// Marks a rocket part recipe that also launches a payload ("rocket-part#launch-capsule"); the game's name is before it.
pub const LAUNCH_MARK: &str = "#launch-";

const _: () = assert!(TEMPERATURE_MARK == '#');

/// Whether [recipe] is a rocket part recipe with a payload (see [with_launch_products]).
pub fn is_launch(recipe: &str) -> bool {
    recipe.contains(LAUNCH_MARK)
}

fn num(o: &serde_json::Map<String, Value>, k: &str) -> Option<f64> {
    match o.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

/// Pyanodon's production, utility and space science need what comes back from launching an item in a rocket (a
/// capsule brings 500 filled tholins vessels, a satellite destabilized toxirus). For each rocket silo's part recipe
/// and each item with launch products, a variant of the part recipe that also takes 1 / rocket_parts_required of the
/// item (inserted into the silo, it rides the rocket) and gives 1 / rocket_parts_required of what comes back (in the
/// silo's result slots, taken out like any product). Its parts are not counted as launched; the blueprint sets the
/// game's part recipe.
pub fn with_launch_products(data: RootData) -> RootData {
    let mut payloads: Vec<(String, Vec<Product>)> = Vec::new();
    for item in data.items.values() {
        let Some(Value::Array(lp)) = &item.rocket_launch_products else { continue };
        let products: Vec<Product> = lp
            .iter()
            .filter_map(|e| {
                let o = e.as_object()?;
                let name = match o.get("name")? {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return None,
                };
                let amount = num(o, "amount").unwrap_or_else(|| {
                    (num(o, "amount_min").unwrap_or(0.0) + num(o, "amount_max").unwrap_or(0.0)) / 2.0
                });
                let type_ = o.get("type").and_then(|t| t.as_str()).unwrap_or("item").to_string();
                Some(Product {
                    type_,
                    name,
                    amount: amount * num(o, "probability").unwrap_or(1.0),
                    ..Default::default()
                })
            })
            .filter(|p| p.amount > 0.0)
            .collect();
        if !products.is_empty() {
            payloads.push((item.name.clone(), products));
        }
    }
    if payloads.is_empty() {
        return data;
    }
    let mut recipes = data.recipes.clone();
    for silo in data.entities.values().filter_map(|e| e.as_rocket_silo()).filter(|s| s.rocket_parts_required > 1) {
        let Some(part) = silo.fixed_recipe.as_ref().and_then(|r| data.recipes.get(r)) else { continue };
        let n = silo.rocket_parts_required as f64;
        for (payload, back) in &payloads {
            let name = format!("{}{}{}", part.name, LAUNCH_MARK, payload);
            let products: Vec<Product> = back.iter().map(|p| Product { amount: p.amount / n, ..p.clone() }).collect();
            let mut r = part.clone();
            r.name = name.clone();
            r.ingredients.push(Ingredient {
                type_: "item".into(),
                name: payload.clone(),
                amount: 1.0 / n,
                ..Default::default()
            });
            r.main_product = products.first().cloned();
            r.products = products;
            // The game hides its part recipe (a silo is set to it, never chosen); a payload's variant is a choice.
            r.hidden = Some(false);
            recipes.insert(name, r);
        }
    }
    RootData { recipes, ..data }
}
