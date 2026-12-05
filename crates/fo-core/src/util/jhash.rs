//! Java's hash map iteration order. Where the Kotlin version iterated a `java.util.HashMap` or `HashSet` and the order
//! changed the result (which of several maximum flows a max flow finds depends on the order its edges were added; the
//! order of a message's items), this port iterates in the same order, so that both give the same answers and the
//! parity tests can compare them exactly. Any fixed order would do as well; this one is Java's.
//!
//! Java's HashMap keeps its entries in a table of `capacity` buckets (16, doubled whenever it holds more than three
//! quarters of that), an entry in bucket `spread(hash) & (capacity - 1)`, and iterates bucket by bucket, each bucket in
//! the order its entries were added (a resize keeps that order). Not reproduced: buckets of nine and more colliding
//! keys, which Java turns into trees and orders differently.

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

fn bucket(h: i32, cap: usize) -> usize {
    let h = h as u32;
    ((h ^ (h >> 16)) as usize) & (cap - 1)
}

/// The smallest power of two at least [n] (Java's `tableSizeFor`, at least 1).
fn table_size_for(n: usize) -> usize {
    n.max(1).next_power_of_two()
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

    fn added(&mut self) {
        if self.cap == 0 {
            self.cap = 16;
        }
        if self.map.len() > self.cap / 4 * 3 {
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
        let old = self.map.insert(k, v);
        if old.is_none() {
            self.added();
        }
        old
    }

    /// `getOrPut`.
    pub fn get_or_insert_with(&mut self, k: K, f: impl FnOnce() -> V) -> &mut V {
        let new = !self.map.contains_key(&k);
        if new {
            self.map.insert(k, f());
            self.added();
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
}
