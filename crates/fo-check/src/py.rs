//! Port of the parts of Python itself that verify.py's and tag.py's output depends on (no file of the repository):
//! float repr, the format specs they use (`.Nf`, `g`, widths), str() and repr() of JSON values, sum() (with Neumaier's
//! compensation, as Python 3.12 and later add floats), round(x, n), max() and min() of two, and json.dumps.
//!
//! The values are JSON values (serde_json, which keeps Python's int and float apart: "1" is an int, "1.0" a float).

use serde_json::{Map, Value};
use std::fmt::Write;

/// a - b, an int when both are.
impl std::ops::Sub for PyNum {
    type Output = PyNum;

    fn sub(self, b: PyNum) -> PyNum {
        match (self, b) {
            (PyNum::Int(x), PyNum::Int(y)) => PyNum::Int(x - y),
            _ => PyNum::Float(self.f() - b.f()),
        }
    }
}

/// A Python number: an int or a float (what a JSON number is once Python has read it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PyNum {
    Int(i64),
    Float(f64),
}

impl PyNum {
    pub fn of(v: &Value) -> PyNum {
        match v {
            Value::Number(n) => match n.as_i64() {
                Some(i) if !n.is_f64() => PyNum::Int(i),
                _ => PyNum::Float(n.as_f64().unwrap_or(f64::NAN)),
            },
            Value::Bool(b) => PyNum::Int(*b as i64),
            _ => PyNum::Float(f64::NAN),
        }
    }

    pub fn f(self) -> f64 {
        match self {
            PyNum::Int(i) => i as f64,
            PyNum::Float(x) => x,
        }
    }

    pub fn is_zero(self) -> bool {
        self.f() == 0.0
    }

    /// str() of the number.
    pub fn str(self) -> String {
        match self {
            PyNum::Int(i) => i.to_string(),
            PyNum::Float(x) => repr_f64(x),
        }
    }

    pub fn to_value(self) -> Value {
        match self {
            PyNum::Int(i) => Value::from(i),
            PyNum::Float(x) => float_value(x),
        }
    }
}

/// A float as a JSON value (NaN and infinities, which JSON has no numbers for, as null).
pub fn float_value(x: f64) -> Value {
    serde_json::Number::from_f64(x).map_or(Value::Null, Value::Number)
}

/// Python's sum() of numbers: ints added as ints until the first float; from there floats with Neumaier's
/// compensation (Python 3.12 and later) and ints added plainly.
pub fn py_sum<I: IntoIterator<Item = PyNum>>(items: I) -> PyNum {
    let mut it = items.into_iter();
    let mut i_result: i64 = 0;
    let (mut f, mut c);
    loop {
        match it.next() {
            None => return PyNum::Int(i_result),
            Some(PyNum::Int(x)) => i_result += x,
            Some(PyNum::Float(x)) => {
                f = i_result as f64 + x;
                c = 0.0;
                break;
            }
        }
    }
    for item in it {
        match item {
            PyNum::Float(x) => {
                let t = f + x;
                if f.abs() >= x.abs() {
                    c += (f - t) + x;
                } else {
                    c += (x - t) + f;
                }
                f = t;
            }
            PyNum::Int(x) => f += x as f64,
        }
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    PyNum::Float(f)
}

/// sum() of floats.
pub fn fsum<I: IntoIterator<Item = f64>>(items: I) -> f64 {
    py_sum(items.into_iter().map(PyNum::Float)).f()
}

/// Python's max(a, b): b only when it is greater.
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

/// Python's min(a, b): b only when it is less.
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a {
        b
    } else {
        a
    }
}

/// Python's truth of a JSON value: null, false, 0, "", [] and {} are false.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// The digits and exponent of the shortest decimal form of |v| (finite, not zero): v = 0.d1d2... x 10^decpt.
fn shortest(v: f64) -> (String, i32) {
    let s = format!("{:e}", v.abs());
    let (mant, exp) = s.split_once('e').expect("exponent");
    let digits: String = mant.chars().filter(|c| *c != '.').collect();
    (digits, exp.parse::<i32>().expect("exponent") + 1)
}

/// repr() of a float (also its str()): the shortest form that reads back, in fixed notation for 1e-4 <= |v| < 1e16.
pub fn repr_f64(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sign = if v.is_sign_negative() { "-" } else { "" };
    if v == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, decpt) = shortest(v);
    let n = digits.len() as i32;
    let body = if decpt <= -4 || decpt > 16 {
        let e = decpt - 1;
        let mut s = digits[..1].to_string();
        if n > 1 {
            s.push('.');
            s.push_str(&digits[1..]);
        }
        format!("{s}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs())
    } else if decpt <= 0 {
        format!("0.{}{digits}", "0".repeat((-decpt) as usize))
    } else if decpt >= n {
        format!("{digits}{}.0", "0".repeat((decpt - n) as usize))
    } else {
        format!("{}.{}", &digits[..decpt as usize], &digits[decpt as usize..])
    };
    format!("{sign}{body}")
}

