//! `java.util.PriorityQueue` with a comparator, element for element: Java's binary heap (siftUp on `add`, siftDown
//! on `poll`), so elements that compare equal come out in the order Java's queue gives them. The Kotlin version's
//! searches (heat pipe runs, pole cover) break ties that way; any other heap would pick other equally cheap paths.

use std::cmp::Ordering;

/// A priority queue ordered by [cmp], smallest first, ties as Java's `PriorityQueue` breaks them.
pub struct JavaPriorityQueue<T, F: Fn(&T, &T) -> Ordering> {
    es: Vec<T>,
    cmp: F,
}

impl<T, F: Fn(&T, &T) -> Ordering> JavaPriorityQueue<T, F> {
    /// `PriorityQueue(comparator)`.
    pub fn new(cmp: F) -> Self {
        JavaPriorityQueue { es: Vec::new(), cmp }
    }

    pub fn len(&self) -> usize {
        self.es.len()
    }

    pub fn is_empty(&self) -> bool {
        self.es.is_empty()
    }

    /// `add` / `offer`: at the end, then up past every parent it is smaller than.
    pub fn add(&mut self, x: T) {
        self.es.push(x);
        let mut k = self.es.len() - 1;
        while k > 0 {
            let parent = (k - 1) >> 1;
            if (self.cmp)(&self.es[k], &self.es[parent]) != Ordering::Less {
                break;
            }
            self.es.swap(k, parent);
            k = parent;
        }
    }

    /// `peek`: the head.
    pub fn peek(&self) -> Option<&T> {
        self.es.first()
    }

    /// `poll`: the head; the last element takes its place and goes down past every smaller child (the right one
    /// when it is smaller than the left).
    pub fn poll(&mut self) -> Option<T> {
        if self.es.is_empty() {
            return None;
        }
        let result = self.es.swap_remove(0);
        let n = self.es.len();
        let half = n >> 1;
        let mut k = 0;
        while k < half {
            let mut child = (k << 1) + 1;
            let right = child + 1;
            if right < n && (self.cmp)(&self.es[child], &self.es[right]) == Ordering::Greater {
                child = right;
            }
            if (self.cmp)(&self.es[k], &self.es[child]) != Ordering::Greater {
                break;
            }
            self.es.swap(k, child);
            k = child;
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ties_come_out_as_in_javas_heap() {
        // Java: PriorityQueue<Pair<Int, Char>>(compareBy { it.first }) after adding (1,a) (0,b) (1,c) (0,d) (1,e)
        // (0,f) polls b, d, f, a, e, c (worked through Java's siftUp / siftDown).
        let mut q = JavaPriorityQueue::new(|a: &(i32, char), b: &(i32, char)| a.0.cmp(&b.0));
        for x in [(1, 'a'), (0, 'b'), (1, 'c'), (0, 'd'), (1, 'e'), (0, 'f')] {
            q.add(x);
        }
        let mut out = String::new();
        while let Some((_, c)) = q.poll() {
            out.push(c);
        }
        assert_eq!(out, "bdfaec");
    }
}
