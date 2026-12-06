//! Port of src/main/kotlin/route/MinHeap.kt: a binary min-heap of (f32 key, i32 value) in flat arrays. Duplicates
//! are allowed (callers skip stale entries). Among equal keys, which entry comes out first is fixed by the sift rules
//! below (a pushed key rises past strictly larger parents only; a sifted one goes down past strictly smaller children),
//! so a search repeats exactly.

pub struct MinHeap {
    keys: Vec<f32>,
    vals: Vec<i32>,
    size: usize,
}

impl MinHeap {
    pub fn new(capacity: usize) -> Self {
        MinHeap { keys: vec![0.0; capacity.max(1)], vals: vec![0; capacity.max(1)], size: 0 }
    }

    pub fn clear(&mut self) {
        self.size = 0;
    }
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
    pub fn len(&self) -> usize {
        self.size
    }

    pub fn push(&mut self, key: f32, value: i32) {
        if self.size == self.keys.len() {
            let n = self.size * 2;
            self.keys.resize(n, 0.0);
            self.vals.resize(n, 0);
        }
        let mut i = self.size;
        self.size += 1;
        while i > 0 {
            let p = (i - 1) >> 1;
            if self.keys[p] <= key {
                break;
            }
            self.keys[i] = self.keys[p];
            self.vals[i] = self.vals[p];
            i = p;
        }
        self.keys[i] = key;
        self.vals[i] = value;
    }

    pub fn peek_key(&self) -> f32 {
        self.keys[0]
    }

    /// Removes and returns the value with the smallest key.
    pub fn pop(&mut self) -> i32 {
        let top = self.vals[0];
        self.size -= 1;
        let last_key = self.keys[self.size];
        let last_val = self.vals[self.size];
        let mut i = 0;
        loop {
            let l = 2 * i + 1;
            if l >= self.size {
                break;
            }
            let r = l + 1;
            let c = if r < self.size && self.keys[r] < self.keys[l] { r } else { l };
            if self.keys[c] >= last_key {
                break;
            }
            self.keys[i] = self.keys[c];
            self.vals[i] = self.vals[c];
            i = c;
        }
        if self.size > 0 {
            self.keys[i] = last_key;
            self.vals[i] = last_val;
        }
        top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pops_in_key_order() {
        let mut h = MinHeap::new(2);
        for (k, v) in [(3.0, 3), (1.0, 1), (2.0, 2), (0.5, 0), (5.0, 5)] {
            h.push(k, v);
        }
        let out: Vec<i32> = std::iter::from_fn(|| (!h.is_empty()).then(|| h.pop())).collect();
        assert_eq!(out, vec![0, 1, 2, 3, 5]);
    }
}
