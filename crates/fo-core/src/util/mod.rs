//! Helpers shared by every module: Java's random number generators, lenient JSON readers, JSON output as the Kotlin
//! version wrote it, Java number formatting, Java's hash and priority queue orders and its `Math.hypot`.

pub mod de;
pub mod fmt;
pub mod jhash;
pub mod jmath;
pub mod jqueue;
pub mod json;
pub mod jsoncmp;
pub mod random;

/// A list as Kotlin prints one in messages: "[a, b, c]".
pub fn kotlin_list<I, T>(items: I) -> String
where
    I: IntoIterator<Item = T>,
    T: std::fmt::Display,
{
    format!("[{}]", items.into_iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", "))
}

/// Java's `Math.max` (Kotlin's `max` and `maxOf` for doubles): NaN wins, and 0.0 is larger than -0.0.
pub fn jmax(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && a.is_sign_negative() {
        return b;
    }
    if a >= b {
        a
    } else {
        b
    }
}

/// Java's `Math.min` (Kotlin's `min` and `minOf` for doubles): NaN wins, and -0.0 is smaller than 0.0.
pub fn jmin(a: f64, b: f64) -> f64 {
    if a.is_nan() {
        return a;
    }
    if a == 0.0 && b == 0.0 && b.is_sign_negative() {
        return b;
    }
    if a <= b {
        a
    } else {
        b
    }
}

/// Kotlin's `sum()` and `sumOf` over doubles: from 0.0, in order (Rust's `Sum` starts from -0.0).
pub fn ksum<I: IntoIterator<Item = f64>>(xs: I) -> f64 {
    xs.into_iter().fold(0.0, |a, b| a + b)
}
