//! How the title's pages lie (`VICTORY_PAGE_COUNT=1`; off by default): the
//! pages of 64 KiB it shows in its streaming space (by page-mapping copies),
//! by aligned groups of 2 MiB, and which of them a live texture record or a
//! buffer's reader names. A copy of that space on the card by groups would hold
//! whole groups; one by runs would hold runs: the line says how much each is.
//!
//! Counters only: nothing is decided by them. No host GPU, no lock: bits and
//! counts, and a walk over the runtime's book each ten seconds.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

pub const PAGE: u64 = 64 << 10;
/// The card's large page.
const GROUP: u64 = 2 << 20;
const PER_GROUP: u64 = GROUP / PAGE;
/// Title memory ends below this (`xmem`).
const TOP: u64 = 1 << 37;

/// A bit for each page (or group) of title memory.
struct Bits(Box<[AtomicU64]>);

impl Bits {
    fn new(n: u64) -> Bits {
        Bits((0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }

    fn get(&self, i: u64) -> bool {
        self.0.get((i / 64) as usize).is_some_and(|w| w.load(Relaxed) >> (i % 64) & 1 != 0)
    }

    fn set(&self, i: u64) {
        if let Some(w) = self.0.get((i / 64) as usize)
            && w.load(Relaxed) >> (i % 64) & 1 == 0
        {
            w.fetch_or(1 << (i % 64), Relaxed);
        }
    }

    /// `first` to `last`, a word at a time: a buffer may be of gigabytes.
    fn set_all(&self, first: u64, last: u64) {
        for word in first / 64..=last / 64 {
            let Some(w) = self.0.get(word as usize) else {
                return;
            };
            let from = first.saturating_sub(word * 64);
            let to = (last - word * 64).min(63);
            let bits = (u64::MAX << from) & (u64::MAX >> (63 - to));
            if w.load(Relaxed) & bits != bits {
                w.fetch_or(bits, Relaxed);
            }
        }
    }

    fn clear(&self, i: u64) {
        if let Some(w) = self.0.get((i / 64) as usize)
            && w.load(Relaxed) >> (i % 64) & 1 != 0
        {
            w.fetch_and(!(1 << (i % 64)), Relaxed);
        }
    }
}

/// Powers of two: how many of 1, 2-3, 4-7 ... 512 and more.
#[derive(Default, Clone, PartialEq, Eq, Debug)]
struct Sizes([u64; 10]);

impl Sizes {
    fn add(&mut self, n: u64) {
        if n > 0 {
            self.0[(n.ilog2() as usize).min(9)] += 1;
        }
    }

    fn text(&self) -> String {
        self.0.iter().map(u64::to_string).collect::<Vec<_>>().join("/")
    }
}

struct Calls {
    sizes: [AtomicU64; 10],
    /// Calls; ranges in them; pages mapped, unmapped; runs of pages mapped.
    n: [AtomicU64; 5],
}

/// A range shown (a view of the runtime's book).
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub at: u64,
    pub len: u64,
    /// The physical pages: which section, and which page of it is first.
    pub section: u64,
    pub first: u64,
}

pub struct Book {
    /// Groups a page-mapping copy ever mapped into.
    space: Bits,
    /// Pages a reader without a length began at (a root view), and pages a
    /// reader with one named, since they were mapped.
    began: Bits,
    named: Bits,
    /// Pages either kind named since the last line.
    lately: Bits,
    /// Changes of what a group shows, since the last line.
    changes: Box<[AtomicU32]>,
    calls: Calls,
}

impl Book {
    fn new() -> Book {
        Book {
            space: Bits::new(TOP / GROUP),
            began: Bits::new(TOP / PAGE),
            named: Bits::new(TOP / PAGE),
            lately: Bits::new(TOP / PAGE),
            changes: (0..TOP / GROUP).map(|_| AtomicU32::new(0)).collect(),
            calls: Calls { sizes: [const { AtomicU64::new(0) }; 10], n: [const { AtomicU64::new(0) }; 5] },
        }
    }

