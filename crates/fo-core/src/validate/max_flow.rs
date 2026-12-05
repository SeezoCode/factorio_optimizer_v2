//! Dinic's max flow with real capacities; port of src/main/kotlin/validate/MaxFlow.kt. The augmenting-path search is
//! iterative here (the Kotlin version recursed), with the same order of edges and paths, so both push the same flow
//! over the same edges.

const EPS: f64 = 1e-12;

pub struct MaxFlow {
    n: usize,
    head: Vec<i64>,
    to: Vec<usize>,
    next: Vec<i64>,
    cap: Vec<f64>,
    level: Vec<i64>,
    iter: Vec<i64>,
}

impl MaxFlow {
    pub fn new(n: usize) -> MaxFlow {
        MaxFlow { n, head: vec![-1; n], to: vec![], next: vec![], cap: vec![], level: vec![0; n], iter: vec![0; n] }
    }

    /// Adds an edge u -> v and returns its id (for [MaxFlow::flow_on]).
    pub fn edge(&mut self, u: usize, v: usize, c: f64) -> usize {
        let id = self.to.len();
        self.to.push(v);
        self.next.push(self.head[u]);
        self.cap.push(c);
        self.head[u] = id as i64;
        self.to.push(u);
        self.next.push(self.head[v]);
        self.cap.push(0.0);
        self.head[v] = id as i64 + 1;
        id
    }

    /// Adds [extra] capacity to edge [id]; a later [MaxFlow::run] pushes more flow over what is there.
    pub fn raise(&mut self, id: usize, extra: f64) {
        self.cap[id] += extra;
    }

    /// Flow pushed through edge [id] after [MaxFlow::run].
    pub fn flow_on(&self, id: usize) -> f64 {
        self.cap[id ^ 1]
    }

    pub fn run(&mut self, s: usize, t: usize) -> f64 {
        let mut total = 0.0;
        while self.bfs(s, t) {
            self.iter.copy_from_slice(&self.head);
            loop {
                let f = self.augment(s, t);
                if f <= EPS {
                    break;
                }
                total += f;
            }
        }
        total
    }

    fn bfs(&mut self, s: usize, t: usize) -> bool {
        self.level.iter_mut().for_each(|l| *l = -1);
        self.level[s] = 0;
        let mut q = std::collections::VecDeque::from([s]);
        while let Some(u) = q.pop_front() {
            let mut e = self.head[u];
            while e >= 0 {
                let eu = e as usize;
                if self.cap[eu] > EPS && self.level[self.to[eu]] < 0 {
                    self.level[self.to[eu]] = self.level[u] + 1;
                    q.push_back(self.to[eu]);
                }
                e = self.next[eu];
            }
        }
        self.level[t] >= 0
    }

    /// One augmenting path along the level graph from [s] to [t], as the Kotlin version's recursive `dfs(s, t, MAX)`
    /// finds it: at each node the current edge (`iter`), advancing past edges that lead nowhere. Returns the flow
    /// pushed (0 when there is no path left).
    fn augment(&mut self, s: usize, t: usize) -> f64 {
        let mut path: Vec<usize> = Vec::new(); // edges taken
        let mut flows: Vec<f64> = vec![f64::MAX]; // flow reaching each node of the path
        let mut u = s;
        loop {
            if u == t {
                let d = *flows.last().unwrap();
                for &e in &path {
                    self.cap[e] -= d;
                    self.cap[e ^ 1] += d;
                }
                return d;
            }
            let mut advanced = false;
            while self.iter[u] >= 0 {
                let e = self.iter[u] as usize;
                let v = self.to[e];
                if self.cap[e] > EPS && self.level[v] == self.level[u] + 1 {
                    let f = flows.last().unwrap().min(self.cap[e]);
                    path.push(e);
                    flows.push(f);
                    u = v;
                    advanced = true;
                    break;
                }
                self.iter[u] = self.next[e];
            }
            if advanced {
                continue;
            }
            // Dead end: back up and move the parent past the edge that led here.
            let Some(e) = path.pop() else { return 0.0 };
            flows.pop();
            u = self.to[e ^ 1];
            self.iter[u] = self.next[e];
        }
    }

    pub fn nodes(&self) -> usize {
        self.n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_maximum_flow() {
        let mut g = MaxFlow::new(4);
        let a = g.edge(0, 1, 3.0);
        let b = g.edge(0, 2, 2.0);
        g.edge(1, 2, 5.0);
        g.edge(1, 3, 2.0);
        g.edge(2, 3, 3.0);
        assert_eq!(g.run(0, 3), 5.0);
        assert_eq!(g.flow_on(a) + g.flow_on(b), 5.0);
        g.raise(b, 10.0);
        assert_eq!(g.run(0, 3), 0.0);
    }
}
