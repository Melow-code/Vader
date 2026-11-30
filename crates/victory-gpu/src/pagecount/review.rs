//! Reviewer's tests: the counters against a plain model, and what they cost.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::*;

/// Small numbers, the same each run.
struct Draws(u64);

impl Draws {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Pages mapped, unmapped, mapped anew and read at random: every number the
/// line says is the one a plain model of sets says.
#[test]
fn a_plain_model_says_the_same() {
    const PAGES: u64 = 400;
    const BASE: u64 = 0x7_0030_0000; // not at a group's start
    let base = BASE / PAGE;
    for seed in 1..40u64 {
        let mut draws = Draws(seed * 0x9e37_79b9);
        let book = Book::new();
        let mut shown = BTreeMap::<u64, (u64, u64)>::new();
        let (mut began, mut named, mut lately) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
        let mut space = BTreeSet::new();
        for _line in 0..3 {
            let (mut calls, mut changes) = ([0u64; 4], BTreeMap::<u64, u64>::new());
            let mut call_runs = [0u64; 10];
            for _ in 0..60 {
                if draws.below(3) == 0 {
                    let at = BASE + draws.below(PAGES * PAGE);
                    let len = match draws.below(3) {
                        0 => draws.below(2),
                        1 => 2 + draws.below(PAGE),
                        _ => 2 + draws.below(90 * PAGE),
                    };
                    book.asked(at, len);
                    let last = if len <= 1 { at / PAGE } else { (at + len - 1) / PAGE };
                    for page in at / PAGE..=last {
                        if len <= 1 { began.insert(page) } else { named.insert(page) };
                        lately.insert(page);
                    }
                    continue;
                }
                let mut ranges = Vec::new();
                let mut mapped = Vec::<(u64, u64)>::new();
                for _ in 0..1 + draws.below(6) {
                    let to = base + draws.below(PAGES);
                    let pages = 1 + draws.below(70);
                    let from = (draws.below(3) != 0).then(|| 0xe_0000 + draws.below(2000));
                    ranges.push((to * PAGE, from.unwrap_or(0) * PAGE, pages * PAGE));
                    calls[if from.is_some() { 2 } else { 3 }] += pages;
                    for k in 0..pages {
                        began.remove(&(to + k));
                        named.remove(&(to + k));
                        match from {
                            Some(from) => shown.insert(to + k, (9, from + k)),
                            None => shown.remove(&(to + k)),
                        };
                    }
                    for group in to / 32..=(to + pages - 1) / 32 {
                        *changes.entry(group).or_default() += 1;
                        if from.is_some() {
                            space.insert(group);
                        }
                    }
                    match (mapped.last_mut(), from) {
                        (Some(r), Some(_)) if r.0 + r.1 == to && r.1 > 0 => r.1 += pages,
                        (_, Some(_)) => mapped.push((to, pages)),
                        // (an unmapping between ends a run)
                        (_, None) => mapped.push((0, 0)),
                    }
                }
                calls[0] += 1;
                calls[1] += ranges.len() as u64;
                for r in mapped.iter().filter(|r| r.1 > 0) {
                    call_runs[(r.1.ilog2() as usize).min(9)] += 1;
                }
                book.copied(&ranges);
            }
            // The runtime's views: cut at random.
            let mut views = Vec::<View>::new();
            for (&page, &(section, first)) in &shown {
                match views.last_mut() {
                    Some(v)
                        if v.at / PAGE + v.len / PAGE == page
                            && v.first + v.len / PAGE == first
                            && draws.below(4) != 0 =>
                    {
                        v.len += PAGE;
                    }
                    _ => views.push(View { at: page * PAGE, len: PAGE, section, first }),
                }
            }
            let textures: Vec<(u64, u64)> = (0..20)
                .map(|_| {
                    let start = BASE + draws.below(PAGES * PAGE);
                    (start, start + 1 + draws.below(8 * PAGE))
                })
                .collect();
            let textured: BTreeSet<u64> = textures.iter().flat_map(|&(a, b)| a / PAGE..=(b - 1) / PAGE).collect();

            let there: BTreeMap<u64, (u64, u64)> =
                shown.iter().filter(|(p, _)| space.contains(&(*p / 32))).map(|(p, s)| (*p, *s)).collect();
            let c = book.line(&views, &textures);
            let buffer = |p: &u64| began.contains(p) || named.contains(p);
            let mut roles = [0u64; 4];
            for p in there.keys() {
                roles[usize::from(textured.contains(p)) + 2 * usize::from(buffer(p))] += 1;
            }
            assert_eq!((c.pages, c.roles), (there.len() as u64, roles), "seed {seed}");
            assert_eq!(c.began, there.keys().filter(|p| began.contains(p) && !named.contains(p)).count() as u64);
            assert_eq!(c.lately, there.keys().filter(|p| lately.contains(p)).count() as u64);
            let physical: BTreeSet<_> = there.values().collect();
            assert_eq!(c.twice, (there.len() - physical.len()) as u64);
            let plain: Vec<u64> = there.keys().copied().filter(|p| !textured.contains(p)).collect();
            let all: Vec<u64> = there.keys().copied().collect();
            for (i, pages) in [&all, &plain].into_iter().enumerate() {
                let mut groups = BTreeMap::<u64, u64>::new();
                for p in pages {
                    *groups.entry(p / 32).or_default() += 1;
                }
                let mut sizes = Sizes::default();
                groups.values().for_each(|n| sizes.add(*n));
                assert_eq!(c.fill[i], sizes, "seed {seed}");
            }
            assert_eq!(c.plain_pages, plain.len() as u64);
            let plain_groups: BTreeSet<u64> = plain.iter().map(|p| p / 32).collect();
            assert_eq!(c.plain_changed, plain_groups.iter().filter(|g| changes.contains_key(g)).count() as u64);
            for (i, pages) in [&all, &plain, &plain].into_iter().enumerate() {
                let mut sizes = Sizes::default();
                let mut run = 0;
                for (k, p) in pages.iter().enumerate() {
                    let goes_on = k > 0
                        && pages[k - 1] + 1 == *p
                        && (i < 2 || (there[&pages[k - 1]].0, there[&pages[k - 1]].1 + 1) == there[p]);
                    if !goes_on {
                        sizes.add(std::mem::take(&mut run));
                    }
                    run += 1;
                }
                sizes.add(run);
                assert_eq!(c.runs[i], sizes, "seed {seed}");
            }
            let read: BTreeSet<u64> = there.keys().copied().filter(buffer).collect();
            assert_eq!(c.buffer_groups.0.values().map(|g| u64::from(g.count_ones())).sum::<u64>(), read.len() as u64);
            assert_eq!((c.changed, c.changes), (changes.len() as u64, changes.values().sum()));
            assert_eq!(c.calls[..4], calls);
            assert_eq!((c.calls[4], c.call_runs.0), (call_runs.iter().sum(), call_runs));
            assert!(!c.text().is_empty());
            lately.clear();
        }
    }
}

/// Threads that read and map while a line is made: nothing is lost that no
/// line took, nothing panics.
#[test]
fn several_threads_lose_no_count() {
    let book = Book::new();
    let at = 0x7_0000_0000u64;
    let mut changes = 0;
    let mut pages = 0;
    std::thread::scope(|s| {
        for t in 0..4u64 {
            let book = &book;
            s.spawn(move || {
                for k in 0..2000u64 {
                    book.copied(&[(at + (t * 32 + k % 32) * PAGE, 0xe_0000_0000, PAGE)]);
                    book.asked(at + (k % 128) * PAGE, 2 * PAGE);
                }
            });
        }
        for _ in 0..20 {
            let c = book.line(&[View { at, len: 128 * PAGE, section: 1, first: 0 }], &[]);
            changes += c.changes;
            pages += c.calls[2];
        }
    });
    let c = book.line(&[], &[]);
    assert_eq!((changes + c.changes, pages + c.calls[2]), (8000, 8000));
}

/// A buffer of 8 GB named again and again (each view of it, each frame) must
/// not cost as many steps as it has pages.
#[test]
fn a_long_buffer_is_named_in_few_steps() {
    let book = Book::new();
    let (at, len) = (0x7_0000_0000u64 + 5 * PAGE, (8u64 << 30) - 11 * PAGE);
    book.asked(at, len);
    assert!(!book.named.get(at / PAGE - 1) && book.named.get(at / PAGE));
    let last = (at + len - 1) / PAGE;
    assert!(book.named.get(last) && !book.named.get(last + 1) && !book.lately.get(last + 1));
    assert!((at / PAGE..=last).all(|p| book.named.get(p) && book.lately.get(p)));
    let (mut one, mut long) = (u128::MAX, u128::MAX);
    for _ in 0..20 {
        let t = Instant::now();
        for _ in 0..100 {
            book.asked(std::hint::black_box(at), std::hint::black_box(2));
        }
        one = one.min(t.elapsed().as_nanos() / 100);
        let t = Instant::now();
        book.asked(std::hint::black_box(at), std::hint::black_box(len));
        long = long.min(t.elapsed().as_nanos());
    }
    println!("one page {one} ns, 8 GB {long} ns");
    // (4.4 ms a page at a time in an unoptimized build, 0.1 a word at a time.)
    assert!(long < 1_000_000, "8 GB named in {long} ns, one page in {one} ns");
}

/// What it costs at the title's size (`--nocapture` prints it).
#[test]
fn cost_at_the_titles_size() {
    let book = Book::new();
    let at = 0x7_0000_0000u64;
    let mut draws = Draws(77);
    let ranges: Vec<(u64, u64, u64)> = (0..40_000).map(|_| (at + draws.below(60_000) * PAGE, 0xe_0000_0000, PAGE)).collect();
    book.copied(&[(at, 0xe_0000_0000, 60_000 * PAGE)]);
    let t = Instant::now();
    book.copied(&ranges);
    let copied = t.elapsed();
    let asks: Vec<(u64, u64)> = (0..8_000).map(|_| (at + draws.below(60_000) * PAGE, draws.below(4 * PAGE))).collect();
    let t = Instant::now();
    asks.iter().for_each(|&(a, l)| book.asked(a, l));
    let asked = t.elapsed();
    let views: Vec<View> = (0..60_000).map(|k| View { at: at + k * PAGE, len: PAGE, section: 1, first: draws.below(1 << 18) }).collect();
    let textures: Vec<(u64, u64)> = (0..8_000).map(|_| { let s = at + draws.below(60_000) * PAGE; (s, s + 5 * PAGE) }).collect();
    let t = Instant::now();
    let c = book.line(&views, &textures);
    let line = t.elapsed();
    println!("40000 changes {copied:?}, 8000 asks {asked:?}, the line {line:?} ({} pages)", c.pages);
    assert_eq!(c.pages, 60_000);
}
