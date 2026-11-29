//! What bindless usage feedback (`crate::feedback`) knows of the view heap's
//! slots, apart from the card: no host GPU needed, so it is tested without one.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// How many frames the last copy of the marks that landed may be behind
/// before nothing is known of the slots any more: a slot no copy found read
/// was then read by whatever the copies that did not land would have said.
/// (What is parked is then let back in.)
pub(crate) const STALE_FRAMES: u64 = 256;

/// The same for letting textures go, with a copy every `every` frames: two
/// copies, and the card's lag. (What was read since the last copy is not
/// known; a texture that went then is black until the next copies land.)
pub(crate) fn fresh_frames(every: u64) -> u64 {
    (2 * every + 16).min(STALE_FRAMES)
}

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
    /// (`within`: at most so many frames ago.)
    pub(crate) fn covers(&self, cutoff: u64, frame: u64, within: u64) -> bool {
        let first = self.first_landed.load(Relaxed);
        first != 0 && first - 1 <= cutoff && !self.stale(frame, within)
    }

    /// Whether the last copy that landed is more than `within` frames behind
    /// `frame` (or none has).
    pub(crate) fn stale(&self, frame: u64, within: u64) -> bool {
        let last = self.last_landed.load(Relaxed);
        last == 0 || frame > last - 1 + within
    }
}

/// Slots (by index and the heap they are of) whose texture was let go while
/// no shader read it, with that texture: null until a shader is found reading
/// the slot, or the texture's host copy is made again.
#[derive(Default)]
pub(crate) struct Parked {
    by_slot: BTreeMap<(u32, usize), usize>,
    by_texture: BTreeMap<usize, BTreeSet<(u32, usize)>>,
}

impl Parked {
    pub(crate) const fn new() -> Self {
        Parked { by_slot: BTreeMap::new(), by_texture: BTreeMap::new() }
    }

    /// Slot `index` of `heap`, which the title has a view of `texture` in, is
    /// parked; whether it was not before.
    pub(crate) fn park(&mut self, heap: usize, index: u32, texture: usize) -> bool {
        let slot = (index, heap);
        let was = self.by_slot.insert(slot, texture);
        if let Some(was) = was.filter(|&was| was != texture) {
            self.leaves(was, slot);
        }
        self.by_texture.entry(texture).or_default().insert(slot);
        was.is_none()
    }

    /// Whether slot `index` of `heap` is parked with `texture`.
    pub(crate) fn holds(&self, heap: usize, index: u32, texture: usize) -> bool {
        self.by_slot.get(&(index, heap)) == Some(&texture)
    }

    /// `slot` is none of `texture`'s any more.
    fn leaves(&mut self, texture: usize, slot: (u32, usize)) {
        if let Some(slots) = self.by_texture.get_mut(&texture) {
            slots.remove(&slot);
            if slots.is_empty() {
                self.by_texture.remove(&texture);
            }
        }
    }

    /// Takes the slots out that are among `marked`: (heap, index) each. The
    /// marks name no heap, so a slot of every heap that has one parked there.
    /// (Their textures' other slots follow when the host copy is made,
    /// [`Parked::back`]: queued before it they would be parked again.)
    pub(crate) fn read(&mut self, marked: &[u32]) -> Vec<(usize, u32)> {
        if self.by_slot.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for &index in marked {
            while let Some((&slot, &texture)) = self.by_slot.range((index, 0)..=(index, usize::MAX)).next() {
                self.by_slot.remove(&slot);
                self.leaves(texture, slot);
                out.push((slot.1, slot.0));
            }
        }
        out
    }

    /// Takes the slots of `texture` out: (heap, index) each.
    pub(crate) fn back(&mut self, texture: usize) -> Vec<(usize, u32)> {
        let slots = self.by_texture.remove(&texture).unwrap_or_default();
        slots
            .into_iter()
            .map(|slot| {
                self.by_slot.remove(&slot);
                (slot.1, slot.0)
            })
            .collect()
    }

    /// Takes every slot out: (heap, index) each.
    pub(crate) fn all(&mut self) -> Vec<(usize, u32)> {
        self.by_texture.clear();
        std::mem::take(&mut self.by_slot).into_keys().map(|(index, heap)| (heap, index)).collect()
    }

    /// The heap at `heap` is gone, and its slots with it.
    pub(crate) fn purge(&mut self, heap: usize) {
        let gone: Vec<_> = self.by_slot.iter().filter(|(slot, _)| slot.1 == heap).map(|(&s, &t)| (s, t)).collect();
        for (slot, texture) in gone {
            self.by_slot.remove(&slot);
            self.leaves(texture, slot);
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.by_slot.len()
    }
}

/// A texture's host copy that slot eviction let go while no shader read it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LetGo {
    /// The frame it went in.
    pub(crate) frame: u64,
    /// The title's level its last upload began at.
    pub(crate) first: u32,
    /// The fingerprint of the title's bytes from that level on that were
    /// uploaded.
    pub(crate) print: u64,
}

