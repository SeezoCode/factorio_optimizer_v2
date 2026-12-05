//! Number formatting as the Kotlin version printed numbers, so names and reports come out the same.

/// Java's `Double.toString` (JDK 19 and later: the shortest decimal that reads back as the same double): plain
/// notation with at least one digit after the point for 10^-3 <= |d| < 10^7 ("1.0", "0.001", "1234567.5"), else
/// computerised scientific notation ("1.0E7", "1.234E-5"); "NaN", "Infinity", "-Infinity", "0.0", "-0.0".
pub fn java_double(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 {
            "Infinity".into()
        } else {
            "-Infinity".into()
        };
    }
    if d == 0.0 {
        return if d.is_sign_negative() {
            "-0.0".into()
        } else {
            "0.0".into()
        };
    }
    // Rust's `{:e}` gives the shortest round-trip digits: "1.2345e7", "5e-4", "-1e0".
    let e = format!("{:e}", d);
    let (mant, exp) = e.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent");
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if neg { "-" } else { "" };
    let a = d.abs();
    if (1e-3..1e7).contains(&a) {
        // Plain: the point after exp + 1 digits.
        let point = exp + 1;
        let s = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if (point as usize) >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        format!("{}{}", sign, s)
    } else {
        let frac = if digits.len() > 1 { &digits[1..] } else { "0" };
        format!("{}{}.{}E{}", sign, &digits[..1], frac, exp)
    }
}

/// Kotlin's `"%.Nf".format(x)` (Java's Formatter: HALF_UP rounding of the exact decimal value of the double).
pub fn fixed(x: f64, decimals: usize) -> String {
    if !x.is_finite() {
        return java_double(x);
    }
    // Java rounds the double's exact binary value half up; Rust's `{:.N}` rounds it half to even on the exact value.
    // Exact ties (a double exactly halfway at N decimals) are the only place they differ.
    let s = format!("{:.*}", decimals, x);
    let exact = format!("{:.*}", decimals + 30, x);
    let (int_part, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let tail = &frac[decimals.min(frac.len())..];
    if tail.starts_with('5') && tail[1..].chars().all(|c| c == '0') {
        // A tie: round away from zero.
        let keep = format!("{}.{}", int_part, &frac[..decimals.min(frac.len())]);
        let up = 10f64.powi(-(decimals as i32)) * if x < 0.0 { -1.0 } else { 1.0 };
        let v: f64 = keep.parse::<f64>().unwrap_or(x) + up;
        return format!("{:.*}", decimals, v);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn java_double_strings() {
        for (d, s) in [
            (1.0, "1.0"),
            (0.5, "0.5"),
            (500.0, "500.0"),
            (12.5, "12.5"),
            (0.001, "0.001"),
            (0.0001, "1.0E-4"),
            (1e7, "1.0E7"),
            (9999999.0, "9999999.0"),
            (1234567.5, "1234567.5"),
            (12345678.9, "1.23456789E7"),
            (-2.5e-5, "-2.5E-5"),
            (0.1 + 0.2, "0.30000000000000004"),
            (100.0, "100.0"),
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1e21, "1.0E21"),
        ] {
            assert_eq!(java_double(d), s, "{}", d);
        }
    }

    #[test]
    fn fixed_rounds_half_up() {
        assert_eq!(fixed(0.125, 2), "0.13");
        assert_eq!(fixed(2.5, 0), "3");
        assert_eq!(fixed(-2.5, 0), "-3");
        assert_eq!(fixed(1.005, 2), "1.00"); // 1.005 is just below in binary
        assert_eq!(fixed(97.5, 1), "97.5");
        assert_eq!(fixed(1.0 / 3.0, 3), "0.333");
    }
}
