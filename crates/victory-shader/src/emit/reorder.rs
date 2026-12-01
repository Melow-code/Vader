//! A lane condition over its tests in another order.
//!
//! `structure` keeps conditions as decision diagrams over tests in the order
//! the program makes them, and the lowering emits boolean operations for each node.
//! How many nodes a condition has hangs on that order: `a1 & b1 | a2 & b2 | ..`
//! of eight pairs has 510 of them with all `a`s first and 16 with each `a` beside its `b`,
//! and the 65,919 of a program that ANDs and ORs eight such into EXEC come to
//! some thirty. A condition that came out large is put in a better order
//! by sifting (Rudell 1993): each test is moved through the order, by swaps
//! of neighbours, and left where the diagram is smallest.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;

use crate::structure::Fx;

/// The constants, as nodes.
pub(super) const FALSE: u32 = 0;
pub(super) const TRUE: u32 = 1;

/// How many nodes are looked at for one large condition (1 to 2 s of it; eight
/// pairs in a program, 65,919 nodes, take 5 million).
pub(super) const BUDGET: u64 = 1 << 23;

/// How often it is given that again: whenever it has shrunk by a 16th.
const AGAIN: u32 = 15;

/// And for all of one lowering that come out too large still (those that do not
/// are used: one the program has many of must not be what refuses it).
pub(super) const BUDGET_IN_ALL: u64 = 4 * BUDGET;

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
    unique: HashMap<(u32, u32, u32), u32, BuildHasherDefault<Fx>>,
    free: Vec<u32>,
    /// Nodes by test (some given back or another test's by now).
    of: Vec<Vec<u32>>,
    /// Tests from the top down.
    order: Vec<u32>,
    root: u32,
    live: usize,
    /// Nodes looked at, and at how many the looking ends.
    looked: u64,
    until: u64,
    /// What it was given to look at, and how often it may be given that again.
    given: u64,
    again: u32,
    /// How many nodes it had when it was given that last.
    had: usize,
}

impl Diagram {
    fn named(&mut self, n: u32) {
        self.nodes[n as usize].refs += 1;
    }