/// What the queue of textures picked by index does with a slot of a texture
/// let go unread ([`LetGo::asked`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The same texture still, which no shader reads: parked.
    Parked,
    /// Made: a shader read the slot since, or the marks do not say.
    Made,
    /// Made: not what was let go. The title placed or streamed something
    /// else into its memory, or views levels the copy did not have.
    New,
}

impl LetGo {
    /// The queue comes to a slot whose view begins at level `first` of the
    /// texture. `unread`: the marks were watched since it went and found no
    /// shader reading the slot. `print`: the fingerprint of its memory now
    /// (asked for only where it decides).
    pub(crate) fn asked(&self, first: u32, unread: bool, print: impl FnOnce() -> Option<u64>) -> Asked {
        if first < self.first {
            Asked::New
        } else if !unread {
            Asked::Made
        } else if print() == Some(self.print) {
            Asked::Parked
        } else {
            Asked::New
        }
    }
}

/// What a slot to be parked shows, made from view `made` (0: nothing) where
/// the title's record says `record` now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shows {
    Nothing,
    /// What the record says: its texture is there, the slot is not parked.
    Own,
    /// Something else, which it goes on showing (`VICTORY_KEEP_SHOWN`): made
    /// null before it is parked.
    Other,
}

impl Shows {
    pub(crate) fn of(made: u64, record: u64) -> Shows {
        match made {
            0 => Shows::Nothing,
            made if made == record => Shows::Own,
            _ => Shows::Other,
        }
    }
}

/// Whether the early depth test gives what the late one does under this
/// pipeline state for a program that takes no coverage away itself: the state
/// takes none away after the program either. (`alpha`: alpha to coverage;
/// `mask`: the sample mask, of `samples` samples.)
pub(crate) fn coverage_is_the_rasterizers(alpha: bool, mask: u32, samples: u32) -> bool {
    let all = match samples {
        0..=1 => 1,
        2..=31 => (1 << samples) - 1,
        _ => u32::MAX,
    };
    !alpha && mask & all == all
}

#[cfg(test)]
mod review_mem;

#[cfg(test)]
mod tests {
    use super::*;

    const T: usize = 0x7000;
    const U: usize = 0x8000;

    #[test]
    fn a_parked_slot_waits_until_a_shader_reads_it() {
        let mut p = Parked::new();
        assert!(p.read(&[9]).is_empty());
        assert!(p.park(0x100, 9, T));
        assert!(!p.park(0x100, 9, T), "parked already");
        assert!(p.park(0x200, 9, U), "another heap's slot");
        assert!(p.park(0x100, 4, 0x9000));
        assert_eq!(p.len(), 3);
        assert!(p.read(&[5, 8]).is_empty(), "not parked");
        assert_eq!(p.read(&[8, 9]), [(0x100, 9), (0x200, 9)]);
        assert!(p.read(&[9]).is_empty(), "once");
        assert_eq!(p.len(), 1);
        assert!(p.park(0x100, 9, T), "let go again");
    }

    /// Every other slot of a texture a shader read through one comes back
    /// with its host copy, whoever made that; no other texture's does.
    #[test]
    fn the_slots_of_one_texture_come_back_with_its_copy() {
        let mut p = Parked::new();
        for (heap, index, texture) in [(0x100, 9, T), (0x100, 30, T), (0x200, 12, T), (0x100, 4, U)] {
            assert!(p.park(heap, index, texture));
        }
        assert_eq!(p.read(&[30]), [(0x100, 30)]);
        assert_eq!(p.back(T), [(0x100, 9), (0x200, 12)]);
        assert_eq!(p.back(U), [(0x100, 4)]);
        assert!(p.back(U).is_empty() && p.len() == 0);
        // A slot the title wrote with a view of another texture since, let go
        // as well, is that one's alone.
        assert!(p.park(0x100, 9, T));
        assert!(!p.park(0x100, 9, U));
        assert!(p.back(T).is_empty());
        assert_eq!(p.back(U), [(0x100, 9)]);
    }

