//! What a descriptor slot holds, and the bytes that say so.
//!
//! Forced by the title: descriptor slots are plain memory to it. It asks
//! us to write a view into a slot, then copies slots as bytes (32 bytes a
//! view, 16 a sampler), sometimes with its own `memcpy`, and its shaders
//! pick a slot by index. So a slot's bytes must be a complete, copyable
//! name of a view. Ours are a tag, a number in the [`Table`] of views, and
//! that number's generation: twelve bytes, in every kind of slot.
//!
//! The table holds each distinct view once (the title writes the same
//! view into thousands of slots), and forgets a resource's views when the
//! resource is freed, so it grows with what is alive, not with what was
//! ever written. A slot whose bytes name a forgotten view decodes to
//! nothing: the generation no longer matches.
//!
//! Sizes of slots by heap type (32, 16, 128, 128, 16) are the console's,
//! from `victory-gpu/src/descriptor.rs`.

use std::collections::HashMap;

/// A view, as the title described it. Resources are named by serial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum View {
    Constants { address: u64, size: u32 },
    Shader { resource: u64, desc: Option<[u32; 10]> },
    Unordered { resource: u64, counter: u64, desc: Option<[u32; 10]> },
    Target { resource: u64, desc: Option<[u32; 6]>, depth: bool },
    Sampler([u32; 13]),
    /// The console's own sampler description ([`super::sampler`]).
    ConsoleSampler([u32; 27]),
    /// A view of memory the title placed something in itself: no resource
    /// object, an address and what lies there.
    Placed(Placed),
}

/// What a view of placed memory shows ([`View::Placed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Placed {
    pub address: u64,
    pub write: bool,
    /// The description of what lies there (`ResourceDesc` in words).
    pub resource: [u32; 14],
    /// PC's view description in words.
    pub view: [u32; 10],
}

impl Placed {
    /// From what the title passes: the resource description, then the
    /// view's with the address behind it (words 10 and 11). Bytes no view
    /// reads (padding, the union past the member its dimension names) are
    /// cleared: the title leaves its stack in them, and each would be a
    /// view of its own (`victory-gpu`'s `normal_placed`).
    pub fn of(write: bool, mut resource: [u32; 14], desc: &[u32; 16]) -> Placed {
        (resource[1], resource[13]) = (0, 0);
        let mut view: [u32; 10] = std::array::from_fn(|i| desc[i]);
        let (start, used) = match (write, view[1]) {
            (true, 1) => (2, 7),
            (true, 2 | 6) => (2, 1),
            (true, 3 | 8) => (2, 3),
            (true, 4 | 7) => (2, 2),
            (true, 5) => (2, 4),
            (true, _) => (2, 8),
            (false, 1 | 3 | 10) => (4, 5),
            (false, 2 | 8 | 9) => (4, 3),
            (false, 4) => (4, 4),
            (false, 5) => (4, 6),
            (false, 6) => (4, 1),
            (false, 7 | 11) => (4, 2),
            (false, _) => (4, 6),
        };
        if !write {
            view[3] = 0;
        }
        for word in &mut view[(start + used).min(10)..] {
            *word = 0;
        }
        Placed { address: u64::from(desc[10]) | u64::from(desc[11]) << 32, write, resource, view }
    }
}

impl View {
    /// The serial of the resource the view shows, if it shows one.
    pub fn resource(&self) -> Option<u64> {
        match *self {
            View::Shader { resource, .. } | View::Unordered { resource, .. } | View::Target { resource, .. } => {
                (resource != 0).then_some(resource)
            }
            _ => None,
        }
    }
}

const TAG: u32 = u32::from_le_bytes(*b"vdrV");
pub const RECORD_BYTES: usize = 12;

/// The bytes of a slot: which view, and which life of that number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Record {
    pub id: u32,
    pub generation: u32,
}

impl Record {
    pub fn encode(self) -> [u8; RECORD_BYTES] {
        let mut bytes = [0; RECORD_BYTES];
        bytes[..4].copy_from_slice(&TAG.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.id.to_le_bytes());
        bytes[8..].copy_from_slice(&self.generation.to_le_bytes());
        bytes
    }

