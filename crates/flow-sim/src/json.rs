//! JSON objects in a fixed key order.
//!
//! The workspace's serde_json keeps objects in insertion order (`preserve_order`, wanted by fo-core). The flow model
//! was written against serde_json's default, objects sorted by key, and the order in which it meets keys decides
//! which signal gets which number, the order of entries in its hash maps and the order in which its Lua programs see
//! table entries: so a model is put in sorted key order once when it is read ([canonical]), objects built later
//! are walked in sorted order ([sorted]), and reports are written sorted, as before the move.

use serde_json::{Map, Value};

/// [v] with every object's keys in sorted order, all the way down.
pub fn canonical(v: Value) -> Value {
    match v {
        Value::Object(o) => {
            let mut kv: Vec<(String, Value)> = o.into_iter().collect();
            kv.sort_by(|a, b| a.0.cmp(&b.0));
            let mut m = Map::new();
            for (k, x) in kv {
                m.insert(k, canonical(x));
            }
            Value::Object(m)
        }
        Value::Array(a) => Value::Array(a.into_iter().map(canonical).collect()),
        x => x,
    }
}

/// An object's entries in sorted key order.
pub fn sorted(o: &Map<String, Value>) -> Vec<(&String, &Value)> {
    let mut kv: Vec<(&String, &Value)> = o.iter().collect();
    kv.sort_by(|a, b| a.0.cmp(b.0));
    kv
}

/// Reads a JSON file, gzipped when its name ends in .gz, in sorted key order.
pub fn read_file(path: &std::path::Path) -> anyhow::Result<Value> {
    use anyhow::Context;
    use std::io::Read;
    let mut text = String::new();
    let f = std::fs::File::open(path).with_context(|| format!("read {}", path.display()))?;
    if path.extension().map(|e| e == "gz").unwrap_or(false) {
        flate2::read::GzDecoder::new(f)
            .read_to_string(&mut text)
            .with_context(|| format!("gunzip {}", path.display()))?;
    } else {
        std::io::BufReader::new(f).read_to_string(&mut text)?;
    }
    let v: Value = serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    Ok(canonical(v))
}
