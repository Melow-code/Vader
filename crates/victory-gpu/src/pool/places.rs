//! Textures of the queue placed in what is free inside the blocks there are,
//! while the card is at the queue's line (`VICTORY_TEXTURE_PLACES`: `1`
//! always, `0` never; unset, once the holes of the blocks hold as much as the
//! memory profile says, [`crate::memprofile::Keeps::places_over_mb`], until
//! they hold less than half of it; a number of 2 and more, as many MB).
//!
//! The queue's rule ([`crate::resource::room`]) weighs bytes: with the card
//! at its line no new texture is made, whatever lies free in the blocks. On
//! an 11 GB card (two logs of 2026-11-29) 150-290 MB and 700-790 MB of blocks
//! lay free while 8,000-20,000 slots waited for textures of some 78 KB.
//! A texture cut from such a place takes none of the card's memory that the
//! process does not hold already.
//!
//! While a thread is in a [`Scope`], [`super::texture`] cuts from a block
//! that is there or gives nothing: no block, no block made ahead and no
//! allocation of its own is made. The cut is the reservation: it is made
//! under the pool's lock, as every other.
//!
//! What is left alone:
//! - blocks with nothing in them: they are the ones made ahead
//!   ([`super::ahead`]) for textures that cannot wait;
//! - blocks that are not ripe ([`super::Ripe`]);
//! - pieces that rest ([`super::REST`]): not free yet;
//! - [`KEEP`] bytes in wide ranges, for those that cannot wait (draws that
//!   read a texture through a table ask no room) and for large ones that do.
//!
//! The smallest range a texture fits in is taken, so that small textures
//! leave the wide ranges whole.
//!
//! This rule alone makes nothing the card has to hold. It does leave fewer
//! places to those that ask no room, which may make a block sooner for it:
//! why it waits for holes that hold much.

use super::*;
use std::cell::Cell;

/// Ranges of this many bytes and more are wide.
pub(super) const WIDE: u64 = 1 << 20;
/// Bytes in wide ranges small textures leave (large ones: half of it).
pub(super) const KEEP: u64 = 64 << 20;

/// From how many bytes in holes on places are looked for: 0 always, `None`
/// never.
fn from() -> Option<u64> {
    static FROM: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *FROM.get_or_init(|| {
        let asked = std::env::var("VICTORY_TEXTURE_PLACES").ok();
        let from = from_asked(asked.as_deref(), crate::memprofile::keeps().places_over_mb);
        super::on().then_some(from).flatten()
    })
}

/// [`from`] with the switch's value and the profile's number of MB.
pub(super) fn from_asked(asked: Option<&str>, profile_mb: u64) -> Option<u64> {
    match asked.map(str::trim) {
        Some("0") => None,
        Some("1") => Some(0),
        Some(t) => Some(t.parse::<u64>().unwrap_or(profile_mb) << 20),
        None => (profile_mb > 0).then_some(profile_mb << 20),
    }
}

pub(crate) fn on() -> bool {
    from().is_some()
}

/// Whether the holes hold enough for places to be looked for now.
pub(crate) fn worth() -> bool {
    static OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match from() {
        None => false,
        Some(0) => true,
        Some(from) => {
            let open = opens(OPEN.load(Ordering::Relaxed), census()[0], from);
            OPEN.store(open, Ordering::Relaxed);
            open
        }
    }
}

/// [`worth`] with `holes` bytes against `from`, having been `open`.
pub(super) fn opens(open: bool, holes: u64, from: u64) -> bool {
    holes >= if open { from / 2 } else { from }
}

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static SHORT: Cell<bool> = const { Cell::new(false) };
}

/// This thread's textures are cut from blocks there are, until dropped.
/// Not nested.
pub(crate) struct Scope(std::marker::PhantomData<*const ()>);

impl Scope {
    pub(crate) fn enter() -> Scope {
        ACTIVE.set(true);
        SHORT.set(false);
        Scope(std::marker::PhantomData)
    }

    /// Whether a texture found no place since the scope began.
    pub(crate) fn short(&self) -> bool {
        SHORT.get()
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.set(false);
    }
}

pub(crate) fn active() -> bool {
    ACTIVE.get()
}

/// A texture of this scope found no place.
pub(crate) fn mark_short() {
    SHORT.set(true);
}

/// Textures placed so and their bytes, and those that found no place, since
/// the start.
static PLACED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

pub(crate) fn placed() -> [u64; 3] {
    PLACED.each_ref().map(|n| n.load(Ordering::Relaxed))
}

