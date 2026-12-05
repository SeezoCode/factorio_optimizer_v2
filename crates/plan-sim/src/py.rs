//! The pieces of Python the tools were written against, kept so that their options, numbers and files read as they
//! did: `random.Random` (MT19937, seeded as Python seeds it, a good seeded generator in its own right), `sum()` with
//! compensation, `max`/`min` of two, `%`-formatting and `repr` of floats, `json.dump`, Counter-style tallies, and
//! key=value options.

use anyhow::{bail, Result};
use std::fmt::Write as _;

// ---------------------------------------------------------------------------------------------------------------------
// random.Random

const N: usize = 624;
const M: usize = 397;
const MATRIX_A: u32 = 0x9908_b0df;
const UPPER_MASK: u32 = 0x8000_0000;
const LOWER_MASK: u32 = 0x7fff_ffff;

/// Python's `random.Random` seeded with an int: the Mersenne Twister of _randommodule.c, seeded by `init_by_array`
/// from the 32-bit words of the seed's absolute value, and the methods of random.py on top of it.
#[derive(Clone)]
pub struct PyRandom {
    mt: [u32; N],
    index: usize,
}

impl PyRandom {
    /// `random.Random(seed)` for an int seed (its absolute value is used, as Python does).
    pub fn new(seed: i128) -> Self {
        let mut n = seed.unsigned_abs();
        let mut key = Vec::new();
        while n > 0 {
            key.push(n as u32);
            n >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        let mut r = PyRandom { mt: [0; N], index: N + 1 };
        r.init_by_array(&key);
        r
    }

    fn init_genrand(&mut self, s: u32) {
        self.mt[0] = s;
        for i in 1..N {
            self.mt[i] = 1_812_433_253u32.wrapping_mul(self.mt[i - 1] ^ (self.mt[i - 1] >> 30)).wrapping_add(i as u32);
        }
        self.index = N;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19_650_218);
        let mt = &mut self.mt;
        let (mut i, mut j) = (1usize, 0usize);
        let mut k = N.max(key.len());
        while k > 0 {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1_664_525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
            k -= 1;
        }
        k = N - 1;
        while k > 0 {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1_566_083_941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                mt[0] = mt[N - 1];
                i = 1;
            }
            k -= 1;
        }
        mt[0] = 0x8000_0000;
    }

    /// The generator's next 32 bits.
    pub fn genrand_u32(&mut self) -> u32 {
        let mag01 = |y: u32| if y & 1 == 1 { MATRIX_A } else { 0 };
        if self.index >= N {
            let mt = &mut self.mt;
            let mut kk = 0;
            while kk < N - M {
                let y = (mt[kk] & UPPER_MASK) | (mt[kk + 1] & LOWER_MASK);
                mt[kk] = mt[kk + M] ^ (y >> 1) ^ mag01(y);
                kk += 1;
            }
            while kk < N - 1 {
                let y = (mt[kk] & UPPER_MASK) | (mt[kk + 1] & LOWER_MASK);
                mt[kk] = mt[kk + M - N] ^ (y >> 1) ^ mag01(y);
                kk += 1;
            }
            let y = (mt[N - 1] & UPPER_MASK) | (mt[0] & LOWER_MASK);
            mt[N - 1] = mt[M - 1] ^ (y >> 1) ^ mag01(y);
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// `random()`: 53 bits from two draws.
    pub fn random(&mut self) -> f64 {
        let a = self.genrand_u32() >> 5;
        let b = self.genrand_u32() >> 6;
        (a as f64 * 67_108_864.0 + b as f64) * (1.0 / 9_007_199_254_740_992.0)
    }

    /// `getrandbits(k)` for k up to 64: 32-bit words from the least significant up, the last one cut to what is left.
    pub fn getrandbits(&mut self, k: u32) -> u64 {
        assert!(k <= 64, "getrandbits over 64 bits is not needed here");
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return (self.genrand_u32() >> (32 - k)) as u64;
        }
        let mut left = k;
        let mut out = 0u64;
        let mut shift = 0;
        while left > 0 {
            let mut r = self.genrand_u32();
            if left < 32 {
                r >>= 32 - left;
            }
            out |= (r as u64) << shift;
            shift += 32;
            left = left.saturating_sub(32);
        }
        out
    }

    /// `_randbelow(n)` (with getrandbits): draws of n.bit_length() bits until one is below n. n > 0.
    pub fn randbelow(&mut self, n: u64) -> u64 {
        let k = 64 - n.leading_zeros();
        let mut r = self.getrandbits(k);
        while r >= n {
            r = self.getrandbits(k);
        }
        r
    }

    /// `uniform(a, b)`: a + (b - a) * random().
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }

    /// `shuffle(x)`: from the last element down, each swapped with one at or before it.
    pub fn shuffle<T>(&mut self, x: &mut [T]) {
        for i in (1..x.len()).rev() {
            let j = self.randbelow(i as u64 + 1) as usize;
            x.swap(i, j);
        }
    }

    /// `sample(population, k)`: a list pool for small populations, else draws of indices kept unique by a set.
    pub fn sample<T: Clone>(&mut self, population: &[T], k: usize) -> Result<Vec<T>> {
        let n = population.len();
        if k > n {
            bail!("Sample larger than population or is negative");
        }
        let mut result = Vec::with_capacity(k);
        let mut setsize = 21usize;
        if k > 5 {
            // 4 ** ceil(log(k * 3, 4)): math.log of an int is log(float(x)) / log(base)
            let e = (((k * 3) as f64).ln() / 4f64.ln()).ceil() as u32;
            setsize += 4usize.pow(e);
        }
        if n <= setsize {
            let mut pool: Vec<T> = population.to_vec();
            for i in 0..k {
                let j = self.randbelow((n - i) as u64) as usize;
                result.push(pool[j].clone());
                pool[j] = pool[n - i - 1].clone();
            }
        } else {
            let mut selected = std::collections::HashSet::new();
            for _ in 0..k {
                let mut j = self.randbelow(n as u64) as usize;
                while selected.contains(&j) {
                    j = self.randbelow(n as u64) as usize;
                }
                selected.insert(j);
                result.push(population[j].clone());
            }
        }
        Ok(result)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Numbers

/// `sum()` of floats from the int 0: the first item is added to 0, the rest with Neumaier's compensation (CPython
/// 3.12+); the compensation is added at the end when it is finite and not zero.
pub fn fsum<I: IntoIterator<Item = f64>>(items: I) -> f64 {
    let mut it = items.into_iter();
    let Some(first) = it.next() else { return 0.0 };
    let mut f = 0.0 + first;
    let mut c = 0.0f64;
    for x in it {
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    f
}

/// A number as a JSON file has it: an int (no decimal point) or a float. LP files keep the difference when written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Num {
    I(i64),
    F(f64),
}

impl Num {
    pub fn f(self) -> f64 {
        match self {
            Num::I(i) => i as f64,
            Num::F(x) => x,
        }
    }
}

/// `max(a, b)`: b only if it is greater (the first of equals).
#[inline]
pub fn pmax(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

/// `min(a, b)`: b only if it is smaller (the first of equals).
#[inline]
pub fn pmin(a: f64, b: f64) -> f64 {
    if b < a {
        b
    } else {
        a
    }
}

/// `a / b` for floats. A zero divisor gives an infinity or NaN as IEEE 754 has it: Python stopped with
/// ZeroDivisionError there (a product or ingredient planned at rate zero), here such an entry never limits a machine.
#[inline]
pub fn div(a: f64, b: f64) -> f64 {
    a / b
}

/// `float(int(x))`: toward zero, and a zero is +0.0 (an int has no sign of zero).
#[inline]
pub fn int_float(x: f64) -> f64 {
    if !x.is_finite() {
        panic!("cannot convert float {} to integer", repr_f64(x));
    }
    let t = x.trunc();
    if t == 0.0 {
        0.0
    } else {
        t
    }
}

/// `int(x)` of a float, toward zero.
pub fn int_of(x: f64) -> Result<i64> {
    if !x.is_finite() {
        bail!("cannot convert float {} to integer", repr_f64(x));
    }
    Ok(x.trunc() as i64)
}

/// `float(s)`: surrounding white space and underscores between digits allowed, as Python takes them.
pub fn parse_float(s: &str) -> Result<f64> {
    let t = s.trim();
    let clean: String = if t.contains('_') { t.replace('_', "") } else { t.to_string() };
    let lower = clean.to_ascii_lowercase();
    let v = match lower.trim_start_matches(['+', '-']) {
        "inf" | "infinity" => Some(if lower.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY }),
        "nan" => Some(f64::NAN),
        _ => None,
    };
    if let Some(v) = v {
        return Ok(v);
    }
    match clean.parse::<f64>() {
        Ok(v) if !t.contains("__") && !t.starts_with('_') && !t.ends_with('_') => Ok(v),
        _ => bail!("could not convert string to float: {}", repr_str(s)),
    }
}

/// `int(s)` of a string.
pub fn parse_int(s: &str) -> Result<i128> {
    let t = s.trim();
    let clean: String = t.replace('_', "");
    match clean.parse::<i128>() {
        Ok(v) if !t.contains("__") && !t.starts_with('_') && !t.ends_with('_') => Ok(v),
        _ => bail!("invalid literal for int() with base 10: {}", repr_str(s)),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Formatting

/// `'%.{prec}f' % x`: the exact binary value rounded to prec places, ties to even.
pub fn ff(x: f64, prec: usize) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{:.*}", prec, x)
}

/// `'%{width}.{prec}f' % x`: right-aligned in width.
pub fn ffw(x: f64, width: usize, prec: usize) -> String {
    format!("{:>width$}", ff(x, prec), width = width)
}

/// `'%d' % x` of a float: toward zero (and "nan" or "inf" where Python stopped).
pub fn fd(x: f64) -> String {
    if !x.is_finite() {
        return repr_f64(x);
    }
    format!("{}", x.trunc() as i64)
}

/// `repr(x)` of a float: the shortest digits that read back the same, fixed from 1e-4 to below 1e16, else
/// d.ddde+XX.
pub fn repr_f64(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let s = format!("{:e}", x);
    let (mant, exp) = s.split_once('e').expect("exponent form");
    let neg = mant.starts_with('-');
    let digits: String = mant.trim_start_matches('-').chars().filter(|c| *c != '.').collect();
    let exp: i32 = exp.parse().expect("exponent");
    let decpt = exp + 1;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    let nd = digits.len() as i32;
    if decpt > -4 && decpt <= 16 {
        if decpt <= 0 {
            out.push_str("0.");
            for _ in 0..(-decpt) {
                out.push('0');
            }
            out.push_str(&digits);
        } else if decpt >= nd {
            out.push_str(&digits);
            for _ in 0..(decpt - nd) {
                out.push('0');
            }
            out.push_str(".0");
        } else {
            out.push_str(&digits[..decpt as usize]);
            out.push('.');
            out.push_str(&digits[decpt as usize..]);
        }
    } else {
        out.push_str(&digits[..1]);
        if nd > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        let e = decpt - 1;
        let _ = write!(out, "e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    out
}

/// `repr(s)` of a str: single quotes unless the text has one and no double quote; backslash escapes for the quote,
/// backslashes and control characters.
pub fn repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for ch in s.chars() {
        match ch {
            c if c == quote || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || (0x7f..0xa1).contains(&(c as u32)) || c as u32 == 0xad => {
                let _ = write!(out, "\\x{:02x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// json.dump

/// A value as `json.dump` writes it (default separators ", " and ": ", non-ASCII escaped).
#[derive(Clone, Debug)]
pub enum PyJson {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<PyJson>),
    Dict(Vec<(String, PyJson)>),
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    let _ = write!(out, "\\u{:04x}", u);
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

impl PyJson {
    pub fn dump(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }
    fn write(&self, out: &mut String) {
        match self {
            PyJson::Null => out.push_str("null"),
            PyJson::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            PyJson::Int(i) => {
                let _ = write!(out, "{i}");
            }
            PyJson::Float(x) => {
                if x.is_nan() {
                    out.push_str("NaN");
                } else if x.is_infinite() {
                    out.push_str(if *x > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    out.push_str(&repr_f64(*x));
                }
            }
            PyJson::Str(s) => json_str(out, s),
            PyJson::List(v) => {
                out.push('[');
                for (k, e) in v.iter().enumerate() {
                    if k > 0 {
                        out.push_str(", ");
                    }
                    e.write(out);
                }
                out.push(']');
            }
            PyJson::Dict(v) => {
                out.push('{');
                for (k, (key, e)) in v.iter().enumerate() {
                    if k > 0 {
                        out.push_str(", ");
                    }
                    json_str(out, key);
                    out.push_str(": ");
                    e.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// A Counter or defaultdict(float) of names: totals in the order the names first came.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    pub keys: Vec<String>,
    pub vals: Vec<f64>,
    ix: std::collections::HashMap<String, usize>,
}

impl Tally {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, k: &str, v: f64) {
        match self.ix.get(k) {
            Some(&i) => self.vals[i] += v,
            None => {
                self.ix.insert(k.to_string(), self.keys.len());
                self.keys.push(k.to_string());
                self.vals.push(0.0 + v);
            }
        }
    }

    pub fn get(&self, k: &str) -> f64 {
        self.ix.get(k).map_or(0.0, |&i| self.vals[i])
    }

    pub fn contains(&self, k: &str) -> bool {
        self.ix.contains_key(k)
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, f64)> {
        self.keys.iter().map(String::as_str).zip(self.vals.iter().copied())
    }

    /// Counter.most_common(): highest first, ties in the order the names came.
    pub fn most_common(&self) -> Vec<(&str, f64)> {
        let mut v: Vec<(&str, f64)> = self.iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    /// `{'a': 1, 'b': 2}` as Python prints a dict of counts.
    pub fn repr_counts(&self) -> String {
        let parts: Vec<String> = self.iter().map(|(k, v)| format!("{}: {}", repr_str(k), fd(v))).collect();
        format!("{{{}}}", parts.join(", "))
    }
}

/// Options as the scripts read them: `dict(DEF)` updated from key=value arguments, in DEF's order.
pub struct Opts {
    pub vals: Vec<(String, String)>,
    defaults: Vec<(String, String)>,
}

impl Opts {
    pub fn parse(defaults: &[(&str, &str)], args: &[String]) -> Result<Self> {
        let defaults: Vec<(String, String)> = defaults.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut vals = defaults.clone();
        for a in args {
            let parts: Vec<&str> = a.split('=').collect();
            if parts.len() != 2 {
                bail!("{}: an option is key=value", repr_str(a));
            }
            match vals.iter_mut().find(|(k, _)| k == parts[0]) {
                Some(e) => e.1 = parts[1].to_string(),
                None => bail!(
                    "unknown option {} (known: {})",
                    repr_str(parts[0]),
                    defaults.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ")
                ),
            }
        }
        Ok(Opts { vals, defaults })
    }

    pub fn get(&self, k: &str) -> &str {
        &self.vals.iter().find(|(key, _)| key == k).unwrap_or_else(|| panic!("no option {k}")).1
    }

    pub fn float(&self, k: &str) -> Result<f64> {
        parse_float(self.get(k))
    }

    pub fn int(&self, k: &str) -> Result<i128> {
        parse_int(self.get(k))
    }

    /// The options that differ from their defaults (as text), in order, but those named.
    pub fn changed<'a>(&'a self, except: &'a [&str]) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.vals
            .iter()
            .zip(&self.defaults)
            .filter(move |((k, v), (_, d))| v != d && !except.contains(&k.as_str()))
            .map(|((k, v), _)| (k.as_str(), v.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // reference values from Python 3.13's random module
    #[test]
    fn random_streams() {
        let mut r = PyRandom::new(1);
        assert_eq!([r.random(), r.random(), r.random()], [0.13436424411240122, 0.8474337369372327, 0.763774618976614]);
        let mut r = PyRandom::new(42);
        assert_eq!(r.random(), 0.6394267984578837);
        assert_eq!(r.getrandbits(64), 13679192365072849617);
        assert_eq!(r.randbelow(1_000_000_000_000), 267469214295);
        let mut r = PyRandom::new(7);
        let mut l: Vec<i32> = (0..10).collect();
        r.shuffle(&mut l);
        assert_eq!(l, [8, 3, 1, 4, 7, 0, 9, 6, 2, 5]);
        let pop: Vec<i32> = (0..100).collect();
        assert_eq!(r.sample(&pop, 5).unwrap(), [64, 27, 4, 11, 55]);
        assert_eq!(r.uniform(-0.5, 0.5), -0.08182784862924053);
        assert_eq!(PyRandom::new((1 << 40) + 3).random(), 0.21978710637116716);
        assert!(r.sample(&pop, 101).is_err());
    }

    #[test]
    fn numbers_and_text() {
        assert_eq!(fsum([0.1; 10]), 1.0);
        assert_eq!(fsum([1e16, 1.0, -1e16]), 1.0);
        assert_eq!(fsum([]), 0.0);
        assert_eq!([ff(0.5, 0), ff(1.5, 0), ff(2.5, 0), ff(0.25, 1)], ["0", "2", "2", "0.2"]);
        assert_eq!(ffw(7.0, 4, 0), "   7");
        assert_eq!(
            [repr_f64(0.1), repr_f64(1e16), repr_f64(1.5e-5), repr_f64(123456789.0)],
            ["0.1", "1e+16", "1.5e-05", "123456789.0"]
        );
        assert_eq!(fd(-2.7), "-2");
        assert_eq!(div(1.0, 0.0), f64::INFINITY);
        let j = PyJson::Dict(vec![
            ("a".into(), PyJson::List(vec![PyJson::Int(1), PyJson::Float(1.0), PyJson::Null])),
            ("é".into(), PyJson::Bool(true)),
        ]);
        // (a name out of ASCII is escaped, as json.dump does by default)
        assert_eq!(j.dump(), format!("{{\"a\": [1, 1.0, null], \"{}u00e9\": true}}", '\\'));
        let mut t = Tally::new();
        t.add("b", 1.0);
        t.add("a", 2.0);
        t.add("b", 2.0);
        assert_eq!(t.most_common(), [("b", 3.0), ("a", 2.0)]);
        assert_eq!(t.repr_counts(), "{'b': 3, 'a': 2}");
    }

    #[test]
    fn options() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = Opts::parse(&[("a", "1"), ("b", "x")], &args(&["b=y"])).unwrap();
        assert_eq!((o.float("a").unwrap(), o.get("b")), (1.0, "y"));
        assert_eq!(o.changed(&[]).collect::<Vec<_>>(), [("b", "y")]);
        assert!(Opts::parse(&[("a", "1")], &args(&["c=2"])).is_err());
        assert!(Opts::parse(&[("a", "1")], &args(&["a"])).is_err());
    }
}
