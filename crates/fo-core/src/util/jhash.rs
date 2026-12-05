//! Java's hash map iteration order. Where the Kotlin version iterated a `java.util.HashMap` or `HashSet` and the order
//! changed the result (which of several maximum flows a max flow finds depends on the order its edges were added; the
//! order of a message's items), this port iterates in the same order, so that both give the same answers and the
//! parity tests can compare them exactly. Any fixed order would do as well; this one is Java's.
//!
//! Java's HashMap keeps its entries in a table of `capacity` buckets (16, doubled whenever it holds more than three
//! quarters of that), an entry in bucket `spread(hash) & (capacity - 1)`, and iterates bucket by bucket, each bucket in
//! the order its entries were added (a resize keeps that order). A bucket that reaches nine keys doubles a table of
//! fewer than 64 buckets (Java's `treeifyBin`). Not reproduced: such a bucket in a larger table, which Java turns into a
//! tree and orders differently.

use indexmap::map::Entry;
use indexmap::IndexMap;
use std::hash::Hash;

/// The hash code Java (Kotlin) gives a value.
pub trait JavaHash {
    fn java_hash(&self) -> i32;
}

impl JavaHash for usize {
    fn java_hash(&self) -> i32 {
        *self as i32
    }
}
impl JavaHash for i32 {
    fn java_hash(&self) -> i32 {
        *self
    }
}
impl JavaHash for str {
    /// `String.hashCode`: over UTF-16 code units, `h = 31 * h + c`.
    fn java_hash(&self) -> i32 {
        self.encode_utf16().fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
    }
}
impl JavaHash for String {
    fn java_hash(&self) -> i32 {
        self.as_str().java_hash()
    }
}
impl<T: JavaHash> JavaHash for Option<T> {
    /// A null key hashes to 0.
    fn java_hash(&self) -> i32 {
        self.as_ref().map(|v| v.java_hash()).unwrap_or(0)
    }
}
impl<A: JavaHash, B: JavaHash> JavaHash for (A, B) {
    /// Kotlin's `Pair`: `31 * first.hashCode() + second.hashCode()`.
    fn java_hash(&self) -> i32 {
        self.0.java_hash().wrapping_mul(31).wrapping_add(self.1.java_hash())
    }
}
impl JavaHash for crate::geom::Tile {
    /// The Kotlin data class `Tile(x, y)`.
    fn java_hash(&self) -> i32 {
        self.x.wrapping_mul(31).wrapping_add(self.y)
    }
}

/// Keys in one bucket at which Java's `HashMap` treeifies it (or, in a table under 64 buckets, doubles the table).
const TREEIFY: usize = 9;

fn bucket(h: i32, cap: usize) -> usize {
    let h = h as u32;
    ((h ^ (h >> 16)) as usize) & (cap - 1)
}

/// The smallest power of two at least [n] (Java's `tableSizeFor`, at least 1).
fn table_size_for(n: usize) -> usize {
    n.max(1).next_power_of_two()
}

/// Kotlin's `mapCapacity(expectedSize)`: the initial capacity Kotlin gives a hash map or set it fills with
/// [expected] entries (`toHashSet`, `HashSet(mapCapacity(n))`).
pub fn map_capacity(expected: usize) -> usize {
    if expected < 3 {
        expected + 1
    } else if expected < (1 << 30) {
        (expected as f32 / 0.75f32 + 1.0f32) as usize
    } else {
        i32::MAX as usize
    }
}

/// A map that iterates as a `java.util.HashMap` with the same insertions would.
#[derive(Clone, Debug)]
pub struct JMap<K, V> {
    map: IndexMap<K, V>,
    /// Table size: 0 until the first insertion (then 16).
    cap: usize,
}

impl<K: Hash + Eq + JavaHash, V> Default for JMap<K, V> {
    fn default() -> Self {
        JMap { map: IndexMap::new(), cap: 0 }
    }
}

impl<K: Hash + Eq + JavaHash, V> JMap<K, V> {
    pub fn new() -> Self {
        Self::default()
    }

    /// `HashMap(initialCapacity)`: the table is [initial] rounded up to a power of two (at least 1) from the first
    /// insertion on, doubling as it fills.
    pub fn with_capacity(initial: usize) -> Self {
        JMap { map: IndexMap::new(), cap: table_size_for(initial) }
    }

    /// `HashMap(other)`: the copy constructor sizes its table for [other]'s entries, then adds them in its order.
    pub fn copy_of(other: &JMap<K, V>) -> Self
    where
        K: Clone,
        V: Clone,
    {
        let mut m = JMap { map: IndexMap::new(), cap: 0 };
        let s = other.len();
        if s > 0 {
            let ft = s as f32 / 0.75f32 + 1.0f32;
            m.cap = table_size_for(ft as usize);
        }
        for (k, v) in other.iter() {
            m.insert(k.clone(), v.clone());
        }
        m
    }

