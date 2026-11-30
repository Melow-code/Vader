//! A lane condition over its tests in another order.
//!
//! `structure` keeps conditions as decision diagrams over tests in the order
//! the program makes them, and the lowering makes one instruction of a node.
//! How many nodes a condition has hangs on that order: `a1 & b1 | a2 & b2 | ..`
//! of eight pairs has 65,919 of them with all `a`s first and 16 with each `a`
//! beside its `b`. A condition that came out large is put in a better order
//! by sifting (Rudell 1993): each test is moved through the order, by swaps
//! of neighbours, and left where the diagram is smallest.

use std::collections::HashMap;

/// The constants, as nodes.
pub(super) const FALSE: u32 = 0;
pub(super) const TRUE: u32 = 1;

/// Not a test: the constants, and nodes given back.
const NONE: u32 = u32::MAX;

#[derive(Clone, Copy)]
struct Node {
    var: u32,
    lo: u32,
    hi: u32,
    /// Nodes (and the root) that name it.
    refs: u32,
}

/// A diagram being sifted.
struct Diagram {
    nodes: Vec<Node>,
    unique: HashMap<(u32, u32, u32), u32>,
    free: Vec<u32>,
    /// Nodes by test (some given back or another test's by now).
    of: Vec<Vec<u32>>,
    /// Tests from the top down.
    order: Vec<u32>,
    root: u32,
    live: usize,
}

impl Diagram {
    fn named(&mut self, n: u32) {
        self.nodes[n as usize].refs += 1;
    }

    /// One name of `n` less; what nothing names goes.
    fn unnamed(&mut self, n: u32) {
        let mut line = vec![n];
        while let Some(n) = line.pop() {
            let node = &mut self.nodes[n as usize];
            node.refs -= 1;
            if node.refs > 0 || node.var == NONE {
                continue;
            }
            let Node { var, lo, hi, .. } = *node;
            node.var = NONE;
            self.unique.remove(&(var, lo, hi));
            self.free.push(n);
            self.live -= 1;
            line.extend([lo, hi]);
        }
    }

    /// The node of that content, with a name more.
    fn make(&mut self, var: u32, lo: u32, hi: u32) -> u32 {
        if lo == hi {
            self.named(lo);
            return lo;
        }
        if let Some(&n) = self.unique.get(&(var, lo, hi)) {
            self.named(n);
            return n;
        }
        let node = Node { var, lo, hi, refs: 1 };
        let n = match self.free.pop() {
            Some(n) => {
                self.nodes[n as usize] = node;
                n
            }
            None => {
                self.nodes.push(node);
                (self.nodes.len() - 1) as u32
            }
        };
        self.unique.insert((var, lo, hi), n);
        self.of[var as usize].push(n);
        self.live += 1;
        self.named(lo);
        self.named(hi);
        n
    }

    /// The results of `n` by test `var`.
    fn split(&self, n: u32, var: u32) -> (u32, u32) {
        let node = &self.nodes[n as usize];
        if node.var == var { (node.lo, node.hi) } else { (n, n) }
    }

    /// The tests at places `at` and `at + 1` change places.
    fn swap(&mut self, at: usize) {
        let (x, y) = (self.order[at], self.order[at + 1]);
        self.order.swap(at, at + 1);
        for n in std::mem::take(&mut self.of[x as usize]) {
            let Node { var, lo, hi, .. } = self.nodes[n as usize];
            if var != x {
                continue;
            }
            let tests = |n: u32| self.nodes[n as usize].var == y;
            if !tests(lo) && !tests(hi) {
                self.of[x as usize].push(n);
                continue;
            }
            let ((a, b), (c, d)) = (self.split(lo, y), self.split(hi, y));
            let (low, high) = (self.make(x, a, c), self.make(x, b, d));
            self.unique.remove(&(x, lo, hi));
            let node = &mut self.nodes[n as usize];
            (node.var, node.lo, node.hi) = (y, low, high);
            self.unique.insert((y, low, high), n);
            self.of[y as usize].push(n);
            self.unnamed(lo);
            self.unnamed(hi);
        }
    }

    /// Each test to the place where the diagram is smallest.
    fn sift(&mut self) {
        for var in 0..self.order.len() as u32 {
            let last = self.order.len() - 1;
            let mut at = self.order.iter().position(|&v| v == var).unwrap_or(0);
            let (mut best, mut best_at) = (self.live, at);
            // (Not on through orders far worse than the best.)
            let most = 2 * best + 16;
            while at < last && self.live <= most {
                self.swap(at);
                at += 1;
                if self.live < best {
                    (best, best_at) = (self.live, at);
                }
            }
            while at > 0 && (at > best_at || self.live <= most) {
                at -= 1;
                self.swap(at);
                if self.live < best {
                    (best, best_at) = (self.live, at);
                }
            }
            while at < best_at {
                self.swap(at);
                at += 1;
            }
        }
    }
}

