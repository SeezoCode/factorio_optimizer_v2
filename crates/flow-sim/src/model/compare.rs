//! The differences between two model documents (one built from the layout, one the game's export of the same
//! blueprint): entities matched by name and position, unit numbers, fluid segments and circuit networks mapped
//! from one to the other, and every field the loader reads compared. Left out: what the loader does not read or
//! what is no part of the factory (the entity's active flag; a status other than a crafting machine's; a pipe's
//! bounding box, which in 2.x follows its connections; the clock, tick and t0) and the absolute values of ids (only
//! what they point at). Lists the game fills from a set (fuel categories) are compared as sets.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Fields not compared, by entity: not read by the loader, or the clock.
const IGNORED: [&str; 2] = ["id", "active"];

#[derive(Default, Debug)]
pub struct Diff {
    pub lines: Vec<String>,
    /// Differences by field (entity type/field or top-level key).
    pub by_field: BTreeMap<String, usize>,
    pub matched: usize,
    pub only_a: usize,
    pub only_b: usize,
}

impl Diff {
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} entities matched, {} only in the first, {} only in the second; {} differences",
            self.matched,
            self.only_a,
            self.only_b,
            self.lines.len()
        );
        for (k, n) in &self.by_field {
            s.push_str(&format!("\n  {}: {}", k, n));
        }
        s
    }

    fn note(&mut self, field: &str, line: String) {
        *self.by_field.entry(field.to_string()).or_insert(0) += 1;
        self.lines.push(line);
    }
}

fn empty(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Object(o) => o.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn same_num(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9 + 1e-6 * a.abs().max(b.abs())
}

/// One-to-one maps of ids built as the comparison meets them (segments, circuit networks).
#[derive(Default)]
struct Bijection {
    ab: BTreeMap<i64, i64>,
    ba: BTreeMap<i64, i64>,
}

impl Bijection {
    fn same(&mut self, a: i64, b: i64) -> bool {
        match (self.ab.get(&a), self.ba.get(&b)) {
            (None, None) => {
                self.ab.insert(a, b);
                self.ba.insert(b, a);
                true
            }
            (Some(&x), Some(&y)) => x == b && y == a,
            _ => false,
        }
    }
}

struct Ctx {
    ids: BTreeMap<u64, u64>,
    segs: Bijection,
    nets: Bijection,
}

/// Keys whose values are unit numbers.
const ID_KEYS: [&str; 12] =
    ["entity", "pickup", "drop", "ug_pair", "cell", "chest", "loader", "gate", "belt", "machine", "container", "net"];
const ID_LISTS: [&str; 4] = ["inputs", "outputs", "rx_chests", "rx_done"];

fn eq(ctx: &mut Ctx, key: &str, a: &Value, b: &Value) -> bool {
    if empty(a) && empty(b) {
        return true;
    }
    if key == "categories" || key == "fuel_categories" {
        return sorted(a) == sorted(b);
    }
    if ID_KEYS.contains(&key) {
        return match (a.as_u64(), b.as_u64()) {
            (Some(x), Some(y)) => ctx.ids.get(&x) == Some(&y),
            _ => a == b,
        };
    }
    if key == "segment" {
        return match (a.as_i64(), b.as_i64()) {
            (Some(x), Some(y)) => ctx.segs.same(x, y),
            _ => a == b,
        };
    }
    if key == "nets" {
        let (Some(x), Some(y)) = (a.as_object(), b.as_object()) else { return a == b };
        if x.len() != y.len() {
            return false;
        }
        return x.iter().all(|(k, v)| match (v.as_i64(), y.get(k).and_then(|w| w.as_i64())) {
            (Some(p), Some(q)) => ctx.nets.same(p, q),
            _ => false,
        });
    }
    if ID_LISTS.contains(&key) {
        let la: Vec<u64> = super::protos::list(Some(a))
            .iter()
            .filter_map(|x| x.as_u64())
            .map(|x| ctx.ids.get(&x).copied().unwrap_or(0))
            .collect();
        let lb: Vec<u64> = super::protos::list(Some(b)).iter().filter_map(|x| x.as_u64()).collect();
        return la == lb;
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => same_num(x.as_f64().unwrap_or(0.0), y.as_f64().unwrap_or(0.0)),
        (Value::Object(x), Value::Object(y)) => {
            let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
            keys.into_iter().all(|k| eq(ctx, k, x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null)))
        }
        (Value::Array(_), _) | (_, Value::Array(_)) => {
            let la = super::protos::list(Some(a));
            let lb = super::protos::list(Some(b));
            la.len() == lb.len() && la.iter().zip(lb.iter()).all(|(p, q)| eq(ctx, key, p, q))
        }
        _ => a == b,
    }
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 300 {
        format!("{}...", &s[..300])
    } else {
        s
    }
}