    /// One name of `n` less; what nothing names goes.
    fn unnamed(&mut self, n: u32) {
        let mut line = vec![n];
        while let Some(n) = line.pop() {
            self.looked += 1;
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
        self.looked += 1;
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
            self.looked += 1;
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

    /// Each test to the place where the diagram is smallest, as long as there
    /// is budget for looking (a test on its way is brought to the best place
    /// found, which costs at most what the way there did).
    fn sift(&mut self) {
        for var in 0..self.order.len() as u32 {
            // (Looking that pays goes on: a condition that shrinks gets there.)
            if self.again > 0 && self.live * 16 <= self.had * 15 {
                (self.had, self.again) = (self.live, self.again - 1);
                self.until = self.looked.saturating_add(self.given);
            }
            if self.looked >= self.until {
                return;
            }
            let last = self.order.len() - 1;
            let mut at = self.order.iter().position(|&v| v == var).unwrap_or(0);
            let (mut best, mut best_at) = (self.live, at);
            // (Not on through orders far worse than the best.)
            let most = 2 * best + 16;
            while at < last && self.live <= most && self.looked < self.until {
                self.swap(at);
                at += 1;
                if self.live < best {
                    (best, best_at) = (self.live, at);
                }
            }
            while at > 0 && (at > best_at || self.live <= most && self.looked < self.until) {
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
///
/// `budget`: how many nodes may be looked at for it, again whenever it has shrunk
/// by a 16th ([`AGAIN`] times at most), less what were (counted,
/// not timed: the same condition comes out the same on every machine). A
/// condition no order helps costs a pass over all its nodes for every place of
/// every test. One that is far past `most` after a round over all its tests is
/// left at that.
pub(super) fn smaller(nodes: &[(u32, u32, u32)], most: usize, budget: &mut u64) -> Vec<(u32, u32, u32)> {
    let tests = nodes[2..].iter().map(|n| n.0 + 1).max().unwrap_or(0);
    let constant = Node { var: NONE, lo: FALSE, hi: FALSE, refs: 1 };
    let mut d = Diagram {
        nodes: vec![constant; 2],
        unique: HashMap::default(),
        free: Vec::new(),
        of: vec![Vec::new(); tests as usize],
        order: (0..tests).collect(),
        root: nodes.len() as u32 - 1,
        live: 0,
        looked: 0,
        until: *budget,
        given: *budget,
        again: AGAIN,
        had: 0,
    };
    for &(var, lo, hi) in &nodes[2..] {
        d.make(var, lo, hi);
    }
    // (Made with a name each: the root keeps its own.)
    for n in 2..d.root {
        d.unnamed(n);
    }
    d.had = d.live;
    for _ in 0..4 {
        let before = d.live;
        d.sift();
        if d.live * 100 > before * 95 || d.live > 4 * most || d.looked >= d.until {
            break;
        }
    }
    *budget = budget.saturating_sub(d.looked);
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
        let is = smaller(&was, 16_384, &mut BUDGET.clone());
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

    /// Both sides of the budget: with what it takes the pairs come side by
    /// side, with far less not; with none the condition is as it was. Whatever
    /// the budget, it is the same condition, the same every time, and what is
    /// looked at is the budget and the way back at most.
    #[test]
    fn a_condition_is_sifted_as_far_as_the_budget_goes() {
        let f = |set: u32| set & set >> 8 & 0xFF != 0;
        let was = diagram(16, &f);
        let sifted = |budget: u64| {
            let mut left = budget;
            let is = smaller(&was, 16_384, &mut left);
            let mut again = budget;
            assert_eq!((&is, left), (&smaller(&was, 16_384, &mut again), again));
            for set in 0..1u32 << 16 {
                assert_eq!(holds(&is, set), f(set), "{budget}: {set:b}");
            }
            (is.len() - 2, budget - left)
        };
        let (least, takes) = sifted(BUDGET);
        assert_eq!(least, 16);
        assert!(takes < BUDGET / 64, "{takes}");
        assert_eq!(sifted(takes), (16, takes), "with exactly that");
        assert_eq!(sifted(0).0, was.len() - 2, "with none");
        let (some, all) = sifted(takes / 8);
        assert!(some > 16 && all == takes / 8, "{some} with an eighth of it");
        // (Far past the bound after a round: left at that, though there is budget.)
        let round = |most: usize| {
            let mut left = BUDGET;
            smaller(&was, most, &mut left);
            BUDGET - left
        };
        assert!(round(1) < round(16_384), "{} and {}", round(1), round(16_384));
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

/// Review: structural checks, large random inputs, and the cost of bad ones.
#[cfg(test)]
mod review {
    use super::*;

    type D = Vec<(u32, u32, u32)>;

    /// The diagram of `f` over states from the top down (`None`: a state is not split on).
    fn layered<S: std::hash::Hash + Eq + Clone>(tests: u32, start: S, step: &dyn Fn(u32, &S, bool) -> S, end: &dyn Fn(&S) -> bool) -> D {
        struct B<'a, S> {
            nodes: D,
            unique: HashMap<(u32, u32, u32), u32>,
            memo: HashMap<(u32, S), u32>,
            step: &'a dyn Fn(u32, &S, bool) -> S,
            end: &'a dyn Fn(&S) -> bool,
            tests: u32,
        }
        fn go<S: std::hash::Hash + Eq + Clone>(b: &mut B<S>, at: u32, s: S) -> u32 {
            if at == b.tests {
                return u32::from((b.end)(&s));
            }
            if let Some(&n) = b.memo.get(&(at, s.clone())) {
                return n;
            }
            let (l, h) = ((b.step)(at, &s, false), (b.step)(at, &s, true));
            let (lo, hi) = (go(b, at + 1, l), go(b, at + 1, h));
            let n = if lo == hi {
                lo
            } else if let Some(&n) = b.unique.get(&(at, lo, hi)) {
                n
            } else {
                b.nodes.push((at, lo, hi));
                let n = b.nodes.len() as u32 - 1;
                b.unique.insert((at, lo, hi), n);
                n
            };
            b.memo.insert((at, s), n);
            n
        }
        let mut b = B { nodes: vec![(NONE, 0, 0), (NONE, 1, 1)], unique: HashMap::new(), memo: HashMap::new(), step, end, tests };
        go(&mut b, 0, start);
        b.nodes
    }

    fn holds(nodes: &D, set: u64) -> bool {
        let mut n = nodes.len() as u32 - 1;
        while n > 1 {
            let (var, lo, hi) = nodes[n as usize];
            n = if set >> var & 1 != 0 { hi } else { lo };
        }
        n == TRUE
    }

    fn rnd(x: &mut u64) -> u64 {
        *x ^= *x << 13;
        *x ^= *x >> 7;
        *x ^= *x << 17;
        *x
    }

    fn same(what: &str, was: &D, tests: u32) {
        let t = std::time::Instant::now();
        let mut left = BUDGET;
        let is = smaller(was, 16_384, &mut left);
        let time = t.elapsed();
        let mut again = BUDGET;
        assert_eq!((is.clone(), left), (smaller(was, 16_384, &mut again), again), "{what}: twice the same");
        let mut x = 0x1234_5678_9ABC_DEF1;
        for _ in 0..20_000 {
            let set = rnd(&mut x);
            assert_eq!(holds(&is, set), holds(was, set), "{what} {set:x}");
        }
        // Reduced: no two alike, none with one result, every one reached.
        let mut seen = std::collections::HashSet::new();
        let mut named = vec![false; is.len()];
        for (n, &(v, lo, hi)) in is.iter().enumerate().skip(2) {
            assert!(v < tests && lo != hi && (lo as usize) < n && (hi as usize) < n && seen.insert((v, lo, hi)));
            named[lo as usize] = true;
            named[hi as usize] = true;
        }
        assert!(named[2..is.len() - 1].iter().all(|&n| n));
        println!("REVIEW-REORDER {what}: {} -> {} in {time:?}, {} looked at", was.len() - 2, is.len() - 2, BUDGET - left);
    }

    /// Each test once or more in a random expression of 40 steps, tables of 16 tests.
    #[test]
    fn random_expressions_keep_their_meaning() {
        let mut x = 0xDEAD_BEEF_CAFE_0001u64;
        for round in 0..40 {
            let tests = 8 + (rnd(&mut x) % 9) as u32;
            let size = 1usize << tests;
            let mut f = vec![false; size];
            for _ in 0..4 + rnd(&mut x) % 40 {
                let (a, b, c) = (rnd(&mut x) % u64::from(tests), rnd(&mut x) % u64::from(tests), rnd(&mut x) % 5);
                for (set, f) in f.iter_mut().enumerate() {
                    let (p, q) = (set >> a & 1 != 0, set >> b & 1 != 0);
                    *f = match c {
                        0 => *f | p & q,
                        1 => *f ^ (p & !q),
                        2 => *f & (p | q),
                        3 => if p { q } else { *f },
                        _ => *f ^ p,
                    };
                }
            }
            let was = layered(tests, 0usize, &|at, s, b| s | usize::from(b) << at, &|s| f[*s]);
            if was.len() > 2 {
                same(&format!("expression {round}"), &was, tests);
            }
        }
    }

    // (minutes unoptimised)
    #[test]
    #[ignore]
    fn what_bad_conditions_cost() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        // noise
        for tests in [14u32, 18, 20] {
            let table: Vec<bool> = (0..1usize << tests).map(|_| rnd(&mut x) & 1 != 0).collect();
            same(&format!("noise {tests}"), &layered(tests, 0usize, &|at, s, b| s | usize::from(b) << at, &|s| table[*s]), tests);
        }
        // weights against a sum: no order helps
        for (tests, most) in [(16u32, 60_000u64), (24, 4000), (32, 800), (48, 300), (60, 200), (60, 700)] {
            let w: Vec<u64> = (0..tests).map(|_| 1 + rnd(&mut x) % most).collect();
            let half = w.iter().sum::<u64>() / 2;
            same(&format!("weights {tests} {most}"), &layered(tests, 0u64, &|at, s, b| s + if b { w[at as usize] } else { 0 }, &|s| *s > half), tests);
        }
        // pairs, first ones first
        for n in [8u32, 12, 16] {
            let was = layered(2 * n, (0u32, false), &|at, s, b| if at < n { (s.0 | u32::from(b) << at, s.1) } else { (s.0 & !(1 << (at - n)), s.1 | (b && s.0 >> (at - n) & 1 != 0)) }, &|s| s.1);
            same(&format!("pairs {n}"), &was, 2 * n);
        }
    }

    /// Conditions that shrink all the while take more looking than one that does not is given
    /// (10 and 20 million): they get there all the same, as they did before there was a budget.
    #[test]
    fn looking_that_pays_goes_on() {
        // `a < b`, all of `a` first: the largest that is put in order at all, and one less.
        for n in [16u32, 17] {
            let step = |at: u32, s: &(u32, bool), b: bool| {
                if at < n {
                    return (s.0 | u32::from(b) << at, s.1);
                }
                let (bit, a) = (1 << (at - n), s.0 >> (at - n) & 1 != 0);
                (s.0 & !bit, if a == b { s.1 } else { b })
            };
            let was = layered(2 * n, (0u32, false), &step, &|s| s.1);
            let is = smaller(&was, 16_384, &mut BUDGET.clone());
            assert!(is.len() < 100, "{} of {}", is.len(), was.len());
            let mut x = 0x1234_5678_9ABC_DEF1;
            for _ in 0..20_000 {
                let set = rnd(&mut x);
                assert_eq!(holds(&is, set), holds(&was, set), "{set:x}");
            }
        }
    }
}
