//! Who owns each byte the title and the card both name.
//!
//! Forced by the title: on the console a GPU address is a CPU address, and
//! the title writes textures, vertex data and view records straight into
//! memory, then names that memory in a command. A PC card has its own
//! memory, so each such byte needs one owner and one rule for when the
//! other side sees it. The title tells us enough to pick both:
//!
//! * [`class`]: its page protections say which processor may write, and a
//!   resource's creation flags say what the card does with it. Together
//!   they give the [`class::Owner`].
//! * [`ledger`]: a range of title memory is claimed by one owner. A second
//!   claim over the same bytes with another owner is refused by name.
//! * [`mod@release`]: bytes the title owns go to the card at release points
//!   (a submission that names them): the whole range the first time, then
//!   only pages the write watch reported, and a counter says how many
//!   bytes were copied without that proof.
//! * [`title`] reads title memory and asks the kernel's write watch (the
//!   module's `unsafe` part).

pub mod class;
pub mod ledger;
pub mod release;
pub mod title;

/// A range of title memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Span {
    pub start: u64,
    pub len: u64,
}

impl Span {
    pub const fn new(start: u64, len: u64) -> Span {
        Span { start, len }
    }

    /// One past the last byte, saturating: a span never wraps.
    pub const fn end(self) -> u64 {
        self.start.saturating_add(self.len)
    }

    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    pub const fn overlaps(self, other: Span) -> bool {
        !self.is_empty() && !other.is_empty() && self.start < other.end() && other.start < self.end()
    }

    pub const fn contains(self, other: Span) -> bool {
        self.start <= other.start && other.end() <= self.end()
    }

    /// The part of `self` inside `other`.
    pub fn clip(self, other: Span) -> Option<Span> {
        let start = self.start.max(other.start);
        let end = self.end().min(other.end());
        (start < end).then(|| Span::new(start, end - start))
    }
}

#[cfg(test)]
mod tests {
    use super::Span;

    #[test]
    fn spans_overlap_clip_and_never_wrap() {
        let a = Span::new(0x1000, 0x2000);
        assert!(a.overlaps(Span::new(0x2fff, 1)));
        assert!(!a.overlaps(Span::new(0x3000, 1)));
        assert!(!a.overlaps(Span::new(0x1800, 0)));
        assert_eq!(a.clip(Span::new(0x2000, 0x4000)), Some(Span::new(0x2000, 0x1000)));
        assert_eq!(a.clip(Span::new(0x3000, 0x10)), None);
        assert!(a.contains(Span::new(0x1000, 0x2000)));
        assert_eq!(Span::new(u64::MAX - 1, 16).end(), u64::MAX);
    }
}

/// The crate's one book of title memory: who owns what, which pages were
/// written, and how many bytes went to the card.
#[derive(Debug, Default)]
pub struct Shared {
    pub ledger: ledger::Ledger,
    pub book: release::DirtyBook,
    pub tally: release::Tally,
}

static SHARED: std::sync::Mutex<Option<Shared>> = std::sync::Mutex::new(None);

/// Runs `f` with the book. Never call it from inside itself.
pub fn with<T>(f: impl FnOnce(&mut Shared) -> T) -> T {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    f(shared.get_or_insert_with(Shared::default))
}

/// The title asked for `size` bytes at `at` with console protection
/// `protect` (called by the memory module of `victory-hle` when our
/// renderer is selected).
pub fn note_protection(at: u64, size: u64, protect: u32) {
    with(|shared| shared.ledger.protect(Span::new(at, size), class::access(protect)));
}

/// Why a card write to `span` is refused, if it is: a page of it was stated
/// read-only for the card. Asked when the write is recorded.
pub fn card_write_refused(span: Span) -> Option<String> {
    with(|shared| shared.ledger.card_write_refused(span)).map(|(page, access)| {
        format!("a card write to {span:x?} reaches {page:x?}, which the title asked for as {access:?}")
    })
}

/// The pieces of `span` (title-owned bytes a submission names) to copy to
/// the card now, and what to remember for the next time. Asks the kernel
/// once for the span's pages and keeps its answer in the book.
pub fn release(span: Span, known: release::Known) -> (Vec<Span>, release::Known) {
    let watched = title::written_pages(span);
    with(|shared| {
        let now = match &watched {
            Some(pages) => release::Known::Watched(shared.book.note(pages.iter().copied())),
            None => release::Known::Unwatched,
        };
        // A range the kernel stopped (or started) watching is copied whole.
        let known = match (known, now) {
            (release::Known::Watched(_), release::Known::Unwatched) => release::Known::Unwatched,
            (release::Known::Unwatched, release::Known::Watched(_)) => release::Known::Never,
            (known, _) => known,
        };
        (release::plan(span, known, &shared.book, &mut shared.tally), now)
    })
}
