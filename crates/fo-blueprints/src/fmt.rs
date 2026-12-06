//! Python's number formats that the reports of analyze.py and benchmark.py use (`{:g}`, `{:.3g}`, `{:.1f}`,
//! `str(round(x, n))`), so the text reads as it did. Built on fo-check's ports of Python's formats.

pub use fo_check::py::{fixed, fmt_g as g, repr_f64, round_py};

/// format(v, '.Pg'): P significant digits, trailing zeros dropped, exponent form below 1e-4 and from 10^P.
pub fn g_prec(v: f64, p: usize) -> String {
    let p = p.max(1);
    if !v.is_finite() {
        return g(v);
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let s = format!("{v:.*e}", p - 1);
    let (mant, exp) = s.split_once('e').expect("exponent");
    let exp: i32 = exp.parse().expect("exponent");
    if exp >= -4 && exp < p as i32 {
        strip_zeros(&fixed(v, (p as i32 - 1 - exp).max(0) as usize))
    } else {
        format!("{}e{}{:02}", strip_zeros(mant), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// str(round(v, nd)): Python's repr of the rounded float ("255.0", "0.333").
pub fn round_str(v: f64, nd: usize) -> String {
    repr_f64(round_py(v, nd))
}

/// format(v, 'g') of round(v, nd): a rate as the reports print it.
pub fn rate(v: f64, nd: usize) -> String {
    g(round_py(v, nd))
}

fn strip_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_string();
    }
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_formats() {
        assert_eq!(g_prec(1.5, 3), "1.5");
        assert_eq!(g_prec(23.6111, 3), "23.6");
        assert_eq!(g_prec(1234.0, 3), "1.23e+03");
        assert_eq!(g_prec(0.000123456, 3), "0.000123");
        assert_eq!(g_prec(0.0000123456, 3), "1.23e-05");
        assert_eq!(g_prec(100.0, 3), "100");
        assert_eq!(g_prec(0.0, 3), "0");
        assert_eq!(g(1.5), "1.5");
        assert_eq!(rate(1.0 / 3.0, 4), "0.3333");
        assert_eq!(round_str(255.0, 2), "255.0");
        assert_eq!(round_str(7.0 / 3.0, 3), "2.333");
    }
}
