//! What goes to the card at a release point.
//!
//! Forced by the title: it rewrites a few pages of a large range (a glyph
//! atlas, a ring of constants) and submits. Copying the whole range each
//! time is what the old runtime's mirrors and compares grew from. Here the
//! kernel's write watch says which pages changed, and that answer is kept
//! in one small book so that two resources sharing a page both see it
//! (asking the kernel resets its answer; asking twice would lose a write).
//!
//! A range the kernel does not watch (a view of physical pages) is copied
//! whole each time it is named, and [`Tally::unproven`] counts those
//! bytes. That number, and nothing else, says when such ranges need a
//! better proof.

use std::collections::BTreeMap;

use super::Span;

/// The kernel's page, the unit of its write watch.
pub const PAGE: u64 = 4096;

/// A point in the order of the kernel's answers. A resource remembers the
/// stamp of its last copy; pages stamped later changed since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Stamp(u64);

/// Pages the kernel reported written, with the stamp of the report.
#[derive(Debug, Default)]
pub struct DirtyBook {
    now: u64,
    pages: BTreeMap<u64, u64>,
}

impl DirtyBook {
    /// The kernel reported these pages (their addresses) written since it
    /// was last asked. Returns the stamp that includes them.
    pub fn note(&mut self, written: impl IntoIterator<Item = u64>) -> Stamp {
        self.now += 1;
        for address in written {
            self.pages.insert(address / PAGE, self.now);
        }
        Stamp(self.now)
    }

    pub fn now(&self) -> Stamp {
        Stamp(self.now)
    }

    /// The bytes of `span` in pages written after `since`, joined.
    pub fn changed_since(&self, span: Span, since: Stamp) -> Vec<Span> {
        let mut spans: Vec<Span> = Vec::new();
        if span.is_empty() {
            return spans;
        }
        let (first, last) = (span.start / PAGE, (span.end() - 1) / PAGE);
        for (&page, _) in self.pages.range(first..=last).filter(|&(_, &stamp)| stamp > since.0) {
            let Some(piece) = Span::new(page * PAGE, PAGE).clip(span) else {
                continue;
            };
            match spans.last_mut() {
                Some(previous) if previous.end() == piece.start => previous.len += piece.len,
                _ => spans.push(piece),
            }
        }
        spans
    }

    /// Forgets pages every reader has copied (`oldest`: the oldest stamp a
    /// live resource still remembers), so the book stays small.
    pub fn forget_through(&mut self, oldest: Stamp) {
        self.pages.retain(|_, stamp| *stamp > oldest.0);
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }
}

/// Bytes at release points, since the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Tally {
    /// Bytes of the ranges submissions named.
    pub named: u64,
    /// Bytes copied to the card.
    pub copied: u64,
    /// Of those, bytes copied whole because nothing said what changed.
    pub unproven: u64,
}

/// What is known about a range when it is released.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Known {
    /// The card has nothing of it yet.
    Never,
    /// Copied at this stamp, in memory the kernel watches.
    Watched(Stamp),
    /// Copied before, in memory the kernel does not watch.
    Unwatched,
}

/// The pieces of `span` to copy now.
pub fn plan(span: Span, known: Known, book: &DirtyBook, tally: &mut Tally) -> Vec<Span> {
    tally.named += span.len;
    let pieces = match known {
        Known::Never => vec![span],
        Known::Watched(since) => book.changed_since(span, since),
        Known::Unwatched => {
            tally.unproven += span.len;
            vec![span]
        }
    };
    tally.copied += pieces.iter().map(|p| p.len).sum::<u64>();
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_release_copies_all_and_later_ones_only_written_pages() {
        let mut book = DirtyBook::default();
        let mut tally = Tally::default();
        let atlas = Span::new(0x10_0800, 0x8000);
        assert_eq!(plan(atlas, Known::Never, &book, &mut tally), vec![atlas]);
        let copied_at = book.now();
        // Nothing written: nothing copied.
        assert!(plan(atlas, Known::Watched(copied_at), &book, &mut tally).is_empty());
        // Two neighbouring pages and one apart, one of them outside.
        book.note([0x10_2000, 0x10_3000, 0x10_6000, 0x20_0000]);
        let pieces = plan(atlas, Known::Watched(copied_at), &book, &mut tally);
        assert_eq!(pieces, vec![Span::new(0x10_2000, 0x2000), Span::new(0x10_6000, 0x1000)]);
        assert_eq!(tally, Tally { named: 3 * 0x8000, copied: 0x8000 + 0x3000, unproven: 0 });
    }

    #[test]
    fn a_page_is_clipped_to_the_range_at_both_ends() {
        let mut book = DirtyBook::default();
        book.note([0x1000, 0x2000]);
        let span = Span::new(0x1800, 0x1000);
        assert_eq!(book.changed_since(span, Stamp::default()), vec![span]);
    }

    #[test]
    fn two_ranges_sharing_a_page_both_see_its_write() {
        let mut book = DirtyBook::default();
        let mut tally = Tally::default();
        let (a, b) = (Span::new(0x4000, 0x800), Span::new(0x4800, 0x800));
        let start = book.now();
        book.note([0x4000]);
        // `a` is released now, `b` two reports later: the write is still
        // there for it.
        assert_eq!(plan(a, Known::Watched(start), &book, &mut tally), vec![a]);
        book.note([]);
        book.note([0x9000]);
        assert_eq!(plan(b, Known::Watched(start), &book, &mut tally), vec![b]);
        // Once both have copied, the page is forgotten.
        book.forget_through(book.now());
        assert_eq!(book.pages(), 0);
    }

    #[test]
    fn unwatched_bytes_are_copied_whole_and_counted_as_unproven() {
        let book = DirtyBook::default();
        let mut tally = Tally::default();
        let pool = Span::new(0xe_2261_0000, 0x1_0000);
        assert_eq!(plan(pool, Known::Unwatched, &book, &mut tally), vec![pool]);
        assert_eq!(tally.unproven, 0x1_0000);
        assert_eq!(tally.copied, 0x1_0000);
    }
}
