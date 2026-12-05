//! Java's random number generators, bit for bit: the Kotlin version used `java.util.SplittableRandom` (the annealers,
//! floorplanner, partitioner, trials) and `java.util.Random` (shuffles in the router's endgame and the trial's nudges),
//! so a seeded single-threaded part of the Rust version draws the same numbers and can be compared run for run.
//!
//! References: OpenJDK 21 `java.util.SplittableRandom`, `jdk.internal.util.random.RandomSupport.boundedNextInt`,
//! `java.util.Random`, `java.util.Collections.shuffle`.

const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// `java.util.SplittableRandom` (SplitMix64), as constructed from a seed: `new SplittableRandom(seed)`.
#[derive(Clone, Debug)]
pub struct SplittableRandom {
    seed: u64,
    gamma: u64,
}

fn mix64(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn mix32(mut z: u64) -> i32 {
    z = (z ^ (z >> 33)).wrapping_mul(0x62a9_d9ed_7997_05f5);
    ((z ^ (z >> 28)).wrapping_mul(0xcb24_d0a5_c88c_35b3) >> 32) as u32 as i32
}

impl SplittableRandom {
    pub fn new(seed: i64) -> Self {
        SplittableRandom {
            seed: seed as u64,
            gamma: GOLDEN_GAMMA,
        }
    }

    fn next_seed(&mut self) -> u64 {
        self.seed = self.seed.wrapping_add(self.gamma);
        self.seed
    }

    /// `nextInt()`: any int.
    pub fn next_int(&mut self) -> i32 {
        let s = self.next_seed();
        mix32(s)
    }

    /// `nextLong()`: any long.
    pub fn next_long(&mut self) -> i64 {
        let s = self.next_seed();
        mix64(s) as i64
    }

    /// `nextDouble()`: in [0, 1).
    pub fn next_double(&mut self) -> f64 {
        ((self.next_long() as u64) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// `nextBoolean()`.
    pub fn next_boolean(&mut self) -> bool {
        self.next_int() < 0
    }

    /// `nextInt(bound)`: in [0, bound). Panics when bound <= 0, as Java throws.
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
        let mut r = self.next_int();
        let m = bound - 1;
        if bound & m == 0 {
            r &= m;
        } else {
            let mut u = ((r as u32) >> 1) as i32;
            loop {
                r = u % bound;
                if u.wrapping_add(m).wrapping_sub(r) >= 0 {
                    break;
                }
                u = ((self.next_int() as u32) >> 1) as i32;
            }
        }
        r
    }

    /// `nextInt(origin, bound)`: in [origin, bound). Panics when origin >= bound, as Java throws.
    pub fn next_int_range(&mut self, origin: i32, bound: i32) -> i32 {
        assert!(origin < bound, "bound must be greater than origin");
        let mut r = self.next_int();
        let n = bound.wrapping_sub(origin);
        let m = n.wrapping_sub(1);
        if n & m == 0 {
            r = (r & m).wrapping_add(origin);
        } else if n > 0 {
            let mut u = ((r as u32) >> 1) as i32;
            loop {
                r = u % n;
                if u.wrapping_add(m).wrapping_sub(r) >= 0 {
                    break;
                }
                u = ((self.next_int() as u32) >> 1) as i32;
            }
            r = r.wrapping_add(origin);
        } else {
            while r < origin || r >= bound {
                r = self.next_int();
            }
        }
        r
    }

    /// `nextInt(bound)` for a `usize` bound (a collection's size), as an index.
    pub fn index(&mut self, len: usize) -> usize {
        self.next_int_bound(i32::try_from(len).expect("bound fits an int")) as usize
    }
}

/// `java.util.Random` (the 48-bit linear congruential generator), as constructed from a seed: `new Random(seed)`.
#[derive(Clone, Debug)]
pub struct JavaRandom {
    seed: u64,
}

const MULTIPLIER: u64 = 0x5_DEEC_E66D;
const ADDEND: u64 = 0xB;
const MASK: u64 = (1 << 48) - 1;

impl JavaRandom {
    pub fn new(seed: i64) -> Self {
        JavaRandom {
            seed: (seed as u64 ^ MULTIPLIER) & MASK,
        }
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(MULTIPLIER).wrapping_add(ADDEND) & MASK;
        (self.seed >> (48 - bits)) as i64 as i32
    }

    /// `nextInt()`.
    pub fn next_int(&mut self) -> i32 {
        self.next(32)
    }

    /// `nextInt(bound)`: in [0, bound). Panics when bound <= 0, as Java throws.
    pub fn next_int_bound(&mut self, bound: i32) -> i32 {
        assert!(bound > 0, "bound must be positive");
        let mut r = self.next(31);
        let m = bound - 1;
        if bound & m == 0 {
            r = ((bound as i64 * r as i64) >> 31) as i32;
        } else {
            let mut u = r;
            loop {
                r = u % bound;
                if u.wrapping_sub(r).wrapping_add(m) >= 0 {
                    break;
                }
                u = self.next(31);
            }
        }
        r
    }

    /// `nextLong()`.
    pub fn next_long(&mut self) -> i64 {
        ((self.next(32) as i64) << 32).wrapping_add(self.next(32) as i64)
    }

    /// `nextDouble()`: in [0, 1).
    pub fn next_double(&mut self) -> f64 {
        let hi = (self.next(26) as i64) << 27;
        (hi + self.next(27) as i64) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

/// `java.util.Collections.shuffle(list, rnd)` (what Kotlin's `shuffle(java.util.Random)` and
/// `shuffled(java.util.Random)` call): from the end, each element swapped with a random one at or before it.
pub fn shuffle<T>(list: &mut [T], rnd: &mut JavaRandom) {
    let n = list.len();
    for i in (2..=n).rev() {
        let j = rnd.next_int_bound(i32::try_from(i).expect("list fits an int")) as usize;
        list.swap(i - 1, j);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Reference values printed by OpenJDK 21 (tests/golden/java_random.txt has the program and its output).
    #[test]
    fn splittable_random_matches_java() {
        let golden = include_str!("../../../../tests/golden/java_random.txt");
        let mut lines = golden.lines().filter(|l| !l.starts_with('#'));
        let mut expect = |tag: &str| -> Vec<String> {
            let l = lines.next().expect("golden line");
            let (t, rest) = l.split_once(':').expect("tag");
            assert_eq!(t, tag);
            rest.split_whitespace().map(|s| s.to_string()).collect()
        };
        let mut r = SplittableRandom::new(12345);
        let got: Vec<String> = (0..8).map(|_| r.next_int().to_string()).collect();
        assert_eq!(got, expect("sr_nextInt"));
        let got: Vec<String> = (0..8).map(|_| r.next_long().to_string()).collect();
        assert_eq!(got, expect("sr_nextLong"));
        let got: Vec<String> = (0..8)
            .map(|_| (r.next_double().to_bits() as i64).to_string())
            .collect();
        assert_eq!(got, expect("sr_nextDouble"));
        let got: Vec<String> = (0..8).map(|_| r.next_boolean().to_string()).collect();
        assert_eq!(got, expect("sr_nextBoolean"));
        let bounds = [1, 2, 3, 7, 10, 64, 1000, 1 << 30];
        let got: Vec<String> = bounds
            .iter()
            .map(|&b| r.next_int_bound(b).to_string())
            .collect();
        assert_eq!(got, expect("sr_nextIntBound"));
        let ranges = [
            (-1, 2),
            (-3, 4),
            (0, 1),
            (5, 13),
            (-100, -50),
            (i32::MIN, i32::MAX),
            (0, 1 << 30),
            (-7, 9),
        ];
        let got: Vec<String> = ranges
            .iter()
            .map(|&(a, b)| r.next_int_range(a, b).to_string())
            .collect();
        assert_eq!(got, expect("sr_nextIntRange"));

        let mut j = JavaRandom::new(-42);
        let got: Vec<String> = (0..8).map(|_| j.next_int().to_string()).collect();
        assert_eq!(got, expect("jr_nextInt"));
        let got: Vec<String> = bounds
            .iter()
            .map(|&b| j.next_int_bound(b).to_string())
            .collect();
        assert_eq!(got, expect("jr_nextIntBound"));
        let got: Vec<String> = (0..8).map(|_| j.next_long().to_string()).collect();
        assert_eq!(got, expect("jr_nextLong"));
        let got: Vec<String> = (0..8)
            .map(|_| (j.next_double().to_bits() as i64).to_string())
            .collect();
        assert_eq!(got, expect("jr_nextDouble"));
        let mut v: Vec<i32> = (0..20).collect();
        shuffle(&mut v, &mut JavaRandom::new(7));
        let got: Vec<String> = v.iter().map(|x| x.to_string()).collect();
        assert_eq!(got, expect("shuffle"));
    }
}
