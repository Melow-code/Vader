//! The mark on a host list left open and empty for the title's next reset
//! (`crate::host::HostList::leave_open`).
//!
//! The reset may skip the host's own two resets only if nothing was recorded
//! since the mark. Every recording entry of a title list counts a title call,
//! moves the list's epoch, or says so here ([`LeftOpen::recorded`]). The
//! reset itself records nothing and must not be counted before
//! [`LeftOpen::take`] compares.
//!
//! The marking thread (a submission) hands the list to the resetting one
//! through the title, which orders the two; neither runs beside a call that
//! records into the list.

use std::sync::atomic::{AtomicU64, Ordering};

/// What a reset finds ([`LeftOpen::take`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    /// Not left open: the list is closed.
    Closed,
    /// Open and empty: there is nothing to undo.
    Empty,
    /// Open and recorded into: to be closed, then reset.
    Used,
}

/// The list's title calls and epoch at the mark, each plus one (calls 0: not
/// left open).
#[derive(Default)]
pub(crate) struct LeftOpen {
    calls: AtomicU64,
    epoch: AtomicU64,
}

impl LeftOpen {
    pub(crate) fn mark(&self, calls: u64, epoch: u64) {
        // (The epoch first: who sees the mark sees it.)
        self.epoch.store(epoch + 1, Ordering::Relaxed);
        self.calls.store(calls + 1, Ordering::Release);
    }

    pub(crate) fn marked(&self) -> bool {
        self.calls.load(Ordering::Acquire) != 0
    }

    /// The list was closed.
    pub(crate) fn clear(&self) {
        self.calls.store(0, Ordering::Release);
    }

    /// A call that is not counted as a title call may have recorded into the
    /// list.
    pub(crate) fn recorded(&self) {
        // (Epochs are kept plus one: 0 is none.)
        if self.marked() {
            self.epoch.store(0, Ordering::Relaxed);
        }
    }

    /// Takes the mark off, at a reset of a list that stands at `calls` and
    /// `epoch`.
    pub(crate) fn take(&self, calls: u64, epoch: u64) -> Found {
        let marked_calls = self.calls.swap(0, Ordering::AcqRel);
        let marked_epoch = self.epoch.swap(0, Ordering::Relaxed);
        match marked_calls {
            0 => Found::Closed,
            c if c == calls + 1 && marked_epoch == epoch + 1 => Found::Empty,
            _ => Found::Used,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_nothing_happened_to_is_found_empty_once() {
        let mark = LeftOpen::default();
        assert_eq!(mark.take(0, 0), Found::Closed);
        mark.mark(0, 0);
        assert!(mark.marked());
        assert_eq!(mark.take(0, 0), Found::Empty);
        assert!(!mark.marked());
        assert_eq!(mark.take(0, 0), Found::Closed);
    }

    #[test]
    fn a_counted_call_or_a_moved_epoch_is_a_use() {
        let mark = LeftOpen::default();
        // (What the reset did to itself while it counted as a title call.)
        mark.mark(7, 40);
        assert_eq!(mark.take(8, 40), Found::Used);
        mark.mark(7, 40);
        assert_eq!(mark.take(7, 41), Found::Used);
    }

    #[test]
    fn an_uncounted_recording_is_a_use() {
        let mark = LeftOpen::default();
        mark.mark(7, 0);
        mark.recorded();
        assert_eq!(mark.take(7, 0), Found::Used);
        // A list that is not marked stays so, and a later mark is whole.
        mark.recorded();
        assert_eq!(mark.take(7, 0), Found::Closed);
        mark.mark(7, 0);
        assert_eq!(mark.take(7, 0), Found::Empty);
    }

    #[test]
    fn a_closed_list_is_not_left_open() {
        let mark = LeftOpen::default();
        mark.mark(3, 9);
        mark.clear();
        assert_eq!(mark.take(3, 9), Found::Closed);
    }
}