    #[test]
    fn a_heap_that_goes_takes_its_parked_slots_along() {
        let mut p = Parked::new();
        p.park(0x100, 9, T);
        p.park(0x200, 9, T);
        p.park(0x100, 4, U);
        p.purge(0x100);
        assert_eq!(p.len(), 1);
        assert!(p.back(U).is_empty());
        assert_eq!(p.read(&[4, 9]), [(0x200, 9)]);
        assert!(p.park(0x100, 9, T), "a new heap at that address");
    }

    #[test]
    fn all_parked_slots_come_back_when_the_marks_stop() {
        let mut p = Parked::new();
        p.park(0x100, 9, T);
        p.park(0x200, 4, U);
        assert_eq!(p.all(), [(0x200, 4), (0x100, 9)]);
        assert!(p.len() == 0 && p.back(T).is_empty() && p.back(U).is_empty());
        let s = Seen::new(32);
        assert!(s.stale(0, STALE_FRAMES), "nothing landed yet");
        s.land([0], 100);
        assert!(!s.stale(100 + STALE_FRAMES, STALE_FRAMES));
        assert!(s.stale(101 + STALE_FRAMES, STALE_FRAMES));
    }

    const WENT: LetGo = LetGo { frame: 500, first: 2, print: 0xabc1 };

    #[test]
    fn a_record_written_again_stays_parked() {
        assert_eq!(WENT.asked(2, true, || Some(0xabc1)), Asked::Parked);
        assert_eq!(WENT.asked(5, true, || Some(0xabc1)), Asked::Parked, "fewer of its levels");
    }

    /// A placed texture is known by its address and description alone: what
    /// the title streams in there next is another texture.
    #[test]
    fn what_takes_the_place_of_a_texture_let_go_is_not_parked() {
        assert_eq!(WENT.asked(2, true, || Some(0xdef1)), Asked::New);
        assert_eq!(WENT.asked(2, true, || None), Asked::New, "nothing to tell them apart by");
        // Larger levels arrived: about to be shown, and none of them was in
        // the copy.
        assert_eq!(WENT.asked(0, true, || Some(0xabc1)), Asked::New);
    }

    /// Neither a slot a shader read nor one of which the marks do not say is
    /// parked, and its memory is not looked at for it.
    #[test]
    fn a_slot_read_or_not_watched_is_made() {
        assert_eq!(WENT.asked(2, false, || unreachable!()), Asked::Made);
    }

    #[test]
    fn a_slot_parked_shows_nothing_of_another_texture() {
        assert_eq!(Shows::of(0, 77), Shows::Nothing);
        assert_eq!(Shows::of(76, 77), Shows::Other);
        assert_eq!(Shows::of(77, 77), Shows::Own);
        assert_eq!(Shows::of(76, 0), Shows::Other, "the record is gone");
        assert_eq!(Shows::of(0, 0), Shows::Nothing);
    }

    #[test]
    fn state_that_takes_coverage_away_keeps_the_late_test() {
        assert!(coverage_is_the_rasterizers(false, u32::MAX, 1));
        assert!(coverage_is_the_rasterizers(false, 1, 1));
        assert!(coverage_is_the_rasterizers(false, 0xf, 4));
        assert!(coverage_is_the_rasterizers(false, u32::MAX, 32));
        assert!(!coverage_is_the_rasterizers(true, u32::MAX, 1));
        assert!(!coverage_is_the_rasterizers(false, 0, 1));
        assert!(!coverage_is_the_rasterizers(false, 0b101, 4));
        assert!(!coverage_is_the_rasterizers(false, u32::MAX >> 1, 32));
    }

    #[test]
    fn textures_go_only_while_copies_land() {
        assert_eq!(fresh_frames(4), 24);
        assert_eq!(fresh_frames(64), 144);
        assert_eq!(fresh_frames(1000), STALE_FRAMES);
        let s = Seen::new(32);
        s.land([0], 200);
        assert!(s.covers(200, 224, fresh_frames(4)));
        assert!(!s.covers(200, 225, fresh_frames(4)));
    }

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
        assert!(!s.covers(500, 500, STALE_FRAMES), "nothing landed yet");
        s.land([0], 200);
        assert!(s.covers(200, 210, STALE_FRAMES) && s.covers(205, 210, STALE_FRAMES));
        assert!(!s.covers(199, 210, STALE_FRAMES), "not watched since 199");
        assert!(s.covers(200, 200 + STALE_FRAMES, STALE_FRAMES));
        assert!(!s.covers(200, 201 + STALE_FRAMES, STALE_FRAMES), "the copies stopped");
        s.land([0], 460);
        assert!(s.covers(200, 500, STALE_FRAMES));
        // The first copy of all, in frame 0.
        let s = Seen::new(32);
        s.land([0], 0);
        assert!(s.covers(0, 3, STALE_FRAMES));
    }
}