/// format(v, '.Nf'): correctly rounded, ties to even (as Rust's own formatting).
pub fn fixed(v: f64, prec: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{v:.prec$}")
}

/// format(v, 'g'): six significant digits, trailing zeros dropped, exponent form below 1e-4 and from 1e6.
pub fn fmt_g(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let s = format!("{v:.5e}");
    let (mant, exp) = s.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent");
    if (-4..6).contains(&exp) {
        strip_zeros(&fixed(v, (5 - exp) as usize))
    } else {
        format!("{}e{}{:02}", strip_zeros(mant), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// "1.500" -> "1.5", "2.000" -> "2" (only when there is a decimal point).
fn strip_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// round(v, nd): the float nearest to v rounded to nd decimals (correctly rounded, ties to even).
pub fn round_py(v: f64, nd: usize) -> f64 {
    if !v.is_finite() || v == 0.0 {
        return v;
    }
    fixed(v, nd).parse().unwrap_or(v)
}

/// format(s, '>w'): right-aligned in w characters.
pub fn rjust(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(w - n))
    }
}

/// format(s, 'w') of a string: left-aligned in w characters.
pub fn ljust(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - n))
    }
}

/// repr() of a string: single quotes unless it holds a single quote and no double one.
pub fn repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// repr() of a JSON value as Python has it once read: dicts and lists with repr()s inside.
pub fn repr_value(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(_) => PyNum::of(v).str(),
        Value::String(s) => repr_str(s),
        Value::Array(a) => format!("[{}]", a.iter().map(repr_value).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => {
            let parts: Vec<String> = o.iter().map(|(k, v)| format!("{}: {}", repr_str(k), repr_value(v))).collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// str() of a JSON value (a string as itself, anything else as its repr()).
pub fn str_value(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        _ => repr_value(v),
    }
}

/// str() of an optional value (a missing one is None).
pub fn str_opt(v: Option<&Value>) -> String {
    v.map_or_else(|| "None".into(), str_value)
}

/// format(v, '>w') of a JSON number or string (str() right-aligned).
pub fn rjust_value(v: &Value, w: usize) -> String {
    rjust(&str_value(v), w)
}

/// A JSON string with json.dumps's escapes (ensure_ascii: everything outside ' '..'~' as \uXXXX).
fn dump_str(s: &str, out: &mut String) {
    dump_str_as(s, true, out)
}

/// A JSON string; with [ascii] (Python's ensure_ascii) every character beyond ASCII as \uXXXX, else as it is
/// (control characters are escaped either way).
fn dump_str_as(s: &str, ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            c if !ascii && c >= ' ' => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    let _ = write!(out, "\\u{:04x}", u);
                }
            }
        }
    }
    out.push('"');
}

fn dump_num(v: &Value, out: &mut String) {
    match PyNum::of(v) {
        PyNum::Int(i) => {
            let _ = write!(out, "{i}");
        }
        PyNum::Float(x) => {
            if x.is_nan() {
                out.push_str("NaN");
            } else if x.is_infinite() {
                out.push_str(if x > 0.0 { "Infinity" } else { "-Infinity" });
            } else {
                out.push_str(&repr_f64(x));
            }
        }
    }
    // (A u64 above i64's range does not occur in what the check sends or reads.)
}

fn dump_compact(v: &Value, item_sep: &str, key_sep: &str, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(_) => dump_num(v, out),
        Value::String(s) => dump_str(s, out),
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(item_sep);
                }
                dump_compact(x, item_sep, key_sep, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push_str(item_sep);
                }
                dump_str(k, out);
                out.push_str(key_sep);
                dump_compact(x, item_sep, key_sep, out);
            }
            out.push('}');
        }
    }
}

/// json.dumps(v): separators ", " and ": ".
pub fn dumps(v: &Value) -> String {
    let mut s = String::new();
    dump_compact(v, ", ", ": ", &mut s);
    s
}

/// json.dumps(v, separators=(",", ":")).
pub fn dumps_tight(v: &Value) -> String {
    let mut s = String::new();
    dump_compact(v, ",", ":", &mut s);
    s
}