    /// After a new key of hash [h]: a crowded bucket in a small table, then the load factor, may double the table.
    fn added(&mut self, h: i32) {
        if self.cap == 0 {
            self.cap = 16;
        }
        if self.cap < 64 {
            let b = bucket(h, self.cap);
            if self.map.keys().filter(|k| bucket(k.java_hash(), self.cap) == b).count() >= TREEIFY {
                self.cap *= 2;
            }
        }
        // Java's threshold, (int) (capacity * 0.75), also for tables smaller than 4.
        if self.map.len() > self.cap * 3 / 4 {
            self.cap *= 2;
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn get(&self, k: &K) -> Option<&V> {
        self.map.get(k)
    }
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V> {
        self.map.get_mut(k)
    }
    pub fn contains_key(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }

    /// `put`: a new key goes last in its bucket; an existing one keeps its place.
    pub fn insert(&mut self, k: K, v: V) -> Option<V> {
        let h = k.java_hash();
        let old = self.map.insert(k, v);
        if old.is_none() {
            self.added(h);
        }
        old
    }

    /// `remove`: the other entries keep their order (Java never shrinks its table).
    pub fn remove(&mut self, k: &K) -> Option<V> {
        self.map.shift_remove(k)
    }

    /// `getOrPut`.
    pub fn get_or_insert_with(&mut self, k: K, f: impl FnOnce() -> V) -> &mut V {
        let new = !self.map.contains_key(&k);
        if new {
            let h = k.java_hash();
            self.map.insert(k, f());
            self.added(h);
            let i = self.map.len() - 1;
            return self.map.get_index_mut(i).unwrap().1;
        }
        match self.map.entry(k) {
            Entry::Occupied(o) => o.into_mut(),
            Entry::Vacant(_) => unreachable!(),
        }
    }

    /// The positions (in insertion order) of the entries, in Java's iteration order.
    fn order(&self) -> Vec<usize> {
        let mut idx: Vec<(usize, usize)> =
            self.map.keys().enumerate().map(|(i, k)| (bucket(k.java_hash(), self.cap.max(1)), i)).collect();
        idx.sort_unstable();
        idx.into_iter().map(|(_, i)| i).collect()
    }

    /// Entries in Java's iteration order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_ {
        self.order().into_iter().map(move |i| self.map.get_index(i).unwrap())
    }
    pub fn keys(&self) -> impl Iterator<Item = &K> + '_ {
        self.iter().map(|(k, _)| k)
    }
    pub fn values(&self) -> impl Iterator<Item = &V> + '_ {
        self.iter().map(|(_, v)| v)
    }
    /// Calls [f] on every entry in Java's iteration order.
    pub fn for_each_mut(&mut self, mut f: impl FnMut(&K, &mut V)) {
        for i in self.order() {
            let (k, v) = self.map.get_index_mut(i).unwrap();
            f(k, v);
        }
    }
}

impl<K: Hash + Eq + JavaHash> JMap<K, f64> {
    /// `merge(k, v, Double::plus)`.
    pub fn merge_add(&mut self, k: K, v: f64) {
        match self.map.get_mut(&k) {
            Some(x) => *x += v,
            None => {
                self.insert(k, v);
            }
        }
    }
}

/// A set that iterates as a `java.util.HashSet` with the same insertions would.
#[derive(Clone, Debug)]
pub struct JSet<K> {
    map: JMap<K, ()>,
}

impl<K: Hash + Eq + JavaHash> Default for JSet<K> {
    fn default() -> Self {
        JSet { map: JMap::new() }
    }
}

impl<K: Hash + Eq + JavaHash> PartialEq for JSet<K> {
    fn eq(&self, o: &Self) -> bool {
        self.len() == o.len() && self.map.map.keys().all(|k| o.contains(k))
    }
}

impl<K: Hash + Eq + JavaHash> JSet<K> {
    pub fn new() -> Self {
        Self::default()
    }
    /// `HashSet(collection)`: a table sized for [items] (at least 16), then each added in order.
    pub fn from_collection(items: impl ExactSizeIterator<Item = K>) -> Self {
        let mut s = JSet { map: JMap { map: IndexMap::new(), cap: collection_capacity(items.len()) } };
        for k in items {
            s.insert(k);
        }
        s
    }
    /// `HashSet(initialCapacity)` (see [JMap::with_capacity]).
    pub fn with_capacity(initial: usize) -> Self {
        JSet { map: JMap::with_capacity(initial) }
    }
    /// Kotlin's `toHashSet()` of a collection: a set presized for its elements ([map_capacity]), filled in order.
    pub fn to_hash_set<I>(items: I) -> Self
    where
        I: IntoIterator<Item = K>,
        I::IntoIter: ExactSizeIterator,
    {
        let it = items.into_iter();
        let mut s = JSet::with_capacity(map_capacity(it.len()));
        for k in it {
            s.insert(k);
        }
        s
    }
    /// `add`: whether it was new.
    pub fn insert(&mut self, k: K) -> bool {
        self.map.insert(k, ()).is_none()
    }
    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    /// Elements in Java's iteration order.
    pub fn iter(&self) -> impl Iterator<Item = &K> + '_ {
        self.map.keys()
    }
    /// Every element of [o] is here (`containsAll`).
    pub fn contains_all(&self, o: &JSet<K>) -> bool {
        o.map.map.keys().all(|k| self.contains(k))
    }
}

