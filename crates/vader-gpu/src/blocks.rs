//! Slots of a bounded heap, handed out in blocks that rest behind a fence.
//!
//! Forced by the host: a descriptor a command names is read when the card
//! runs the command, so a slot may be written again only when the
//! submission that named it has completed. The title's own heap gives no
//! such promise (it is memory the title rewrites on its own clock), so the
//! host copies what a draw names into slots of its own heap. They are cut
//! from blocks; a full block rests until the last submission that used it
//! is done, and is then written again from its start.

use std::collections::VecDeque;

use crate::fence::Serial;

#[derive(Debug)]
pub struct Blocks {
    /// Slots in a block.
    size: u32,
    free: Vec<u32>,
    /// The block being cut, and the slots taken of it.
    open: Option<(u32, u32)>,
    /// Blocks nothing more is cut from, by the submission that was being
    /// recorded when they were full.
    resting: VecDeque<(Serial, u32)>,
}

impl Blocks {
    /// `count` blocks of `size` slots.
    pub fn new(count: u32, size: u32) -> Blocks {
        Blocks { size, free: (0..count).rev().collect(), open: None, resting: VecDeque::new() }
    }

    /// `n` slots in a row, for the submission `serial` that is being
    /// recorded; the card has finished everything up to `completed`.
    /// `None`: more than a block, or every block still rests.
    pub fn take(&mut self, n: u32, serial: Serial, completed: Serial) -> Option<u32> {
        if n > self.size {
            return None;
        }
        while self.resting.front().is_some_and(|&(last, _)| last <= completed) {
            let (_, block) = self.resting.pop_front()?;
            self.free.push(block);
        }
        if let Some((block, used)) = self.open {
            if used + n <= self.size {
                self.open = Some((block, used + n));
                return Some(block * self.size + used);
            }
            // Full: its slots are named by this submission at the latest.
            self.resting.push_back((serial, block));
            self.open = None;
        }
        let block = self.free.pop()?;
        self.open = Some((block, n));
        Some(block * self.size)
    }

    /// Blocks that could be cut now or later without a wait.
    pub fn free(&self) -> usize {
        self.free.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_are_cut_in_a_row_and_a_block_rests_behind_its_last_use() {
        let mut blocks = Blocks::new(2, 8);
        let (one, two, none) = (Serial(1), Serial(2), Serial(0));
        assert_eq!(blocks.take(5, one, none), Some(0));
        assert_eq!(blocks.take(3, one, none), Some(5));
        // The next submission does not fit what is left of a full block.
        assert_eq!(blocks.take(4, two, none), Some(8));
        assert_eq!(blocks.take(5, two, none), None, "both blocks rest");
        // They are free once submission 2, in whose time they were found
        // full, has completed. Submission 1 is not enough: they were
        // closed while 2 was being recorded.
        assert_eq!(blocks.take(5, Serial(3), one), None);
        assert!(blocks.take(5, Serial(3), two).is_some());
        assert_eq!(blocks.free(), 1);
    }

    #[test]
    fn a_block_shared_by_two_submissions_waits_for_the_later() {
        let mut blocks = Blocks::new(2, 4);
        blocks.take(1, Serial(1), Serial(0));
        blocks.take(1, Serial(2), Serial(0));
        // Closed while submission 3 is recorded.
        assert_eq!(blocks.take(3, Serial(3), Serial(0)), Some(4));
        assert_eq!(blocks.take(4, Serial(4), Serial(2)), None, "the second block closes now, the first rests for 3");
        assert_eq!(blocks.take(4, Serial(4), Serial(3)), Some(0));
    }

    #[test]
    fn more_than_a_block_is_never_given() {
        let mut blocks = Blocks::new(4, 16);
        assert_eq!(blocks.take(17, Serial(1), Serial(0)), None);
        assert_eq!(blocks.free(), 4);
        assert_eq!(blocks.take(16, Serial(1), Serial(0)), Some(0));
    }
}