    /// The record in a slot's first bytes; `None` for a slot we did not
    /// write (zeroes, or anything else).
    pub fn decode(slot: &[u8]) -> Option<Record> {
        let word = |at: usize| Some(u32::from_le_bytes(slot.get(at..at + 4)?.try_into().ok()?));
        (word(0)? == TAG).then_some(Record { id: word(4)?, generation: word(8)? })
    }
}

#[derive(Debug, Default)]
pub struct Table {
    /// By number: its generation, and the view while it is alive.
    views: Vec<(u32, Option<View>)>,
    by_view: HashMap<View, u32>,
    by_resource: HashMap<u64, Vec<u32>>,
    free: Vec<u32>,
}

impl Table {
    /// The record of `view`: the one it already has, or a new one.
    pub fn intern(&mut self, view: View) -> Record {
        if let Some(&id) = self.by_view.get(&view) {
            return Record { id, generation: self.views[id as usize].0 };
        }
        let id = match self.free.pop() {
            Some(id) => {
                self.views[id as usize].1 = Some(view);
                id
            }
            None => {
                self.views.push((1, Some(view)));
                (self.views.len() - 1) as u32
            }
        };
        self.by_view.insert(view, id);
        if let Some(resource) = view.resource() {
            self.by_resource.entry(resource).or_default().push(id);
        }
        Record { id, generation: self.views[id as usize].0 }
    }

    /// The view a record names, if that life of the number is still on.
    pub fn get(&self, record: Record) -> Option<View> {
        let &(generation, view) = self.views.get(record.id as usize)?;
        view.filter(|_| generation == record.generation)
    }

    /// A resource was freed: its views are forgotten, and their numbers
    /// start a new life. How many.
    pub fn forget_resource(&mut self, resource: u64) -> usize {
        let ids = self.by_resource.remove(&resource).unwrap_or_default();
        for &id in &ids {
            let entry = &mut self.views[id as usize];
            if let Some(view) = entry.1.take() {
                self.by_view.remove(&view);
            }
            entry.0 = entry.0.wrapping_add(1).max(1);
            self.free.push(id);
        }
        ids.len()
    }

    pub fn live(&self) -> usize {
        self.by_view.len()
    }
}

/// Bytes per slot by heap type (views, samplers, render targets, depth,
/// the console's unbounded samplers).
pub fn increment(kind: u32) -> Option<u32> {
    [32, 16, 128, 128, 16].get(kind as usize).copied()
}

/// The slots of a heap (`count` slots of `step` bytes from `start`) that
/// the byte ranges `pieces` touch, joined: what to decode again after the
/// title wrote those bytes.
pub fn slots_in(pieces: &[crate::memory::Span], start: u64, step: u32, count: u32) -> Vec<std::ops::Range<u32>> {
    let mut out: Vec<std::ops::Range<u32>> = Vec::new();
    let step = u64::from(step.max(1));
    for piece in pieces {
        let Some(piece) = piece.clip(crate::memory::Span::new(start, step * u64::from(count))) else {
            continue;
        };
        let first = ((piece.start - start) / step) as u32;
        let end = (piece.end() - start).div_ceil(step) as u32;
        match out.last_mut() {
            Some(last) if last.end >= first => last.end = last.end.max(end),
            _ => out.push(first..end),
        }
    }
    out
}