/// The table `HashSet(collection)` makes for [n] elements: `tableSizeFor(max((int) (n / .75f) + 1, 16))`.
pub fn collection_capacity(n: usize) -> usize {
    table_size_for((((n as f32) / 0.75f32) as usize + 1).max(16))
}

/// Java's iteration order of a `HashSet<Integer>` that started with a table of [cap] buckets (0: the default 16) and
/// had the distinct values [vals] added in that order: [vals] reordered in place. Allocation free, for hot loops.
pub fn java_int_set_order(vals: &mut [i32], cap: usize) {
    let mut cap = if cap == 0 { 16 } else { cap };
    // The table's growth as the values came.
    for n in 1..=vals.len() {
        if cap < 64 {
            let b = bucket(vals[n - 1], cap);
            if vals[..n].iter().filter(|&&v| bucket(v, cap) == b).count() >= TREEIFY {
                cap *= 2;
            }
        }
        if n > cap / 4 * 3 {
            cap *= 2;
        }
    }
    // Stable: values in one bucket keep the order they came in.
    vals.sort_by_key(|&v| bucket(v, cap));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_hash_is_javas() {
        assert_eq!("".java_hash(), 0);
        assert_eq!("a".java_hash(), 97);
        // "hello".hashCode() == 99162322 in Java.
        assert_eq!("hello".java_hash(), 99_162_322);
        assert_eq!(("x".to_string(), Some(3usize)).java_hash(), 120 * 31 + 3);
    }

    #[test]
    fn small_ints_iterate_in_order_and_wrap_by_capacity() {
        let mut m: JMap<usize, ()> = JMap::new();
        for k in [5usize, 17, 1, 3] {
            m.insert(k, ());
        }
        // Capacity 16: buckets 5, 1, 1, 3; 17 and 1 share bucket 1 in the order they came.
        assert_eq!(m.keys().copied().collect::<Vec<_>>(), vec![17, 1, 3, 5]);
        let mut big: JMap<usize, ()> = JMap::new();
        for k in (0..13usize).rev() {
            big.insert(k * 16, ());
        }
        // 13 entries: capacity 32, keys k*16 fall in buckets 0 and 16, each in insertion order.
        let ks: Vec<usize> = big.keys().copied().collect();
        assert_eq!(ks, vec![192, 160, 128, 96, 64, 32, 0, 176, 144, 112, 80, 48, 16]);
    }

    #[test]
    fn crowded_bucket_doubles_a_small_table() {
        // Nine keys in bucket 0 of 16: Java doubles the table to 32 (treeifyBin under 64 buckets), so 16, 48, 80, 112
        // and 144 move to bucket 16 (keeping their order) and iterate after the others.
        let keys: Vec<i32> = (0..9).map(|i| i * 16).collect();
        let mut s: JSet<i32> = JSet::new();
        for &k in &keys {
            s.insert(k);
        }
        let want = vec![0, 32, 64, 96, 128, 16, 48, 80, 112];
        assert_eq!(s.iter().copied().collect::<Vec<_>>(), want);
        let mut v = keys.clone();
        java_int_set_order(&mut v, 0);
        assert_eq!(v, want);
        // HashSet(collection) of 13: max(13 / .75 + 1, 16) = 18 -> 32 buckets.
        assert_eq!(collection_capacity(13), 32);
        assert_eq!(collection_capacity(3), 16);
        let c = JSet::from_collection([40, 3, 20].into_iter());
        assert_eq!(c.iter().copied().collect::<Vec<_>>(), vec![3, 20, 40]);
    }

    #[test]
    fn presized_sets_iterate_by_their_own_table() {
        // Twelve keys: a default set holds them in 16 buckets, Kotlin's toHashSet in 32 (mapCapacity 17).
        let keys: Vec<usize> = (0..12usize).map(|k| k * 8).collect();
        let mut grown: JSet<usize> = JSet::new();
        for k in &keys {
            grown.insert(*k);
        }
        assert_eq!(grown.iter().copied().collect::<Vec<_>>(), vec![0, 16, 32, 48, 64, 80, 8, 24, 40, 56, 72, 88]);
        let presized = JSet::to_hash_set(keys.clone());
        assert_eq!(presized.iter().copied().collect::<Vec<_>>(), vec![0, 32, 64, 8, 40, 72, 16, 48, 80, 24, 56, 88]);
        assert_eq!((map_capacity(0), map_capacity(2), map_capacity(3), map_capacity(12)), (1, 3, 5, 17));
        // Tables below four: capacity 2 holds one entry, the second doubles it (Java's threshold (int) (2 * 0.75)).
        let mut small: JSet<usize> = JSet::with_capacity(2);
        small.insert(3);
        small.insert(1);
        assert_eq!(small.iter().copied().collect::<Vec<_>>(), vec![1, 3]);
    }
}