    /// Something reads a buffer at `at`, `len` bytes of it; 0 or 1: as far as
    /// it likes.
    fn asked(&self, at: u64, len: u64) {
        if at == 0 || at >= TOP {
            return;
        }
        let first = at / PAGE;
        if len <= 1 {
            self.began.set(first);
            self.lately.set(first);
            return;
        }
        let last = at.saturating_add(len - 1).min(TOP - 1) / PAGE;
        self.named.set_all(first, last);
        self.lately.set_all(first, last);
    }

    /// One call of the title's mapped the ranges `(to, from, bytes)`, in
    /// order; `from` 0 unmaps.
    fn copied(&self, ranges: &[(u64, u64, u64)]) {
        let n = &self.calls.n;
        n[0].fetch_add(1, Relaxed);
        n[1].fetch_add(ranges.len() as u64, Relaxed);
        let mut run: Option<(u64, u64)> = None;
        let end = |run: &mut Option<(u64, u64)>| {
            if let Some((from, to)) = run.take() {
                n[4].fetch_add(1, Relaxed);
                self.calls.sizes[(((to - from) / PAGE).max(1).ilog2() as usize).min(9)].fetch_add(1, Relaxed);
            }
        };
        for &(to, from, len) in ranges {
            let until = to.saturating_add(len).min(TOP);
            if len == 0 || to >= until {
                continue;
            }
            n[if from == 0 { 3 } else { 2 }].fetch_add(len / PAGE, Relaxed);
            for page in to / PAGE..until.div_ceil(PAGE) {
                // (Other memory from now on: its readers are other ones.)
                self.began.clear(page);
                self.named.clear(page);
            }
            for group in to / GROUP..until.div_ceil(GROUP) {
                self.changes[group as usize].fetch_add(1, Relaxed);
                if from != 0 {
                    self.space.set(group);
                }
            }
            match &mut run {
                Some(r) if from != 0 && r.1 == to => r.1 = until,
                _ => {
                    end(&mut run);
                    run = (from != 0).then_some((to, until));
                }
            }
        }
        end(&mut run);
    }

