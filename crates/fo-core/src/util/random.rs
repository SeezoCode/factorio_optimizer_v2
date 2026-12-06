//! The seeded random number generator every random choice uses (the annealers, floorplanner, partitioner, trials,
//! the router's endgame): SplitMix64 (Steele, Lea and Flood, "Fast splittable pseudorandom number generators", 2014),
//! the generator of OpenJDK's `java.util.SplittableRandom`. The same seed gives the same numbers on every platform, so
//! a seeded single-threaded run repeats exactly.

const GOLDEN_GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// A SplitMix64 stream from a seed.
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
        SplittableRandom { seed: seed as u64, gamma: GOLDEN_GAMMA }
    }

    fn next_seed(&mut self) -> u64 {
        self.seed = self.seed.wrapping_add(self.gamma);
        self.seed
    }

    /// Any int.
    pub fn next_int(&mut self) -> i32 {
        let s = self.next_seed();
        mix32(s)
    }

    /// Any long.
    pub fn next_long(&mut self) -> i64 {
        let s = self.next_seed();
        mix64(s) as i64
    }

    /// In [0, 1).
    pub fn next_double(&mut self) -> f64 {
        ((self.next_long() as u64) >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// True or false.
    pub fn next_boolean(&mut self) -> bool {
        self.next_int() < 0
    }

    /// In [0, bound), uniformly (rejection sampling). Panics when bound <= 0.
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

    /// In [origin, bound), uniformly. Panics when origin >= bound.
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

    /// In [0, len): an index into a collection of [len] elements.
    pub fn index(&mut self, len: usize) -> usize {
        self.next_int_bound(i32::try_from(len).expect("bound fits an int")) as usize
    }

    /// Shuffles [list] in place (Fisher-Yates): from the last element down, each swapped with a random one at or before
    /// it.
    pub fn shuffle<T>(&mut self, list: &mut [T]) {
        for i in (1..list.len()).rev() {
            let j = self.index(i + 1);
            list.swap(i, j);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stream of seed 12345 must not change: seeded runs and the tests' goldens rest on it. (These are also the
    /// numbers OpenJDK 21's `SplittableRandom(12345)` gives.)
    #[test]
    fn seeded_stream_is_fixed() {
        let mut r = SplittableRandom::new(12345);
        let ints: Vec<i32> = (0..8).map(|_| r.next_int()).collect();
        assert_eq!(
            ints,
            [-1526108289, 384012526, -422007946, 1680581996, 986084586, -1013877753, -149321187, 343033459]
        );
        let longs: Vec<i64> = (0..8).map(|_| r.next_long()).collect();
        assert_eq!(
            longs,
            [
                8850488307750713623,
                -2443789156207034673,
                3405751836678233477,
                7014104804809742358,
                -4332380845156992924,
                -2255473363551610283,
                -544431147327423216,
                7224149396417083062
            ]
        );
        let doubles: Vec<u64> = (0..8).map(|_| r.next_double().to_bits()).collect();
        assert_eq!(
            doubles,
            [
                4605239802974473025,
                4602761326225394711,
                4605482288296655799,
                4600447266125121430,
                4594350665149228108,
                4598960775894946002,
                4595493571131521416,
                4597905002180889508
            ]
        );
        let bools: Vec<bool> = (0..8).map(|_| r.next_boolean()).collect();
        assert_eq!(bools, [true, true, false, false, true, false, true, true]);
        let bounds = [1, 2, 3, 7, 10, 64, 1000, 1 << 30];
        let bounded: Vec<i32> = bounds.iter().map(|&b| r.next_int_bound(b)).collect();
        assert_eq!(bounded, [0, 1, 2, 4, 0, 6, 238, 748681870]);
        let ranges = [(-1, 2), (-3, 4), (0, 1), (5, 13), (-100, -50), (i32::MIN, i32::MAX), (0, 1 << 30), (-7, 9)];
        let ranged: Vec<i32> = ranges.iter().map(|&(a, b)| r.next_int_range(a, b)).collect();
        assert_eq!(ranged, [-1, 3, 0, 12, -52, 777112832, 895119641, 0]);
    }

    #[test]
    fn shuffle_permutes_and_repeats_with_the_seed() {
        let shuffled = |seed: i64| {
            let mut v: Vec<i32> = (0..20).collect();
            SplittableRandom::new(seed).shuffle(&mut v);
            v
        };
        let a = shuffled(7);
        assert_eq!(a, shuffled(7));
        assert_ne!(a, (0..20).collect::<Vec<i32>>());
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, (0..20).collect::<Vec<i32>>());
        // Every element can land anywhere: over many seeds, element 0 reaches every position.
        let mut seen = [false; 20];
        for seed in 0..400 {
            seen[shuffled(seed).iter().position(|&x| x == 0).unwrap()] = true;
        }
        assert!(seen.iter().all(|&s| s));
        let mut empty: [i32; 0] = [];
        SplittableRandom::new(1).shuffle(&mut empty);
        let mut one = [5];
        SplittableRandom::new(1).shuffle(&mut one);
        assert_eq!(one, [5]);
    }
}
