//! Comparing JSON values for the parity tests against the Kotlin version's outputs: objects as maps (key order does
//! not matter), arrays in order, numbers by value (an integer and a float of the same value are equal; within a
//! relative tolerance when one is given), and `null` equal to a missing key.

use serde_json::Value;

/// Differences between [a] (expected) and [b] (actual), at most [max] of them, each "path: expected vs actual".
pub fn diff(a: &Value, b: &Value, tol: f64, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    walk(a, b, "$", tol, max, &mut out);
    out
}

fn short(v: &Value) -> String {
    let s = v.to_string();
    if s.len() > 160 {
        format!("{}…", &s[..160])
    } else {
        s
    }
}

fn walk(a: &Value, b: &Value, path: &str, tol: f64, max: usize, out: &mut Vec<String>) {
    if out.len() >= max {
        return;
    }
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (
                x.as_f64().unwrap_or(f64::NAN),
                y.as_f64().unwrap_or(f64::NAN),
            );
            let same = x == y
                || (x.is_nan() && y.is_nan())
                || (tol > 0.0 && (x - y).abs() <= tol * x.abs().max(y.abs()).max(1e-12));
            if !same {
                out.push(format!("{}: {} vs {}", path, x, y));
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            for (k, va) in x {
                let vb = y.get(k).unwrap_or(&Value::Null);
                walk(va, vb, &format!("{}.{}", path, k), tol, max, out);
            }
            for (k, vb) in y {
                if !x.contains_key(k) && !vb.is_null() {
                    if out.len() >= max {
                        return;
                    }
                    out.push(format!("{}.{}: (missing) vs {}", path, k, short(vb)));
                }
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(format!(
                    "{}: {} items vs {} ({} vs {})",
                    path,
                    x.len(),
                    y.len(),
                    short(a),
                    short(b)
                ));
                return;
            }
            for (i, (va, vb)) in x.iter().zip(y).enumerate() {
                walk(va, vb, &format!("{}[{}]", path, i), tol, max, out);
            }
        }
        _ => {
            if a != b {
                out.push(format!("{}: {} vs {}", path, short(a), short(b)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compares_by_value() {
        assert!(diff(
            &json!({"a": 1, "b": [1.0, 2]}),
            &json!({"b": [1, 2.0], "a": 1.0}),
            0.0,
            10
        )
        .is_empty());
        assert!(diff(&json!({"a": null}), &json!({}), 0.0, 10).is_empty());
        assert_eq!(diff(&json!({"a": 1}), &json!({"a": 2}), 0.0, 10).len(), 1);
        assert!(diff(&json!(1.0), &json!(1.0 + 1e-12), 1e-9, 10).is_empty());
    }
}
