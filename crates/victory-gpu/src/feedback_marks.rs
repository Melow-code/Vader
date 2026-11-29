//! What bindless usage feedback (`crate::feedback`) knows of the view heap's
//! slots, apart from the card: no host GPU needed, so it is tested without one.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// How many frames the last copy of the marks that landed may be behind
/// before nothing is known of the slots any more: a slot no copy found read
/// was then read by whatever the copies that did not land would have said.
const STALE_FRAMES: u64 = 256;

/// The dwords of marks in use, a bit a slot, of at most `all`: up to the
/// null slot at `null` (0: no limit, all of them).
pub(crate) fn used_words(null: u32, all: u32) -> u32 {
    match null {
        0 => all,
        null => (null / 32 + 1).min(all),
    }
}

/// The slots whose bits are set in `words`.
pub(crate) fn slots_in(words: impl IntoIterator<Item = u32>) -> impl Iterator<Item = u32> {
    words.into_iter().enumerate().flat_map(|(n, word)| {
        let mut bits = word;
        std::iter::from_fn(move || {
            (bits != 0).then(|| {
                let slot = n as u32 * 32 + bits.trailing_zeros();
                bits &= bits - 1;
                slot
            })
        })
    })
}

/// When each slot was last found read.
pub(crate) struct Seen {
    /// By slot: the frame (plus one) of the copy that last found it marked;
    /// 0: never.
    last: Vec<AtomicU32>,
    /// The frames (plus one) of the first copy that landed and of the last.
    first_landed: AtomicU64,
    last_landed: AtomicU64,
}

impl Seen {
    pub(crate) fn new(slots: usize) -> Self {
        Seen {
            last: (0..slots).map(|_| AtomicU32::new(0)).collect(),
            first_landed: AtomicU64::new(0),
            last_landed: AtomicU64::new(0),
        }
    }

    /// A copy of the marks recorded in `frame` has run and holds `words`:
    /// the slots found marked.
    pub(crate) fn land(&self, words: impl IntoIterator<Item = u32>, frame: u64) -> Vec<u32> {
        let stamp = (frame + 1).min(u64::from(u32::MAX)) as u32;
        let marked: Vec<u32> = slots_in(words)
            .filter(|&slot| (slot as usize) < self.last.len())
            .collect();
        for &slot in &marked {
            self.last[slot as usize].fetch_max(stamp, Relaxed);
        }
        let _ = self
            .first_landed
            .compare_exchange(0, frame + 1, Relaxed, Relaxed);
        self.last_landed.fetch_max(frame + 1, Relaxed);
        marked
    }

    /// Whether a copy recorded after frame `cutoff` found `slot` marked. (The
    /// copy of frame `cutoff` itself says what was read before it.) A slot the
    /// marks do not reach counts as read.
    pub(crate) fn since(&self, slot: u32, cutoff: u64) -> bool {
        self.last
            .get(slot as usize)
            .is_none_or(|f| u64::from(f.load(Relaxed)) > cutoff + 1)
    }

    /// Whether the copies say of every frame since `cutoff` what was read in
    /// it, as of `frame`: the first landed by then, and the last lately.
    pub(crate) fn covers(&self, cutoff: u64, frame: u64) -> bool {
        let (first, last) = (
            self.first_landed.load(Relaxed),
            self.last_landed.load(Relaxed),
        );
        first != 0 && first - 1 <= cutoff && frame <= last - 1 + STALE_FRAMES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_in_use_reach_the_null_slot_and_no_further() {
        const ALL: u32 = 1 << 17;
        assert_eq!(used_words(0, ALL), ALL);
        assert_eq!(used_words(31, ALL), 1);
        assert_eq!(used_words(32, ALL), 2);
        assert_eq!(used_words(999_999, ALL), 31_250);
        assert_eq!(used_words((1 << 22) - 1, ALL), ALL);
        assert_eq!(used_words(u32::MAX, ALL), ALL);
    }

    #[test]
    fn every_set_bit_is_a_slot() {
        assert_eq!(slots_in([0, 0]).count(), 0);
        assert_eq!(
            slots_in([0x8000_0001, 0, 2]).collect::<Vec<_>>(),
            [0, 31, 65]
        );
        assert_eq!(
            slots_in([u32::MAX]).collect::<Vec<_>>(),
            (0..32).collect::<Vec<_>>()
        );
    }

    /// A slot found by the copy of frame 100 was read since frame 99, not
    /// since frame 100.
    #[test]
    fn a_slot_is_read_since_the_frames_before_its_copy() {
        let s = Seen::new(64);
        assert_eq!(s.land([1 << 3, 0], 100), [3]);
        assert!(s.since(3, 99));
        assert!(!s.since(3, 100));
        assert!(!s.since(4, 0), "never read");
        // Copies land in any order: the latest counts.
        assert_eq!(s.land([1 << 3, 1], 90), [3, 32]);
        assert!(s.since(3, 99));
    }

    #[test]
    fn a_slot_the_marks_do_not_reach_counts_as_read() {
        let s = Seen::new(32);
        assert!(s.since(32, 0));
        assert_eq!(
            s.land([0, 1], 5),
            [],
            "a mark past the slots is none of theirs"
        );
    }

    #[test]
    fn the_copies_cover_what_they_watched() {
        let s = Seen::new(32);
        assert!(!s.covers(500, 500), "nothing landed yet");
        s.land([0], 200);
        assert!(s.covers(200, 210) && s.covers(205, 210));
        assert!(!s.covers(199, 210), "not watched since 199");
        assert!(s.covers(200, 200 + STALE_FRAMES));
        assert!(!s.covers(200, 201 + STALE_FRAMES), "the copies stopped");
        s.land([0], 460);
        assert!(s.covers(200, 500));
        // The first copy of all, in frame 0.
        let s = Seen::new(32);
        s.land([0], 0);
        assert!(s.covers(0, 3));
    }
}