/// A target view's format, mip and array slice, from PC's view
/// descriptions (`None`: the resource's own format, mip 0, slice 0).
/// Dimensions we do not serve (multisampled, 3D slices) are named.
pub fn target_parts(desc: Option<[u32; 6]>, depth: bool) -> Result<(u32, u32, u32), &'static str> {
    let Some(desc) = desc else {
        return Ok((0, 0, 0));
    };
    // A depth view has a flags word before its union.
    let (dimension, at) = (desc[1], if depth { 3 } else { 2 });
    let (texture_2d, array_2d) = if depth { (3, 4) } else { (4, 5) };
    if dimension == texture_2d {
        Ok((desc[0], desc[at], 0))
    } else if dimension == array_2d {
        Ok((desc[0], desc[at], desc[at + 1]))
    } else {
        Err("a target view that is not of a 2D texture or of one slice of a 2D array")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Span;

    #[test]
    fn a_slot_names_its_view_and_copies_as_bytes() {
        let mut table = Table::default();
        let view = View::Shader { resource: 7, desc: Some([28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]) };
        let record = table.intern(view);
        // The title copies the slot's 32 bytes to another slot.
        let mut slot = [0u8; 32];
        slot[..RECORD_BYTES].copy_from_slice(&record.encode());
        let copied = slot;
        assert_eq!(Record::decode(&copied), Some(record));
        assert_eq!(table.get(record), Some(view));
        assert_eq!(Record::decode(&[0u8; 32]), None, "an empty slot");
        assert_eq!(Record::decode(&slot[..8]), None, "a short read");
    }

    #[test]
    fn one_view_written_many_times_is_held_once() {
        let mut table = Table::default();
        let sampler = View::Sampler([0x15, 1, 1, 1, 0, 16, 0, 0, 0, 0, 0, 0, 0x7f7f_ffff]);
        let first = table.intern(sampler);
        for _ in 0..1000 {
            assert_eq!(table.intern(sampler), first);
        }
        assert_eq!(table.live(), 1);
        assert_ne!(table.intern(View::Constants { address: 0x1000, size: 256 }), first);
    }

    #[test]
    fn a_freed_resources_views_are_forgotten_and_stale_slots_show_nothing() {
        let mut table = Table::default();
        let old = table.intern(View::Shader { resource: 3, desc: None });
        let target = table.intern(View::Target { resource: 3, desc: None, depth: false });
        let other = table.intern(View::Shader { resource: 4, desc: None });
        assert_eq!(table.forget_resource(3), 2);
        assert_eq!(table.get(old), None);
        assert_eq!(table.get(target), None);
        assert!(table.get(other).is_some());
        // The number is reused, in a new life: the stale slot stays empty.
        let new = table.intern(View::Shader { resource: 9, desc: None });
        assert!([old.id, target.id].contains(&new.id));
        assert_ne!(new.generation, old.generation);
        assert_eq!(table.get(old), None);
        assert_eq!(table.live(), 2);
    }

    #[test]
    fn a_placed_views_stack_bytes_do_not_make_it_another_view() {
        let mut resource = [0u32; 14];
        (resource[0], resource[4], resource[6], resource[7]) = (3, 256, 64, 0x1_0001);
        let mut desc = [0u32; 16];
        (desc[0], desc[1], desc[2], desc[5]) = (98, 4, 0x1688, 1);
        (desc[10], desc[11]) = (0x2261_0000, 0xe);
        let clean = Placed::of(false, resource, &desc);
        assert_eq!(clean.address, 0xe_2261_0000);
        (resource[1], resource[13], desc[3], desc[8], desc[9], desc[14]) = (7, 8, 9, 10, 11, 12);
        assert_eq!(Placed::of(false, resource, &desc), clean);
        desc[4] = 1;
        assert_ne!(Placed::of(false, resource, &desc), clean, "the first level is the view's");
    }

    #[test]
    fn written_bytes_map_to_whole_slots_inside_the_heap() {
        let start = 0x10_0000;
        // Bytes of slots 2 and 3, a byte of slot 3 again, and far beyond.
        let pieces = [Span::new(start + 70, 30), Span::new(start + 100, 1), Span::new(start + 4096, 64), Span::new(1, 2)];
        assert_eq!(slots_in(&pieces, start, 32, 100), vec![2..4]);
        assert_eq!(slots_in(&pieces, start, 32, 200), vec![2..4, 128..130]);
        assert_eq!(slots_in(&[Span::new(start, 4096)], start, 16, 8), vec![0..8]);
    }

    #[test]
    fn target_views_give_their_mip_and_slice() {
        assert_eq!(target_parts(None, false), Ok((0, 0, 0)));
        assert_eq!(target_parts(Some([28, 4, 2, 0, 0, 0]), false), Ok((28, 2, 0)));
        assert_eq!(target_parts(Some([28, 5, 1, 3, 1, 0]), false), Ok((28, 1, 3)));
        assert_eq!(target_parts(Some([40, 3, 0, 1, 0, 0]), true), Ok((40, 1, 0)));
        assert!(target_parts(Some([28, 6, 0, 0, 0, 0]), false).is_err());
    }
}