/// An entity's key for matching: its name and position. (A flow combinator's two hidden outputs stand on its own
/// position, one wired to its red output and one to its green: told apart by the colour they carry.)
fn pos_key(e: &Value) -> (String, i64, i64) {
    let p = super::protos::list(e.get("pos"));
    let g = |k: usize| p.get(k).and_then(|x| x.as_f64()).map(|v| (v * 256.0).round() as i64).unwrap_or(0);
    let mut name = e.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
    if name == "flow-combinator-output" {
        let red = e.get("nets").and_then(|n| n.get("circuit_red")).is_some();
        name.push_str(if red { "#red" } else { "#green" });
    }
    (name, g(0), g(1))
}

/// The differences between [a] (built) and [b] (the game's).
pub fn compare(a: &Value, b: &Value) -> Diff {
    let mut d = Diff::default();
    let ea = super::protos::list(a.get("entities"));
    let eb = super::protos::list(b.get("entities"));
    let mut at_b: BTreeMap<(String, i64, i64), &Value> = BTreeMap::new();
    for e in &eb {
        at_b.insert(pos_key(e), e);
    }
    let mut ctx = Ctx { ids: BTreeMap::new(), segs: Bijection::default(), nets: Bijection::default() };
    let mut pairs: Vec<(&Value, &Value)> = vec![];
    let mut seen_b: BTreeSet<u64> = BTreeSet::new();
    for e in &ea {
        match at_b.get(&pos_key(e)) {
            Some(o) => {
                if let (Some(x), Some(y)) = (e.get("id").and_then(|v| v.as_u64()), o.get("id").and_then(|v| v.as_u64()))
                {
                    ctx.ids.insert(x, y);
                    seen_b.insert(y);
                }
                pairs.push((e, o));
            }
            None => {
                d.only_a += 1;
                d.note("entity only in the first", format!("only in the first: {} at {}", e["name"], short(&e["pos"])));
            }
        }
    }
    for e in &eb {
        if !e.get("id").and_then(|v| v.as_u64()).is_some_and(|y| seen_b.contains(&y)) {
            d.only_b += 1;
            d.note("entity only in the second", format!("only in the second: {} at {}", e["name"], short(&e["pos"])));
        }
    }
    d.matched = pairs.len();
    // The order of the entities (the simulator steps them in the export's order): the matched ones of the first in
    // the second's order.
    let order_b: Vec<u64> =
        eb.iter().filter_map(|e| e.get("id").and_then(|v| v.as_u64())).filter(|y| seen_b.contains(y)).collect();
    let order_a: Vec<u64> = pairs.iter().filter_map(|(_, o)| o.get("id").and_then(|v| v.as_u64())).collect();
    if let Some(k) = (0..order_a.len().min(order_b.len())).find(|&k| order_a[k] != order_b[k]) {
        let at =
            |id: u64| eb.iter().find(|e| e.get("id").and_then(|v| v.as_u64()) == Some(id)).map(|e| short(&e["name"]));
        d.note(
            "entity order",
            format!("entity order: #{} is {:?} here, {:?} in the second", k, at(order_a[k]), at(order_b[k])),
        );
    }
    for (x, y) in pairs {
        let t = x.get("type").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let crafter = t == "assembling-machine" || t == "furnace" || t == "rocket-silo";
        let (Some(ox), Some(oy)) = (x.as_object(), y.as_object()) else { continue };
        let keys: BTreeSet<&String> = ox.keys().chain(oy.keys()).collect();
        for k in keys {
            let pipe = t == "pipe" || t == "pipe-to-ground" || t == "infinity-pipe";
            if IGNORED.contains(&k.as_str()) || (k == "status" && !crafter) || (k == "bbox" && pipe) {
                continue;
            }
            let (va, vb) = (ox.get(k).unwrap_or(&Value::Null), oy.get(k).unwrap_or(&Value::Null));
            if !eq(&mut ctx, k, va, vb) {
                d.note(
                    &format!("{}.{}", t, k),
                    format!("{} at {}: {} = {} / {}", x["name"], short(&x["pos"]), k, short(va), short(vb)),
                );
            }
        }
    }
    // The check's records, keyed by what they point at.
    for (key, by) in [("sources", "chest"), ("sinks", "chest"), ("primes", "machine")] {
        let la = super::protos::list(a.get(key));
        let lb = super::protos::list(b.get(key));
        let mut mb: BTreeMap<u64, &Value> = BTreeMap::new();
        for r in &lb {
            if let Some(c) = r.get(by).and_then(|v| v.as_u64()) {
                mb.insert(c, r);
            }
        }
        let mut used = BTreeSet::new();
        for r in &la {
            let c = r.get(by).and_then(|v| v.as_u64()).and_then(|c| ctx.ids.get(&c).copied());
            match c.and_then(|c| mb.get(&c).map(|o| (c, *o))) {
                Some((c, o)) => {
                    used.insert(c);
                    if !eq(&mut ctx, key, r, o) {
                        d.note(key, format!("{}: {} / {}", key, short(r), short(o)));
                    }
                }
                None => d.note(key, format!("{} only in the first: {}", key, short(r))),
            }
        }
        for (c, o) in mb {
            if !used.contains(&c) {
                d.note(key, format!("{} only in the second: {}", key, short(o)));
            }
        }
    }
    let skip: BTreeSet<&str> = ["entities", "sources", "sinks", "primes", "tick", "t0"].into_iter().collect();
    let (Some(oa), Some(ob)) = (a.as_object(), b.as_object()) else { return d };
    let keys: BTreeSet<&String> = oa.keys().chain(ob.keys()).collect();
    for k in keys {
        if skip.contains(k.as_str()) {
            continue;
        }
        let (va, vb) = (oa.get(k).unwrap_or(&Value::Null), ob.get(k).unwrap_or(&Value::Null));
        let (va, vb) = if k == "carrier_base" { (sorted(va), sorted(vb)) } else { (va.clone(), vb.clone()) };
        if let (Value::Object(ma), Value::Object(mb)) = (&va, &vb) {
            let ks: BTreeSet<&String> = ma.keys().chain(mb.keys()).collect();
            for q in ks {
                let (p1, p2) = (ma.get(q).unwrap_or(&Value::Null), mb.get(q).unwrap_or(&Value::Null));
                if !eq(&mut ctx, q, p1, p2) {
                    d.note(k, format!("{}.{}: {} / {}", k, q, short(p1), short(p2)));
                }
            }
        } else if !eq(&mut ctx, k, &va, &vb) {
            d.note(k, format!("{}: {} / {}", k, short(&va), short(&vb)));
        }
    }
    d
}

fn sorted(v: &Value) -> Value {
    let mut l: Vec<String> =
        super::protos::list(Some(v)).iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
    l.sort();
    Value::Array(l.into_iter().map(Value::String).collect())
}
