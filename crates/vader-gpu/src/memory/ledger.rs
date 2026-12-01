//! One owner of every byte.
//!
//! Forced by the title: it places resources in memory itself, so two
//! resources can name the same bytes (a view placed over a texture, a
//! target carved out of a page pool). If one were filled by the CPU and
//! the other written by the card, neither side's copy would be the truth.
//! The ledger refuses that at the claim, by name, instead of letting a
//! frame read stale bytes. Claims whose owners can share bytes may
//! ([`Owner::shares_with`]: two views of one CPU-filled range, CPU-filled
//! resources in a buffer both processors write).
//!
//! It also keeps the protections the title stated, by range: a card write
//! to a page stated read-only for the card is refused when it is recorded.

use std::collections::BTreeMap;

use super::Span;
use super::class::{Access, Owner};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ClaimId(u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{span:?} asked for as {asked:?} overlaps {held_span:?} held as {held:?}")]
pub struct Conflict {
    pub span: Span,
    pub asked: Owner,
    pub held_span: Span,
    pub held: Owner,
}

#[derive(Debug, Default)]
pub struct Ledger {
    next: u64,
    /// Claims by start address; several may start at one address.
    claims: BTreeMap<(u64, ClaimId), (Span, Owner)>,
    /// The longest claim, to bound the search backwards for overlaps.
    longest: u64,
    /// Stated protections: start -> (end, access). Never overlapping.
    protections: BTreeMap<u64, (u64, Access)>,
}

impl Ledger {
    /// Claims `span` for `owner`, or says which claim forbids it.
    pub fn claim(&mut self, span: Span, owner: Owner) -> Result<ClaimId, Conflict> {
        if let Some((held_span, held)) = self.overlapping(span).find(|&(_, held)| !held.shares_with(owner)) {
            return Err(Conflict { span, asked: owner, held_span, held });
        }
        self.next += 1;
        let id = ClaimId(self.next);
        self.claims.insert((span.start, id), (span, owner));
        self.longest = self.longest.max(span.len);
        Ok(id)
    }

    /// Gives a claim back; `false` if it was not held.
    pub fn free(&mut self, span: Span, id: ClaimId) -> bool {
        self.claims.remove(&(span.start, id)).is_some()
    }

    fn overlapping(&self, span: Span) -> impl Iterator<Item = (Span, Owner)> + '_ {
        let from = span.start.saturating_sub(self.longest);
        self.claims
            .range((from, ClaimId(0))..(span.end(), ClaimId(0)))
            .map(|(_, &claim)| claim)
            .filter(move |(held, _)| held.overlaps(span))
    }

    /// The owner of the byte at `address`, if it is claimed.
    pub fn owner_of(&self, address: u64) -> Option<Owner> {
        self.overlapping(Span::new(address, 1)).map(|(_, owner)| owner).next()
    }

    pub fn claims(&self) -> usize {
        self.claims.len()
    }

    /// The title stated `access` for `span`: it replaces what was stated
    /// for those bytes before (the title re-protects pieces of a range).
    pub fn protect(&mut self, span: Span, access: Access) {
        if span.is_empty() {
            return;
        }
        let touched: Vec<(u64, (u64, Access))> = self
            .protections
            .range(..span.end())
            .filter(|&(_, &(end, _))| end > span.start)
            .map(|(&start, &entry)| (start, entry))
            .collect();
        for (start, (end, old)) in touched {
            self.protections.remove(&start);
            if start < span.start {
                self.protections.insert(start, (span.start, old));
            }
            if end > span.end() {
                self.protections.insert(span.end(), (end, old));
            }
        }
        self.protections.insert(span.start, (span.end(), access));
    }

    /// The protections stated for parts of `span`, in order.
    pub fn stated_in(&self, span: Span) -> Vec<(Span, Access)> {
        let first = self.protections.range(..=span.start).next_back().map_or(span.start, |(&start, _)| start);
        self.protections
            .range(first..span.end())
            .filter_map(|(&start, &(end, access))| Some((Span::new(start, end - start).clip(span)?, access)))
            .collect()
    }

    /// The first part of `span` the title stated as read-only for the
    /// card, if a card write to `span` would reach one.
    pub fn card_write_refused(&self, span: Span) -> Option<(Span, Access)> {
        self.stated_in(span).into_iter().find(|(_, access)| access.read_only_for_the_card())
    }

    /// The access stated for all of `span`, if one statement covers it.
    pub fn access_of(&self, span: Span) -> Option<Access> {
        let (_, &(end, access)) = self.protections.range(..=span.start).next_back()?;
        (span.end() <= end).then_some(access)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::class::access;

    #[test]
    fn two_owners_of_one_byte_are_refused_by_name() {
        let mut ledger = Ledger::default();
        let texture = Span::new(0x1_0000, 0x4000);
        let id = ledger.claim(texture, Owner::Title).unwrap();
        // A second view of CPU-filled bytes shares them.
        ledger.claim(Span::new(0x1_1000, 0x1000), Owner::Title).unwrap();
        let conflict = ledger.claim(Span::new(0x1_3fff, 0x10), Owner::Card).unwrap_err();
        assert_eq!((conflict.held_span, conflict.held), (texture, Owner::Title));
        // Right behind it is free.
        ledger.claim(Span::new(0x1_4000, 0x1000), Owner::Card).unwrap();
        assert_eq!(ledger.owner_of(0x1_0000), Some(Owner::Title));
        assert_eq!(ledger.owner_of(0x1_4000), Some(Owner::Card));
        assert_eq!(ledger.owner_of(0x1_5000), None);
        assert!(ledger.free(texture, id));
        assert!(!ledger.free(texture, id));
    }

    /// The title's 32-bit heap as the first Windows run saw it: one
    /// reservation, three read-only pieces, one buffer over the rest.
    #[test]
    fn a_resource_spans_pages_of_several_protections_and_only_a_write_is_refused() {
        let mut ledger = Ledger::default();
        ledger.protect(Span::new(0x3be3_0000, 0xb90_0000), access(0x1));
        ledger.protect(Span::new(0x3be3_0000, 0xa0_0000), access(0x1004));
        ledger.protect(Span::new(0x3c83_0000, 0x10_0000), access(0x1004));
        ledger.protect(Span::new(0x3c93_0000, 0x1b0_0000), access(0x1004));
        let buffer = Span::new(0x3c93_0000, 0xae0_0000);
        ledger.claim(buffer, Owner::Both).unwrap();
        // What the CPU fills may lie in it; a target may not.
        ledger.claim(Span::new(0x3ca0_0000, 0x1_0000), Owner::Title).unwrap();
        assert!(ledger.claim(Span::new(0x4000_0000, 0x1_0000), Owner::Card).is_err());
        let stated = ledger.stated_in(buffer);
        assert_eq!(stated[0], (Span::new(0x3c93_0000, 0x1b0_0000), access(0x1004)));
        assert_eq!(stated[1], (Span::new(0x3e43_0000, 0x930_0000), access(0x1)));
        assert_eq!(stated.len(), 2);
        assert!(ledger.card_write_refused(Span::new(0x3c93_0000, 256)).is_some());
        assert_eq!(ledger.card_write_refused(Span::new(0x3e43_0000, 256)), None, "nothing said of the card there");
        let across = Span::new(0x3e42_ff00, 0x200);
        assert_eq!(ledger.card_write_refused(across).unwrap().0, Span::new(0x3e42_ff00, 0x100));
    }

    #[test]
    fn a_long_claim_is_found_from_its_far_end() {
        let mut ledger = Ledger::default();
        ledger.claim(Span::new(0, 0x100_0000), Owner::Card).unwrap();
        ledger.claim(Span::new(0x200_0000, 0x10), Owner::Title).unwrap();
        assert!(ledger.claim(Span::new(0xff_fff0, 0x10), Owner::Title).is_err());
    }

    #[test]
    fn a_later_protection_replaces_the_bytes_it_names() {
        let mut ledger = Ledger::default();
        // The 32-bit heap: one range, then pieces with their own access.
        ledger.protect(Span::new(0x1000_0000, 0x10_0000), access(0x1));
        ledger.protect(Span::new(0x1000_0000, 0x4_0000), access(0x1004));
        ledger.protect(Span::new(0x1008_0000, 0x4_0000), access(0x2404));
        assert_eq!(ledger.access_of(Span::new(0x1000_1000, 0x100)), Some(access(0x1004)));
        assert_eq!(ledger.access_of(Span::new(0x1004_0000, 0x100)), Some(access(0x1)));
        assert_eq!(ledger.access_of(Span::new(0x1008_0000, 0x4_0000)), Some(access(0x2404)));
        // Across two statements: no single answer.
        assert_eq!(ledger.access_of(Span::new(0x1003_ff00, 0x200)), None);
        assert_eq!(ledger.access_of(Span::new(0x2000_0000, 1)), None);
    }
}