    /// What the book says of the views there are, and of the textures live
    /// records name (`[start, end)` each). Starts the next line's counts.
    fn line(&self, views: &[View], textures: &[(u64, u64)]) -> Count {
        let mut textured = HashMap::<u64, u32>::new();
        for &(start, end) in textures {
            if start < end && end <= TOP {
                for page in start / PAGE..end.div_ceil(PAGE) {
                    *textured.entry(page / PER_GROUP).or_default() |= 1 << (page % PER_GROUP);
                }
            }
        }
        let mut count = Count::default();
        let mut groups = HashMap::<u64, [u32; 2]>::new();
        let mut shown = HashMap::<(u64, u64), u64>::new();
        // Runs of pages one behind the other, of all, and of those no texture
        // covers: in addresses, and in physical pages as well.
        let mut runs = [Run::default(); 3];
        for view in views {
            for k in 0..view.len / PAGE {
                let page = view.at / PAGE + k;
                if !self.space.get(page / PER_GROUP) {
                    continue;
                }
                let physical = (view.section, view.first + k);
                let texture = textured.get(&(page / PER_GROUP)).is_some_and(|g| g >> (page % PER_GROUP) & 1 != 0);
                let buffer = self.named.get(page) || self.began.get(page);
                count.pages += 1;
                count.roles[usize::from(texture) | usize::from(buffer) << 1] += 1;
                count.began += u64::from(self.began.get(page) && !self.named.get(page));
                count.lately += u64::from(self.lately.get(page));
                *shown.entry(physical).or_default() += 1;
                let group = groups.entry(page / PER_GROUP).or_default();
                group[0] |= 1 << (page % PER_GROUP);
                if !texture {
                    group[1] |= 1 << (page % PER_GROUP);
                }
                count.buffer_groups.add_page(page, buffer);
                for (i, run) in runs.iter_mut().enumerate() {
                    if i > 0 && texture {
                        continue;
                    }
                    let next = run.len > 0
                        && page == run.page + 1
                        && (i < 2 || physical == (run.physical.0, run.physical.1 + 1));
                    if !next {
                        count.runs[i].add(run.len);
                        run.len = 0;
                    }
                    *run = Run { page, physical, len: run.len + 1 };
                }
            }
        }
        for (i, run) in runs.iter().enumerate() {
            count.runs[i].add(run.len);
        }
        count.twice = shown.values().filter(|n| **n > 1).map(|n| n - 1).sum();
        for (group, [all, plain]) in &groups {
            count.fill[0].add(u64::from(all.count_ones()));
            if *plain != 0 {
                count.fill[1].add(u64::from(plain.count_ones()));
                count.plain_pages += u64::from(plain.count_ones());
                if self.changes[*group as usize].load(Relaxed) > 0 {
                    count.plain_changed += 1;
                }
            }
        }
        for changes in &self.changes {
            let n = changes.swap(0, Relaxed);
            if n > 0 {
                count.changed += 1;
                count.changes += u64::from(n);
            }
        }
        for word in &self.lately.0 {
            word.store(0, Relaxed);
        }
        let take = |n: &AtomicU64| n.swap(0, Relaxed);
        count.calls = std::array::from_fn(|i| take(&self.calls.n[i]));
        count.call_runs = Sizes(std::array::from_fn(|i| take(&self.calls.sizes[i])));
        count
    }
}

#[derive(Clone, Copy, Default)]
struct Run {
    page: u64,
    physical: (u64, u64),
    len: u64,
}

/// Pages by group, for pages a buffer's reader names.
#[derive(Default, Debug, PartialEq, Eq)]
struct Groups(HashMap<u64, u32>);

impl Groups {
    fn add_page(&mut self, page: u64, there: bool) {
        if there {
            *self.0.entry(page / PER_GROUP).or_default() |= 1 << (page % PER_GROUP);
        }
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
struct Count {
    /// Pages shown in the streaming space, and of them shown more than once.
    pages: u64,
    twice: u64,
    /// Neither, a texture's, a buffer's, both.
    roles: [u64; 4],
    /// Named by readers without a length alone; by any since the last line.
    began: u64,
    lately: u64,
    /// Groups by how many of their pages are shown: all, and those with a page
    /// no texture covers by how many such pages.
    fill: [Sizes; 2],
    plain_pages: u64,
    plain_changed: u64,
    buffer_groups: Groups,
    /// Runs of pages: all; those no texture covers; those, one behind the
    /// other in physical memory as well.
    runs: [Sizes; 3],
    /// Groups that changed and how often, since the last line.
    changed: u64,
    changes: u64,
    /// [`Calls::n`], and the runs the calls mapped.
    calls: [u64; 5],
    call_runs: Sizes,
}

impl Count {
    /// Bytes of whole groups with a page of these over the pages' bytes, in
    /// hundredths.
    fn blown_up(groups: u64, pages: u64) -> u64 {
        (groups * PER_GROUP * 100).checked_div(pages).unwrap_or(0)
    }

    fn text(&self) -> String {
        let mb = |pages: u64| (pages * PAGE) >> 20;
        let groups = |s: &Sizes| s.0.iter().sum::<u64>();
        let buffer_pages: u64 = self.buffer_groups.0.values().map(|g| u64::from(g.count_ones())).sum();
        let buffer_groups = self.buffer_groups.0.len() as u64;
        let mut t = String::new();
        let _ = write!(
            t,
            "the title's streaming space by pages (VICTORY_PAGE_COUNT=1): {} pages shown ({} MB; {} of them of a physical page shown elsewhere \
             there too): {} under a live texture record alone, {} read as a buffer alone, {} both, {} neither; {} read by views without a length \
             alone, {} asked for since the last line; groups of 2 MiB with a page shown: {}, by pages shown in them (1, 2-3, 4-7, 8-15, 16-31, 32) \
             {}; ",
            self.pages,
            mb(self.pages),
            self.twice,
            self.roles[1],
            self.roles[2],
            self.roles[3],
            self.roles[0],
            self.began,
            self.lately,
            groups(&self.fill[0]),
            Sizes::text(&self.fill[0]),
        );
        let _ = write!(
            t,
            "whole groups would hold: with a page read as a buffer {} groups, {} MB for {} MB of such pages (x{:.2}); with a page no texture \
             covers {} groups, {} MB for {} MB (x{:.2}), by such pages in them {}; of those groups {} changed since the last line; ",
            buffer_groups,
            mb(buffer_groups * PER_GROUP),
            mb(buffer_pages),
            Self::blown_up(buffer_groups, buffer_pages) as f64 / 100.0,
            groups(&self.fill[1]),
            mb(groups(&self.fill[1]) * PER_GROUP),
            mb(self.plain_pages),
            Self::blown_up(groups(&self.fill[1]), self.plain_pages) as f64 / 100.0,
            Sizes::text(&self.fill[1]),
            self.plain_changed,
        );
        let _ = write!(
            t,
            "runs of pages shown, by length (1, 2-3 ... 512 and more): {} ({}); of pages no texture covers {} ({}); those in one run of physical \
             pages {} ({}); since the last line: {} groups changed {} times, {} mapping calls of {} ranges, {} pages mapped in {} runs ({}), {} \
             unmapped",
            groups(&self.runs[0]),
            self.runs[0].text(),
            groups(&self.runs[1]),
            self.runs[1].text(),
            groups(&self.runs[2]),
            self.runs[2].text(),
            self.changed,
            self.changes,
            self.calls[0],
            self.calls[1],
            self.calls[2],
            self.calls[4],
            self.call_runs.text(),
            self.calls[3],
        );
        t
    }
}

/// The book, if the switch is on.
fn book() -> Option<&'static Book> {
    static BOOK: OnceLock<Option<Book>> = OnceLock::new();
    BOOK.get_or_init(|| std::env::var_os("VICTORY_PAGE_COUNT").is_some_and(|v| v == "1").then(Book::new)).as_ref()
}

/// Whether it counts.
pub fn on() -> bool {
    book().is_some()
}

/// A reader of a buffer ([`Book::asked`]).
#[inline]
pub(crate) fn asked(at: u64, len: u64) {
    if let Some(book) = book() {
        book.asked(at, len);
    }
}

/// A page-mapping copy ([`Book::copied`]).
pub fn copied(ranges: &[(u64, u64, u64)]) {
    if let Some(book) = book() {
        book.copied(ranges);
    }
}

/// The line for the log: `views` are the runtime's, in order of address.
pub fn line(views: &[View]) -> Option<String> {
    #[cfg(windows)]
    let textures = crate::descriptor::host::placed_ranges();
    #[cfg(not(windows))]
    let textures = Vec::new();
    Some(book()?.line(views, &textures).text())
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: u64 = 0x7_0000_0000;

    fn view(page: u64, pages: u64, first: u64) -> View {
        View { at: AT + page * PAGE, len: pages * PAGE, section: 1, first }
    }

    fn mapped(book: &Book, page: u64, pages: u64) {
        book.copied(&[(AT + page * PAGE, 0xe_0000_0000, pages * PAGE)]);
    }

    #[test]
    fn a_whole_group_and_a_lone_page() {
        let book = Book::new();
        mapped(&book, 0, 32);
        mapped(&book, 40, 1);
        book.asked(AT + 40 * PAGE + 100, 1);
        let c = book.line(&[view(0, 32, 0), view(40, 1, 99)], &[(AT, AT + 32 * PAGE)]);
        assert_eq!((c.pages, c.roles, c.began, c.lately), (33, [0, 32, 1, 0], 1, 1));
        assert_eq!(c.fill[0].0[..6], [1, 0, 0, 0, 0, 1], "one group with one page, one with 32");
        assert_eq!((c.plain_pages, c.fill[1].0[0]), (1, 1), "a texture covers the whole group");
        assert_eq!(c.buffer_groups.0, HashMap::from([(AT / GROUP + 1, 1 << 8)]));
        assert_eq!(Count::blown_up(1, 1), 3200);
        let text = c.text();
        assert!(text.contains("1 groups, 2 MB for 0 MB of such pages (x32.00)"), "{text}");
    }

    #[test]
    fn pages_outside_the_streaming_space_are_left_out() {
        let book = Book::new();
        mapped(&book, 0, 1);
        // The pool: one long view nothing maps into by copies.
        let c = book.line(&[view(0, 1, 0), View { at: 0xe_0000_0000, len: 1 << 30, section: 1, first: 0 }], &[]);
        assert_eq!((c.pages, c.twice), (1, 0));
    }

    #[test]
    fn readers_are_forgotten_when_the_pages_change() {
        let book = Book::new();
        mapped(&book, 0, 4);
        book.asked(AT, 3 * PAGE);
        assert_eq!(book.line(&[view(0, 4, 0)], &[]).roles, [1, 0, 3, 0]);
        book.copied(&[(AT + PAGE, 0, PAGE)]);
        mapped(&book, 1, 1);
        let c = book.line(&[view(0, 4, 0)], &[]);
        assert_eq!(c.roles, [2, 0, 2, 0]);
        assert_eq!(c.lately, 0, "asked for before the last line");
        assert_eq!((c.calls[2], c.calls[3], c.changed, c.changes), (1, 1, 1, 2));
        assert_eq!(book.line(&[], &[]).calls, [0; 5], "a line starts the counts anew");
    }

    #[test]
    fn runs_end_where_addresses_or_physical_pages_do() {
        let book = Book::new();
        mapped(&book, 0, 64);
        // 3 + 5 pages side by side, the second of other physical pages; then
        // a gap of one page that a texture covers and 2 pages.
        let views = [view(0, 3, 10), view(3, 5, 20), view(8, 1, 25), view(9, 2, 26)];
        let c = book.line(&views, &[(AT + 8 * PAGE, AT + 9 * PAGE)]);
        assert_eq!(c.runs[0].0[3], 1, "11 pages in one run of addresses");
        assert_eq!((c.runs[1].0[3], c.runs[1].0[1]), (1, 1), "8, and 2 behind the texture's page");
        assert_eq!((c.runs[2].0[1], c.runs[2].0[2]), (2, 1), "3, 5 and 2 pages of physical memory");
    }

    #[test]
    fn a_physical_page_at_two_addresses_is_said() {
        let book = Book::new();
        mapped(&book, 0, 2);
        assert_eq!(book.line(&[view(0, 1, 7), view(1, 1, 7)], &[]).twice, 1);
    }

    #[test]
    fn a_calls_ranges_join_where_they_touch() {
        let book = Book::new();
        book.copied(&[(AT, 1, 2 * PAGE), (AT + 2 * PAGE, 1, 2 * PAGE), (AT + 8 * PAGE, 0, PAGE), (AT + 9 * PAGE, 1, PAGE)]);
        let c = book.line(&[], &[]);
        assert_eq!(c.calls, [1, 4, 5, 1, 2]);
        assert_eq!(c.call_runs.0[..3], [1, 0, 1]);
    }

    #[test]
    fn addresses_past_the_end_are_passed_over() {
        let book = Book::new();
        book.asked(0, 1);
        book.asked(u64::MAX, 1);
        book.asked(TOP - 1, u64::MAX);
        assert!(book.named.get(TOP / PAGE - 1));
        book.copied(&[(TOP, 1, PAGE), (TOP - PAGE, 1, 4 * PAGE), (u64::MAX - 5, 1, PAGE)]);
        assert!(!book.named.get(TOP / PAGE - 1), "other memory from now on");
        let _ = book.line(&[], &[(TOP - PAGE, TOP + PAGE)]).text();
    }
}

#[cfg(test)]
mod review;