/// A piece of a block there is, and the memory it lies in.
pub(super) fn take_there<B: Clone>(pool: &'static Mutex<Pool<B>>, len: u64, align: u64, ripe: Ripe) -> Option<(Piece, B, bool)> {
    let mut p = lock(pool);
    let taken = p.cut_placed(len, align, now(), ripe).and_then(|(i, start)| p.taken(i, start, len, ripe));
    drop(p);
    match &taken {
        Some(_) => {
            PLACED[0].fetch_add(1, Ordering::Relaxed);
            PLACED[1].fetch_add(len, Ordering::Relaxed);
        }
        None => {
            PLACED[2].fetch_add(1, Ordering::Relaxed);
        }
    }
    taken
}

/// How the free bytes of the texture blocks lie: in blocks with something
/// in them, the part of it in wide ranges, in blocks with nothing in them,
/// and of pieces that rest ([`super::texture_room`] counts all but the
/// second, and what a thread has cut and not made yet).
pub(crate) fn census() -> [u64; 4] {
    let p = lock(&TEXTURES);
    let mut out = [0, 0, 0, p.resting.iter().map(|(.., piece)| piece.len).sum()];
    for block in p.blocks.iter().flatten() {
        if block.free.whole(BLOCK) {
            out[2] += BLOCK;
            continue;
        }
        for &len in block.free.0.values() {
            out[0] += len;
            out[1] += if len >= WIDE { len } else { 0 };
        }
    }
    out
}

/// Bytes of pieces that came free in the texture blocks since the start:
/// what has no place now may have one once it grows.
pub(crate) fn freed() -> u64 {
    let mut p = lock(&TEXTURES);
    p.rested(now());
    p.freed
}

/// [`Pool::no_place`]: what `freed`, `added` and the finished submissions
/// were, and the fewest bytes that found no place then.
pub(super) type NoPlace = Option<((u64, u64, u64), u64)>;

impl<B: Clone> Pool<B> {
    /// Cuts `len` bytes from a ripe block that holds something: the
    /// smallest range they fit in. `None`: no such place, or only one that
    /// is kept.
    pub(super) fn cut_placed(&mut self, len: u64, align: u64, now: u64, ripe: Ripe) -> Option<(usize, u64)> {
        if len == 0 || len > BLOCK / 2 {
            return None;
        }
        self.rested(now);
        // What found no place finds none now if nothing came free, no block
        // came and none grew ripe since; nor does a larger piece.
        let since = (self.freed, self.added, ripe.finished);
        let kind = usize::from(len >= WIDE) * 2 + usize::from(align > 4096);
        if self.no_place[kind].is_some_and(|(at, least)| at == since && len >= least) {
            return None;
        }
        let found = self.look_for_place(len, align, ripe);
        if found.is_none() {
            let least = self.no_place[kind].filter(|n| n.0 == since).map_or(len, |n| n.1.min(len));
            self.no_place[kind] = Some((since, least));
        }
        found
    }

    fn look_for_place(&mut self, len: u64, align: u64, ripe: Ripe) -> Option<(usize, u64)> {
        let (mut free, mut wide) = (0u64, 0u64);
        // The range's bytes, the block, the range's start.
        let mut best: Option<(u64, usize, u64)> = None;
        for (i, block) in self.blocks.iter().enumerate() {
            let Some(block) = block else { continue };
            if !ripe.is(block) || block.free.whole(BLOCK) {
                continue;
            }
            for (&start, &size) in &block.free.0 {
                free += size;
                wide += if size >= WIDE { size } else { 0 };
                if start.next_multiple_of(align) + len <= start + size && best.is_none_or(|b| (size, i, start) < b) {
                    best = Some((size, i, start));
                }
            }
        }
        let (size, i, start) = best?;
        let keep = if len < WIDE { KEEP } else { KEEP / 2 };
        // (A wide range cut is counted as wide no more.)
        let wide_left = if size >= WIDE { wide - size } else { wide };
        if free - len < keep || (size >= WIDE && wide_left < keep) {
            return None;
        }
        let at = self.blocks[i].as_mut()?.free.take_in(start, len, align)?;
        self.free_bytes -= len;
        Some((i, at))
    }
}

impl Ranges {
    /// The lowest place in the range at `start`.
    pub(super) fn take_in(&mut self, start: u64, len: u64, align: u64) -> Option<u64> {
        let size = *self.0.get(&start)?;
        let at = start.next_multiple_of(align);
        if at + len > start + size {
            return None;
        }
        self.0.remove(&start);
        if at > start {
            self.0.insert(start, at - start);
        }
        if at + len < start + size {
            self.0.insert(at + len, start + size - at - len);
        }
        Some(at)
    }
}