fn dump_indented(v: &Value, indent: usize, level: usize, ascii: bool, out: &mut String) {
    match v {
        Value::Array(a) if !a.is_empty() => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\n');
                out.push_str(&" ".repeat(indent * (level + 1)));
                dump_indented(x, indent, level + 1, ascii, out);
            }
            out.push('\n');
            out.push_str(&" ".repeat(indent * level));
            out.push(']');
        }
        Value::Object(o) if !o.is_empty() => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push('\n');
                out.push_str(&" ".repeat(indent * (level + 1)));
                dump_str_as(k, ascii, out);
                out.push_str(": ");
                dump_indented(x, indent, level + 1, ascii, out);
            }
            out.push('\n');
            out.push_str(&" ".repeat(indent * level));
            out.push('}');
        }
        Value::String(s) => dump_str_as(s, ascii, out),
        _ => dump_compact(v, ", ", ": ", out),
    }
}

/// json.dump(v, f, indent=n): one entry a line, n spaces a level.
pub fn dumps_indent(v: &Value, indent: usize) -> String {
    let mut s = String::new();
    dump_indented(v, indent, 0, true, &mut s);
    s
}

/// json.dump(v, f, indent=n, ensure_ascii=False): as [dumps_indent], with characters beyond ASCII written as they are
/// (export.py wrote the game data so).
pub fn dumps_indent_unicode(v: &Value, indent: usize) -> String {
    let mut s = String::new();
    dump_indented(v, indent, 0, false, &mut s);
    s
}

/// A JSON object from (key, value) pairs.
pub fn obj<I: IntoIterator<Item = (String, Value)>>(pairs: I) -> Value {
    Value::Object(pairs.into_iter().collect::<Map<String, Value>>())
}

/// Python's `name.split("#")[0]`.
pub fn hash_base(name: &str) -> &str {
    name.split('#').next().unwrap_or("")
}

/// Python's `name.split("#")[0].split("@")[0]`: a recipe's or item's name without temperature, tag or quality.
pub fn base(name: &str) -> &str {
    hash_base(name).split('@').next().unwrap_or("")
}

/// Python's `f"{n:,}"` for a whole number: thousands separated by commas.
pub fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_as_python_writes_them() {
        for (v, s) in [
            (0.1, "0.1"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (7200.0, "7200.0"),
            (-0.0, "-0.0"),
            (1.5e-7, "1.5e-07"),
            (123.456, "123.456"),
            (1e22, "1e+22"),
            (4.6960220574936325e-05, "4.6960220574936325e-05"),
        ] {
            assert_eq!(repr_f64(v), s);
        }
        for (v, s) in
            [(0.0, "0"), (1.5, "1.5"), (1e6, "1e+06"), (123456.0, "123456"), (0.0001, "0.0001"), (1e-5, "1e-05")]
        {
            assert_eq!(fmt_g(v), s);
        }
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(9.999995), "10");
        assert_eq!(fixed(2.675, 2), "2.67");
        assert_eq!(fixed(0.125, 2), "0.12");
        assert_eq!(round_py(0.0009765625, 9), 0.000976562);
    }

    #[test]
    fn sums_as_python() {
        let f = |v: &[f64]| fsum(v.iter().copied());
        assert_eq!(f(&[0.1; 10]), 1.0);
        assert_eq!(f(&[0.1, 0.2, 0.3]), 0.6);
        assert_eq!(py_sum([PyNum::Float(0.0), PyNum::Float(1e16), PyNum::Int(1), PyNum::Int(1)]), PyNum::Float(1e16));
        assert_eq!(py_sum([PyNum::Int(1), PyNum::Float(1e16), PyNum::Float(1.0), PyNum::Float(1.0)]).f(), 1e16 + 2.0);
        assert_eq!(py_sum([PyNum::Int(3), PyNum::Int(2)]), PyNum::Int(5));
        assert_eq!(py_sum([]), PyNum::Int(0));
    }

    #[test]
    fn dumps_as_python() {
        let v: Value = serde_json::from_str(r#"{"a": [1, 2.0, 1e-05, "é\n"], "b": {}, "c": []}"#).unwrap();
        assert_eq!(dumps(&v), r#"{"a": [1, 2.0, 1e-05, "\u00e9\n"], "b": {}, "c": []}"#);
        assert_eq!(dumps_tight(&v), r#"{"a":[1,2.0,1e-05,"\u00e9\n"],"b":{},"c":[]}"#);
        assert_eq!(
            dumps_indent(&v, 1),
            "{\n \"a\": [\n  1,\n  2.0,\n  1e-05,\n  \"\\u00e9\\n\"\n ],\n \"b\": {},\n \"c\": []\n}"
        );
        assert_eq!(repr_value(&v), "{'a': [1, 2.0, 1e-05, 'é\\n'], 'b': {}, 'c': []}");
    }
}
