//! Java's `Math` functions whose results may differ in the last bit from the C library's: Kotlin's `hypot` is
//! `Math.hypot`, which is `StrictMath.hypot`, fdlibm's algorithm (OpenJDK `FdLibm.Hypot`, a Java port of
//! e_hypot.c). glibc's `hypot` is another algorithm; both are within one ulp of the true value, not always the same.
//! Pole placement compares such distances (ties, wire reach), so this port computes them as Java does.

/// The high 32 bits of [x], as fdlibm's `__HI`.
fn hi(x: f64) -> i32 {
    (x.to_bits() >> 32) as u32 as i32
}

/// [x] with its high 32 bits replaced by [high] (fdlibm's `__HI(x, high)`).
fn with_hi(x: f64, high: i32) -> f64 {
    f64::from_bits((x.to_bits() & 0xffff_ffff) | ((high as u32 as u64) << 32))
}

/// 2^[k] for a normal result (`Math.powerOfTwoD`).
fn power_of_two(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

const TWO_MINUS_600: f64 = 2.409919865102884e-181; // 0x1.0p-600
const TWO_PLUS_600: f64 = 4.149515568880993e180; // 0x1.0p+600

/// `Math.hypot(x, y)`: sqrt(x² + y²) without undue overflow or underflow, bit for bit as Java computes it.
pub fn hypot(x: f64, y: f64) -> f64 {
    let mut a = x.abs();
    let mut b = y.abs();
    if !a.is_finite() || !b.is_finite() {
        if a == f64::INFINITY || b == f64::INFINITY {
            return f64::INFINITY;
        }
        return a + b; // NaN
    }
    if b > a {
        std::mem::swap(&mut a, &mut b);
    }
    let mut ha = hi(a);
    let mut hb = hi(b);
    if ha - hb > 0x3c0_0000 {
        return a + b; // a / b > 2^60
    }
    let mut k = 0;
    // a > ~2^500 (0x1.00000_ffff_ffffp500): scale both by 2^-600.
    if a > f64::from_bits(0x5f30_0000_ffff_ffff) {
        ha -= 0x2580_0000;
        hb -= 0x2580_0000;
        a *= TWO_MINUS_600;
        b *= TWO_MINUS_600;
        k += 600;
    }
    // b < 2^-500.
    if b < f64::from_bits(0x20b0_0000_0000_0000) {
        if b < f64::MIN_POSITIVE {
            // Subnormal b or 0.
            if b == 0.0 {
                return a;
            }
            let t1 = f64::from_bits(0x7fd0_0000_0000_0000); // 2^1022
            b *= t1;
            a *= t1;
            k -= 1022;
        } else {
            // Scale both by 2^600.
            ha += 0x2580_0000;
            hb += 0x2580_0000;
            a *= TWO_PLUS_600;
            b *= TWO_PLUS_600;
            k -= 600;
        }
    }
    // Medium sizes.
    let mut w = a - b;
    if w > b {
        let t1 = with_hi(0.0, ha);
        let t2 = a - t1;
        w = (t1 * t1 - (b * (-b) - t2 * (a + t1))).sqrt();
    } else {
        a += a;
        let y1 = with_hi(0.0, hb);
        let y2 = b - y1;
        let t1 = with_hi(0.0, ha + 0x0010_0000);
        let t2 = a - t1;
        w = (t1 * y1 - (w * (-w) - (t1 * y2 + t2 * b))).sqrt();
    }
    if k != 0 {
        power_of_two(k) * w
    } else {
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypot_matches_javas_on_tile_distances_and_edges() {
        assert_eq!(hypot(3.0, 4.0), 5.0);
        assert_eq!(hypot(-0.5, 0.0), 0.5);
        assert_eq!(hypot(0.0, 0.0), 0.0);
        assert_eq!(hypot(f64::NEG_INFINITY, f64::NAN), f64::INFINITY);
        assert!(hypot(f64::NAN, 1.0).is_nan());
        assert_eq!(TWO_MINUS_600, f64::from_bits(((1023 - 600) as u64) << 52));
        assert_eq!(TWO_PLUS_600, f64::from_bits(((1023 + 600) as u64) << 52));
        // Half-tile offsets: the exact square root, correctly rounded.
        for dx in -40..=40 {
            for dy in -40..=40 {
                let (x, y) = (dx as f64 * 0.5, dy as f64 * 0.5);
                assert_eq!(hypot(x, y), (x * x + y * y).sqrt(), "{} {}", x, y);
            }
        }
        // Scaled paths (very large, very small, subnormal): 3-4-5 times a power of two stays exact.
        for k in [900, -900, -1060] {
            let p = 2f64.powi(k);
            assert_eq!(hypot(3.0 * p, 4.0 * p), 5.0 * p, "2^{}", k);
        }
    }
}
