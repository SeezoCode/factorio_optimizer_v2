//! Number formatting as the Kotlin version printed numbers, so names and reports come out the same.

/// Java's `Double.toString` (JDK 19 and later: the shortest decimal that reads back as the same double): plain
/// notation with at least one digit after the point for 10^-3 <= |d| < 10^7 ("1.0", "0.001", "1234567.5"), else
/// computerised scientific notation ("1.0E7", "1.234E-5"); "NaN", "Infinity", "-Infinity", "0.0", "-0.0".
pub fn java_double(d: f64) -> String {
    if d.is_nan() {
        return "NaN".into();
    }
    if d.is_infinite() {
        return if d > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if d == 0.0 {
        return if d.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    // Rust's `{:e}` gives the shortest round-trip digits: "1.2345e7", "5e-4", "-1e0".
    java_style(&format!("{:e}", d), d.abs())
}

/// Java's `Float.toString` (JDK 19 and later): as [java_double], with the shortest digits that read back as the same
/// float.
pub fn java_float(f: f32) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    if f == 0.0 {
        return if f.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    java_style(&format!("{:e}", f), f.abs() as f64)
}

/// A finite non-zero number from its shortest digits in Rust's `{:e}` form ([e]) and its magnitude ([a]), as Java
/// prints it.
fn java_style(e: &str, a: f64) -> String {
    let (mant, exp) = e.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent");
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if neg { "-" } else { "" };
    if (1e-3..1e7).contains(&a) {
        // Plain: the point after exp + 1 digits.
        let point = exp + 1;
        let s = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if (point as usize) >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
        };
        format!("{}{}", sign, s)
    } else {
        let frac = if digits.len() > 1 { &digits[1..] } else { "0" };
        format!("{}{}.{}E{}", sign, &digits[..1], frac, exp)
    }
}

/// Kotlin's `"%.Nf".format(x)`. Java's Formatter rounds the double's shortest decimal form (the digits
/// `Double.toString` prints) half up, not its exact binary value: 3.815 (just below in binary) gives "3.82", 1.005
/// gives "1.01", as a person reading the number would expect.
pub fn fixed(x: f64, decimals: usize) -> String {
    if !x.is_finite() {
        return java_double(x);
    }
    // Shortest round-trip digits: x = 0.d1 d2 ... * 10^point.
    let e = format!("{:e}", x.abs());
    let (mant, exp) = e.split_once('e').expect("exponent");
    let mut ds: Vec<u8> = mant.bytes().filter(u8::is_ascii_digit).map(|c| c - b'0').collect();
    let mut point = exp.parse::<i64>().expect("exponent") + 1;
    if point < 1 {
        // At least one digit before the point.
        let pad = (1 - point) as usize;
        ds.splice(0..0, std::iter::repeat_n(0, pad));
        point = 1;
    }
    let mut point = point as usize;
    let keep = point + decimals;
    if ds.len() < keep + 1 {
        ds.resize(keep + 1, 0);
    }
    let up = ds[keep] >= 5;
    ds.truncate(keep);
    if up {
        let mut k = keep;
        loop {
            if k == 0 {
                ds.insert(0, 1);
                point += 1;
                break;
            }
            k -= 1;
            if ds[k] == 9 {
                ds[k] = 0;
            } else {
                ds[k] += 1;
                break;
            }
        }
    }
    let int_digits: String = ds[..point].iter().map(|d| (b'0' + d) as char).collect();
    let int_digits = int_digits.trim_start_matches('0');
    let mut s = String::new();
    if x.is_sign_negative() {
        s.push('-');
    }
    s.push_str(if int_digits.is_empty() { "0" } else { int_digits });
    if decimals > 0 {
        s.push('.');
        s.extend(ds[point..].iter().map(|d| (b'0' + d) as char));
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
    fn java_float_strings() {
        for (f, s) in [(1.0f32, "1.0"), (0.1, "0.1"), (1.5e-4, "1.5E-4"), (2.4e7, "2.4E7"), (0.3, "0.3"), (12.25, "12.25")] {
            assert_eq!(java_float(f), s, "{}", f);
        }
        assert_eq!(java_float(0.1f32 + 0.2f32), "0.3");
        assert_eq!(java_float(1.0f32 / 3.0), "0.33333334");
    }

    #[test]
    fn fixed_rounds_half_up() {
        assert_eq!(fixed(0.125, 2), "0.13");
        assert_eq!(fixed(2.5, 0), "3");
        assert_eq!(fixed(-2.5, 0), "-3");
        assert_eq!(fixed(1.005, 2), "1.01"); // just below in binary, but Java rounds the shortest digits
        assert_eq!(fixed(3.815, 2), "3.82");
        assert_eq!(fixed(3.8149999999999995, 2), "3.81");
        assert_eq!(fixed(2.675, 1), "2.7");
        assert_eq!(fixed(1e-5, 2), "0.00");
        assert_eq!(fixed(0.045, 2), "0.05");
        assert_eq!(fixed(12.345, 1), "12.3");
        assert_eq!(fixed(9.996, 2), "10.00");
        assert_eq!(fixed(-0.001, 2), "-0.00");
        assert_eq!(fixed(123456789.0, 2), "123456789.00");
        assert_eq!(fixed(1.5e20, 0), "150000000000000000000");
        assert_eq!(fixed(97.5, 1), "97.5");
        assert_eq!(fixed(1.0 / 3.0, 3), "0.333");
    }
}
