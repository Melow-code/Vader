//! Title slots past the host heap, on a host that caps its view heaps
//! ([`super::title_limit`]): which of them the title writes, and whether they
//! lie close together. What a remapping of them would have to hold; one is not
//! made, as long as no run shows the title to pick views from there (its
//! tables there are made afresh in dynamic slots).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// Slots past this many are not told apart (the title's heap has 1,245,184).
const SLOTS: usize = 1 << 21;

/// The highest title slot of a view heap that was asked for and has a host
/// slot (the dynamic slots take what lies above it on a host that caps its
/// heaps: `VICTORY_DYNAMIC_SLOTS`), plus one; 0: none.
pub(crate) static HIGHEST: AtomicU32 = AtomicU32::new(0);

/// Notes `slot` in `highest`.
pub(super) fn used(highest: &AtomicU32, slot: u32) {
    if highest.load(Relaxed) <= slot {
        highest.fetch_max(slot + 1, Relaxed);
    }
}

/// A bit a slot.
struct Seen {
    bits: Box<[AtomicU64]>,
    distinct: AtomicU64,
}

impl Seen {
    fn new(slots: usize) -> Seen {
        Seen { bits: (0..slots.div_ceil(64)).map(|_| AtomicU64::new(0)).collect(), distinct: AtomicU64::new(0) }
    }

    /// Notes `slot`: how many there are with it if it is a new one.
    fn note(&self, slot: u32) -> Option<u64> {
        let word = self.bits.get(slot as usize / 64)?;
        let bit = 1u64 << (slot % 64);
        if word.load(Relaxed) & bit != 0 || word.fetch_or(bit, Relaxed) & bit != 0 {
            return None;
        }
        Some(self.distinct.fetch_add(1, Relaxed) + 1)
    }

    /// The lowest and the highest slot noted, and how many runs of slots
    /// without a gap they are.
    fn shape(&self) -> Option<(u32, u32, u32)> {
        let (mut first, mut last, mut runs, mut before) = (None, 0, 0, 0u64);
        for (i, word) in self.bits.iter().enumerate() {
            let word = word.load(Relaxed);
            if word != 0 {
                first.get_or_insert(i as u32 * 64 + word.trailing_zeros());
                last = i as u32 * 64 + 63 - word.leading_zeros();
            }
            // A run starts at each bit whose neighbour below is clear.
            runs += (word & !(word << 1 | before >> 63)).count_ones();
            before = word;
        }
        Some((first?, last, runs))
    }
}

/// The title wrote or used slot `index` of a heap that has `count` of its
/// slots.
pub(super) fn note(index: u32, count: u32, for_draw: bool) {
    static SEEN: OnceLock<Seen> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Seen::new(SLOTS));
    let Some(distinct) = seen.note(index).filter(|n| n.is_power_of_two()) else {
        return;
    };
    if let Some((lowest, highest, runs)) = seen.shape() {
        tracing::warn!(
            distinct,
            lowest,
            highest,
            runs,
            count,
            for_draw,
            "title slots past the host heap: a shader that picks one from the heap reads a null view"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_slot_used_is_kept() {
        let highest = AtomicU32::new(0);
        for (slot, want) in [(0, 1), (70, 71), (3, 71), (71, 72)] {
            used(&highest, slot);
            assert_eq!(highest.load(Relaxed), want);
        }
    }

    #[test]
    fn slots_past_the_heap_are_counted_once_and_told_dense_from_sparse() {
        let seen = Seen::new(1 << 12);
        assert_eq!(seen.shape(), None);
        // A dense run over three words, then a slot alone.
        for (n, slot) in (60..140).enumerate() {
            assert_eq!(seen.note(slot), Some(n as u64 + 1));
            assert_eq!(seen.note(slot), None);
        }
        assert_eq!(seen.shape(), Some((60, 139, 1)));
        assert_eq!(seen.note(4095), Some(81));
        assert_eq!(seen.shape(), Some((60, 4095, 2)));
        // Every second one: a run each.
        let sparse = Seen::new(1 << 12);
        for slot in (0..4096).step_by(2) {
            sparse.note(slot);
        }
        assert_eq!(sparse.shape(), Some((0, 4094, 2048)));
        // Past what is told apart: not counted.
        assert_eq!(seen.note(1 << 12), None);
    }
}
