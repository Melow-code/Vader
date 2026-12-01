//! Textures the title placed in its own memory, with no resource object.
//!
//! Forced by the title: its streamed and interface textures are views of
//! an address with a description (device method 0x230;
//! 924 such slots by the time the first screens show, `t011-a.log`
//! 20:51:08). The host needs something to upload them into, so each
//! address and description gets a resource of ours the first time a
//! draw reads one. It claims nothing in the ledger: the title reuses such
//! memory freely, and what it makes there next must not be refused over a
//! view of the past. Instead the owner is asked at each use.
//!
//! One that no draw has used for [`IDLE`] submissions is let go.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::{Backing, Resource, footprint, live};
use crate::abi::layout::{HeapProperties, ResourceDesc};
use crate::abi::object::Ref;
use crate::fence::Serial;
use crate::memory::class::Owner;
use crate::memory::{self, Span};

/// Submissions without a use after which a placed texture is let go.
const IDLE: u64 = 1800;

type Key = (u64, [u32; 14]);
static PLACED: Mutex<BTreeMap<Key, (Ref<Resource>, Serial)>> = Mutex::new(BTreeMap::new());

/// A resource description from its words.
pub fn description(words: &[u32; 14]) -> ResourceDesc {
    let long = |i: usize| u64::from(words[i]) | u64::from(words[i + 1]) << 32;
    ResourceDesc {
        dimension: words[0],
        pad: 0,
        alignment: long(2),
        width: long(4),
        height: words[6],
        depth_or_array_size: words[7] as u16,
        mip_levels: (words[7] >> 16) as u16,
        format: words[8],
        sample_count: words[9],
        sample_quality: words[10],
        layout: words[11],
        flags: words[12],
        pad2: 0,
    }
}

/// What a view of placed memory shows: a live resource of the title's that
/// stands there with the same shape, or the texture we keep for it.
pub fn texture(address: u64, words: &[u32; 14], now: Serial) -> Result<Ref<Resource>, String> {
    let desc = description(words);
    let same = |r: &ResourceDesc| {
        (r.dimension, r.width, r.height, r.depth_or_array_size) == (desc.dimension, desc.width, desc.height, desc.depth_or_array_size)
            && crate::format::made_in(r.format) == crate::format::made_in(desc.format)
    };
    if let Some(stands) = live::starting_at(address).into_iter().find(|r| r.owner() == Owner::Card && same(r.desc())) {
        return Ok(stands);
    }
    let shape = format!("{}x{} format {}", desc.width, desc.height, desc.format);
    match memory::with(|shared| shared.ledger.owner_of(address)) {
        None | Some(Owner::Title | Owner::Both) => {}
        Some(other @ Owner::Card) => {
            return Err(format!("a view of placed memory ({shape}) over bytes held as {other:?} in another shape"));
        }
    }
    let mut placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((held, used)) = placed.get_mut(&(address, *words)) {
        *used = now;
        return Ok(held.clone());
    }
    let info = footprint::of(&desc).map_err(|e| format!("a view of placed memory ({shape}): {e}"))?;
    let heap = HeapProperties { kind: 1, ..HeapProperties::default() };
    let made = Resource::unclaimed(desc, heap, Span::new(address, info.size), Backing::Placed);
    placed.insert((address, *words), (made.clone(), now));
    Ok(made)
}

/// Lets go of what nothing has used lately. How many are kept.
pub fn sweep(now: Serial) -> usize {
    // The references are dropped outside the lock: a resource's drop takes
    // other locks.
    let mut idle = Vec::new();
    let mut placed = PLACED.lock().unwrap_or_else(|e| e.into_inner());
    placed.retain(|_, (held, used)| {
        let keep = used.0 + IDLE >= now.0;
        if !keep {
            idle.push(held.clone());
        }
        keep
    });
    let kept = placed.len();
    drop(placed);
    drop(idle);
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(width: u32, format: u32) -> [u32; 14] {
        let mut w = [0; 14];
        (w[0], w[4], w[6], w[7], w[8], w[9]) = (3, width, 64, 0x1_0001, format, 1);
        w
    }

    #[test]
    fn a_description_reads_back_from_its_words() {
        let desc = description(&words(256, 98));
        assert_eq!((desc.dimension, desc.width, desc.height), (3, 256, 64));
        assert_eq!((desc.depth_or_array_size, desc.mip_levels, desc.format, desc.sample_count), (1, 1, 98, 1));
    }

    #[test]
    fn one_place_and_shape_is_one_texture_until_it_is_idle() {
        let address = 0x7000_0000_0000;
        let first = texture(address, &words(128, 98), Serial(1)).unwrap();
        assert_eq!((first.owner(), first.span().start), (Owner::Title, address));
        assert!(texture(address, &words(128, 98), Serial(2)).unwrap().same(&first));
        assert!(!texture(address, &words(64, 98), Serial(2)).unwrap().same(&first), "another shape");
        // It claims nothing: the title may make something else there.
        assert_eq!(memory::with(|s| s.ledger.owner_of(address)), None);
        let before = sweep(Serial(2));
        assert!(sweep(Serial(2 + IDLE + 1)) < before);
        assert!(!texture(address, &words(128, 98), Serial(9999)).unwrap().same(&first), "a new life");
        assert!(texture(address, &words(128, 20), Serial(9999)).is_ok(), "a shape is refused when it is filled, not here");
        assert!(texture(address, &words(128, 130), Serial(9999)).is_err(), "no layout");
    }

    #[test]
    fn a_target_standing_there_is_what_the_view_shows() {
        use crate::abi::iid;
        use crate::abi::object::{self, This};
        let desc = ResourceDesc { flags: 1, ..description(&words(512, 29)) };
        let heap = HeapProperties { kind: 1, ..HeapProperties::default() };
        let mut out: This = std::ptr::null();
        let hr =
            crate::resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &iid::RESOURCE, &mut out);
        assert_eq!(hr, object::S_OK);
        let target = Ref::<Resource>::of(out).unwrap();
        let start = target.span().start;
        assert!(texture(start, &words(512, 28), Serial(1)).unwrap().same(&target));
        assert!(texture(start, &words(512, 10), Serial(1)).unwrap_err().contains("held as Card"));
        object::release::<Resource>(out);
    }
}