/// `nodes` (test, node if it does not hold, node if it does; the first two the
/// constants, each behind those it names; tests numbered from the top down)
/// with root the last, as another diagram of the same condition, in the same
/// form, its nodes as few as sifting makes them.
pub(super) fn smaller(nodes: &[(u32, u32, u32)]) -> Vec<(u32, u32, u32)> {
    let tests = nodes[2..].iter().map(|n| n.0 + 1).max().unwrap_or(0);
    let constant = Node { var: NONE, lo: FALSE, hi: FALSE, refs: 1 };
    let mut d = Diagram {
        nodes: vec![constant; 2],
        unique: HashMap::new(),
        free: Vec::new(),
        of: vec![Vec::new(); tests as usize],
        order: (0..tests).collect(),
        root: nodes.len() as u32 - 1,
        live: 0,
    };
    for &(var, lo, hi) in &nodes[2..] {
        d.make(var, lo, hi);
    }
    // (Made with a name each: the root keeps its own.)
    for n in 2..d.root {
        d.unnamed(n);
    }
    for _ in 0..4 {
        let before = d.live;
        d.sift();
        if d.live * 100 > before * 95 {
            break;
        }
    }
    // Each behind those it names.
    let mut out = vec![nodes[0], nodes[1]];
    let mut placed: HashMap<u32, u32> = HashMap::from([(FALSE, FALSE), (TRUE, TRUE)]);
    let mut line = vec![d.root];
    while let Some(&n) = line.last() {
        let Node { var, lo, hi, .. } = d.nodes[n as usize];
        if placed.contains_key(&n) {
            line.pop();
        } else if let (Some(&l), Some(&h)) = (placed.get(&lo), placed.get(&hi)) {
            placed.insert(n, out.len() as u32);
            out.push((var, l, h));
            line.pop();
        } else {
            line.extend([lo, hi]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The diagram of a condition over `tests` tests, all of them in order.
    fn diagram(tests: u32, f: &dyn Fn(u32) -> bool) -> Vec<(u32, u32, u32)> {
        let mut nodes = vec![(NONE, 0, 0), (NONE, 1, 1)];
        let mut unique = HashMap::new();
        fn part(
            at: u32,
            set: u32,
            tests: u32,
            f: &dyn Fn(u32) -> bool,
            nodes: &mut Vec<(u32, u32, u32)>,
            unique: &mut HashMap<(u32, u32, u32), u32>,
        ) -> u32 {
            if at == tests {
                return u32::from(f(set));
            }
            let lo = part(at + 1, set, tests, f, nodes, unique);
            let hi = part(at + 1, set | 1 << at, tests, f, nodes, unique);
            if lo == hi {
                return lo;
            }
            *unique.entry((at, lo, hi)).or_insert_with(|| {
                nodes.push((at, lo, hi));
                nodes.len() as u32 - 1
            })
        }
        part(0, 0, tests, f, &mut nodes, &mut unique);
        nodes
    }

    fn holds(nodes: &[(u32, u32, u32)], set: u32) -> bool {
        let mut n = nodes.len() as u32 - 1;
        while n > 1 {
            let (var, lo, hi) = nodes[n as usize];
            n = if set >> var & 1 != 0 { hi } else { lo };
        }
        n == TRUE
    }

    fn check(tests: u32, f: &dyn Fn(u32) -> bool) -> (usize, usize) {
        let was = diagram(tests, f);
        if was.len() == 2 {
            return (0, 0); // a constant
        }
        let is = smaller(&was);
        for set in 0..1u32 << tests {
            assert_eq!(holds(&is, set), f(set), "{set:b}");
        }
        for (n, &(_, lo, hi)) in is.iter().enumerate().skip(2) {
            assert!((lo as usize) < n && (hi as usize) < n && lo != hi);
        }
        assert!(is.len() <= was.len(), "{} of {}", is.len(), was.len());
        (was.len() - 2, is.len() - 2)
    }

    #[test]
    fn pairs_come_side_by_side() {
        for n in [2u32, 4, 6, 8] {
            let (was, is) = check(2 * n, &|set| set & set >> n & ((1 << n) - 1) != 0);
            assert!(was as u32 >= 1 << n, "{was}");
            assert_eq!(is as u32, 2 * n, "each test once");
        }
    }

    #[test]
    fn random_conditions_are_the_same_in_any_order() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for round in 0..300 {
            let tests = 1 + (round % 9) as u32;
            let mut table = vec![false; 1 << tests];
            // Noise, sparse noise, and sums of products.
            match round % 3 {
                0 => table.iter_mut().for_each(|t| *t = random() & 1 != 0),
                1 => table.iter_mut().for_each(|t| *t = random() & 15 == 0),
                _ => {
                    for _ in 0..5 {
                        let (care, want) = (random() as usize & random() as usize, random() as usize);
                        for (set, t) in table.iter_mut().enumerate() {
                            *t |= set & care == want & care & (table_mask(tests));
                        }
                    }
                }
            }
            check(tests, &|set| table[set as usize]);
        }
    }

    fn table_mask(tests: u32) -> usize {
        (1 << tests) - 1
    }
}
