//! The graph walks the tools share: Tarjan's strongly connected components exactly as the scripts' recursive `sc`
//! visits them (so components come out in the same order, their members in the same order), and the roots a wait ends
//! at with how many machines reach each.

use std::collections::HashMap;

pub struct Components {
    /// In the order they were completed (each after every component it reaches).
    pub comps: Vec<Vec<usize>>,
    pub comp: HashMap<usize, usize>,
}

/// Tarjan's algorithm from each root in turn that is not yet visited; `adj(v)` lists v's successors in the order the
/// script iterates them. Iterative, with the recursion's order.
pub fn tarjan<F: Fn(usize) -> Vec<usize>>(roots: &[usize], adj: F) -> Components {
    let mut idx: HashMap<usize, usize> = HashMap::new();
    let mut low: HashMap<usize, usize> = HashMap::new();
    let mut stk: Vec<usize> = Vec::new();
    let mut on: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut comp: HashMap<usize, usize> = HashMap::new();
    let mut comps: Vec<Vec<usize>> = Vec::new();
    let mut n = 0usize;
    for &root in roots {
        if idx.contains_key(&root) {
            continue;
        }
        // frames: (node, its successors, next one to look at)
        let mut frames: Vec<(usize, Vec<usize>, usize)> = Vec::new();
        idx.insert(root, n);
        low.insert(root, n);
        n += 1;
        stk.push(root);
        on.insert(root);
        frames.push((root, adj(root), 0));
        while let Some(top) = frames.last_mut() {
            let v = top.0;
            if top.2 < top.1.len() {
                let w = top.1[top.2];
                top.2 += 1;
                if !idx.contains_key(&w) {
                    idx.insert(w, n);
                    low.insert(w, n);
                    n += 1;
                    stk.push(w);
                    on.insert(w);
                    frames.push((w, adj(w), 0));
                } else if on.contains(&w) {
                    let l = low[&v].min(idx[&w]);
                    low.insert(v, l);
                }
                continue;
            }
            if low[&v] == idx[&v] {
                let mut c = Vec::new();
                loop {
                    let w = stk.pop().expect("Tarjan stack");
                    on.remove(&w);
                    c.push(w);
                    comp.insert(w, comps.len());
                    if w == v {
                        break;
                    }
                }
                comps.push(c);
            }
            frames.pop();
            if let Some(parent) = frames.last() {
                let p = parent.0;
                let l = low[&p].min(low[&v]);
                low.insert(p, l);
            }
        }
    }
    Components { comps, comp }
}

/// The components nothing leads out of (the roots every wait ends at), in component order, and for each of them how
/// many nodes reach it (the scripts' `rs` and `reach`: every component adds its size to each root it reaches).
pub fn roots_and_reach<F: Fn(usize) -> Vec<usize>>(c: &Components, adj: F) -> (Vec<usize>, HashMap<usize, usize>) {
    let nc = c.comps.len();
    let mut sink = vec![false; nc];
    let mut sinks = Vec::new();
    for (k, members) in c.comps.iter().enumerate() {
        if members.iter().all(|&v| adj(v).iter().all(|w| c.comp[w] == k)) {
            sink[k] = true;
            sinks.push(k);
        }
    }
    // the roots each component reaches: a component's successors are completed before it
    let words = nc.div_ceil(64).max(1);
    let mut rs: Vec<Vec<u64>> = Vec::with_capacity(nc);
    for (k, members) in c.comps.iter().enumerate() {
        let mut bits = vec![0u64; words];
        if sink[k] {
            bits[k / 64] |= 1 << (k % 64);
        }
        for &v in members {
            for w in adj(v) {
                let kw = c.comp[&w];
                if kw != k {
                    for (b, o) in bits.iter_mut().zip(&rs[kw]) {
                        *b |= *o;
                    }
                }
            }
        }
        rs.push(bits);
    }
    let mut reach: HashMap<usize, usize> = HashMap::new();
    for (k, bits) in rs.iter().enumerate() {
        for (wi, &word) in bits.iter().enumerate() {
            let mut w = word;
            while w != 0 {
                let b = w.trailing_zeros() as usize;
                *reach.entry(wi * 64 + b).or_insert(0) += c.comps[k].len();
                w &= w - 1;
            }
        }
    }
    (sinks, reach)
}
