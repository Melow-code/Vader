//! Review of work/neo-memory: what is parked against a list written plainly,
//! and the whole turn of park, return and recycled memory against what a
//! title sees.
use std::collections::{BTreeMap, BTreeSet, HashMap};

use super::*;

struct Random(u64);

impl Random {
    fn of(&mut self, n: u64) -> u64 {
        // xorshift*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) % n
    }
    fn one_in(&mut self, n: u64) -> bool {
        self.of(n) == 0
    }
}

/// [`Parked`] is a map from slots to textures, whatever is done to it.
#[test]
fn parked_is_a_map_of_slots() {
    for seed in 1..40u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut parked = Parked::new();
        let mut plain: HashMap<(usize, u32), usize> = HashMap::new();
        let sorted = |v: Vec<(usize, u32)>| v.into_iter().collect::<BTreeSet<_>>();
        for _ in 0..4000 {
            let (heap, index, texture) =
                (0x100 * (1 + random.of(4) as usize), random.of(40) as u32, 0x7000 + random.of(12) as usize);
            match random.of(20) {
                0..=11 => {
                    let new = plain.insert((heap, index), texture).is_none();
                    assert_eq!(parked.park(heap, index, texture), new);
                }
                12..=14 => {
                    let mut marked: Vec<u32> = (0..random.of(6)).map(|_| random.of(40) as u32).collect();
                    marked.sort_unstable();
                    let want: BTreeSet<_> = plain.keys().copied().filter(|k| marked.contains(&k.1)).collect();
                    plain.retain(|k, _| !want.contains(k));
                    let got = parked.read(&marked);
                    assert_eq!(got.len(), want.len(), "each once");
                    assert_eq!(sorted(got), want);
                }
                15..=17 => {
                    let want: BTreeSet<_> = plain.iter().filter(|e| *e.1 == texture).map(|e| *e.0).collect();
                    plain.retain(|_, t| *t != texture);
                    assert_eq!(sorted(parked.back(texture)), want);
                }
                18 => {
                    plain.retain(|k, _| k.0 != heap);
                    parked.purge(heap);
                }
                _ if random.one_in(8) => {
                    let want: BTreeSet<_> = plain.drain().map(|e| e.0).collect();
                    assert_eq!(sorted(parked.all()), want);
                }
                _ => {}
            }
            assert_eq!(parked.len(), plain.len());
            // Both ways round say the same.
            let by_texture: BTreeMap<_, _> =
                parked.by_texture.iter().flat_map(|(&t, s)| s.iter().map(move |&s| (s, t))).collect();
            assert_eq!(by_texture, parked.by_slot);
            assert!(parked.by_texture.values().all(|s| !s.is_empty()));
        }
    }
}

/// What a texture's memory holds: what the fingerprint reads, and what it
/// does not.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Content {
    windows: u64,
    between: u64,
}

struct Texture {
    memory: Content,
    /// The host copy: its first level, and what was uploaded.
    copy: Option<(u32, Content)>,
    went: Option<LetGo>,
    used: u64,
}

#[derive(Clone, Copy)]
struct Slot {
    texture: usize,
    first: u32,
    shows: Option<Content>,
    queued: bool,
    /// Frames on end in which a shader read it and it showed nothing.
    black: u64,
    /// The frame the title last wrote it in.
    written: u64,
}

const SLOTS: usize = 64;
const TEXTURES: usize = 24;

/// Frames a shader may read a slot that shows nothing before it shows its
/// texture: the frame of the read, up to `every` to the next copy, the card's
/// `lag`, the submission that finds it, the pass, and (a second slot of the
/// same texture) one pass more.
fn at_most(every: u64, lag: u64) -> u64 {
    every + lag + 4
}

/// The queue's pass, slot eviction and the marks as `draw.rs`, `resource.rs`
/// and `feedback.rs` put them together, with a title that looks around,
/// writes its records again, streams other textures into the same memory and
/// throws its heap away. Checked in every frame:
/// - a slot read for longer than [`at_most`] shows its texture;
/// - a slot never shows bytes its texture's copy does not hold;
/// - what was streamed in (and is told apart by the fingerprint) and whose
///   record was written then is shown before any shader reads it;
/// - what is let go is what no shader read for the idle time.
///
/// `between`: a texture may also be let go between what is streamed into its
/// memory and the pass that sees its records (the finding below).
fn turn(seed: u64, every: u64, lag: u64, between: bool) -> (u64, u64, u64) {
    let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let idle = 40;
    let seen = Seen::new(SLOTS.next_multiple_of(32));
    let mut parked = Parked::new();
    let mut heap = 0x1000usize;
    let mut next = 1u64;
    let content = |next: &mut u64| {
        *next += 1;
        Content { windows: *next, between: *next }
    };
    let mut textures: Vec<Texture> =
        (0..TEXTURES).map(|_| Texture { memory: content(&mut next), copy: None, went: None, used: 0 }).collect();
    let mut slots: Vec<Slot> = (0..SLOTS)
        .map(|i| Slot {
            texture: i % TEXTURES,
            first: if i % 7 == 3 { 2 } else { 0 },
            shows: None,
            queued: true,
            black: 0,
            written: 0,
        })
        .collect();
    let mut marks = vec![0u32; SLOTS / 32];
    let mut in_flight: Vec<(u64, Vec<u32>)> = Vec::new();
    let mut due = 0u64;
    let mut reads: BTreeSet<usize> = (0..6).collect();
    let mut read_at = vec![std::collections::VecDeque::new(); SLOTS];
    let (mut parks, mut returns, mut recycled) = (0, 0, 0);
    let mut outage = 0u64;
    for frame in 1..6000u64 {
        if random.one_in(12) {
            let out = random.of(SLOTS as u64) as usize;
            if !reads.remove(&out) {
                reads.insert(out);
            }
            if reads.len() > 12 {
                let first = *reads.iter().next().unwrap();
                reads.remove(&first);
            }
        }
        // The title writes a record again, or another into the slot.
        if random.one_in(4) {
            let i = random.of(SLOTS as u64) as usize;
            if random.one_in(5) && !reads.contains(&i) {
                slots[i].texture = random.of(TEXTURES as u64) as usize;
                slots[i].first = if random.one_in(5) { 2 } else { 0 };
                slots[i].shows = None;
            }
            slots[i].queued = true;
            slots[i].written = frame;
        }
        // It streams something else into a texture's memory; then it writes
        // its records. (Seldom only between what the fingerprint reads.)
        let mut fresh = None;
        if random.one_in(30) {
            let t = random.of(TEXTURES as u64) as usize;
            let new = content(&mut next);
            let collide = random.one_in(10);
            textures[t].memory = Content { windows: if collide { textures[t].memory.windows } else { new.windows }, ..new };
            for s in slots.iter_mut().filter(|s| s.texture == t) {
                s.queued = true;
                s.written = frame;
            }
            fresh = (!collide).then_some(t);
            recycled += 1;
        }
        // The heap goes, another comes, at the same address or not.
        if random.one_in(900) {
            parked.purge(heap);
            assert_eq!(parked.len(), 0);
            if random.one_in(2) {
                heap += 0x1000;
            }
            for s in &mut slots {
                (s.shows, s.queued, s.black) = (None, true, 0);
            }
        }
        // Sometimes no copy lands for a long time.
        if outage == 0 && random.one_in(1500) {
            outage = 300 + random.of(400);
        }
        outage = outage.saturating_sub(1);
        // The sweep.
        let cutoff = frame.saturating_sub(idle);
        if frame > idle && random.one_in(3) && seen.covers(cutoff, frame, fresh_frames(every)) {
            for (t, texture) in textures.iter_mut().enumerate() {
                let of: Vec<usize> = (0..SLOTS).filter(|&i| slots[i].texture == t && slots[i].shows.is_some()).collect();
                let Some((first, _)) = texture.copy else { continue };
                if texture.used > cutoff
                    || !between && fresh == Some(t)
                    || of.is_empty()
                    || of.iter().any(|&i| seen.since(i as u32, cutoff)) {
                    continue;
                }
                for &i in &of {
                    // (The last frames' reads are not known yet.)
                    let known = cutoff + 1..frame.saturating_sub(fresh_frames(every));
                    assert!(
                        !read_at[i].iter().any(|f| known.contains(f)),
                        "seed {seed} frame {frame}: slot {i}, read in the idle time, is let go"
                    );
                    slots[i].shows = None;
                    parked.park(heap, i as u32, t);
                }
                texture.copy = None;
                texture.went = Some(LetGo { frame, first, print: texture.memory.windows });
                parks += 1;
            }
        }
        // The submission: what landed, and the next copy.
        let mut found = Vec::new();
        if outage == 0 {
            in_flight.retain(|(at, words)| {
                let landed = at + lag <= frame;
                if landed {
                    found.extend(seen.land(words.iter().copied(), *at));
                }
                !landed
            });
        }
        let again = if seen.stale(frame, STALE_FRAMES) { parked.all() } else { parked.read(&found) };
        for (h, i) in again {
            assert_eq!(h, heap, "a slot of a heap that is gone");
            slots[i as usize].queued = true;
        }
        if frame >= due && in_flight.len() < 3 {
            in_flight.push((frame, std::mem::replace(&mut marks, vec![0; SLOTS / 32])));
            due = frame + every;
        }
        // The pass.
        for i in 0..SLOTS {
            if !std::mem::take(&mut slots[i].queued) {
                continue;
            }
            let (t, first) = (slots[i].texture, slots[i].first);
            let texture = &mut textures[t];
            if let Some(went) = texture.went {
                let unread = seen.covers(went.frame, frame, STALE_FRAMES) && !seen.since(i as u32, went.frame);
                match went.asked(first, unread, || Some(texture.memory.windows)) {
                    Asked::Parked => {
                        slots[i].shows = None;
                        parked.park(heap, i as u32, t);
                        continue;
                    }
                    Asked::New => texture.went = None,
                    Asked::Made => {}
                }
            }
            texture.used = frame;
            let had = texture.copy.is_some_and(|(from, _)| from <= first);
            if !had {
                texture.copy = Some((first, texture.memory));
                if texture.went.take().is_some() {
                    returns += 1;
                }
                for (h, j) in parked.back(t) {
                    assert_eq!(h, heap);
                    slots[j as usize].queued = true;
                }
            } else {
                texture.copy = texture.copy.map(|(from, _)| (from, texture.memory));
            }
            slots[i].shows = Some(texture.memory);
        }
        if let Some(t) = fresh {
            for (i, s) in slots.iter().enumerate().filter(|(_, s)| s.texture == t && !s.queued) {
                assert_eq!(s.shows, Some(textures[t].memory), "seed {seed} frame {frame}: slot {i} of what was streamed in waits for a read");
            }
        }
        // The card.
        for &i in &reads {
            marks[i / 32] |= 1 << (i % 32);
            read_at[i].push_back(frame);
            if read_at[i].len() > 64 {
                read_at[i].pop_front();
            }
            let s = &mut slots[i];
            match s.shows {
                Some(shown) => {
                    s.black = 0;
                    // Old contents only where nothing told of new ones.
                    if shown != textures[s.texture].memory {
                        assert!(shown.windows == textures[s.texture].memory.windows || s.queued || s.written < frame);
                    }
                }
                None => {
                    s.black += 1;
                    let most = at_most(every, lag) + if outage > 0 || seen.stale(frame, lag + 2 * every) { STALE_FRAMES + 450 } else { 0 };
                    assert!(s.black <= most, "seed {seed} frame {frame}: slot {i} black for {} frames", s.black);
                }
            }
        }
        for i in 0..SLOTS {
            if !reads.contains(&i) {
                slots[i].black = 0;
            }
        }
    }
    (parks, returns, recycled)
}

#[test]
fn what_is_parked_comes_back_when_it_is_read() {
    let mut sum = (0, 0, 0);
    for seed in 1..16 {
        for (every, lag) in [(1, 1), (4, 2), (4, 6), (16, 3)] {
            let (a, b, c) = turn(seed, every, lag, false);
            sum = (sum.0 + a, sum.1 + b, sum.2 + c);
        }
    }
    eprintln!("REVIEW: textures let go {}, back {}, memory recycled {}", sum.0, sum.1, sum.2);
    assert!(sum.0 > 1000 && sum.1 > 500 && sum.2 > 1000, "{sum:?}");
}

/// The fingerprint is taken of the memory as the copy goes, not of what the
/// copy was filled with: what the title streamed in just before is taken for
/// what was let go, and waits for a shader to read it (black until then).
#[test]
#[ignore = "finding: LetGo::print is the memory's at eviction, not the upload's"]
fn what_is_streamed_in_before_the_old_copy_goes_is_shown_unread() {
    for seed in 1..60 {
        turn(seed, 4, 2, true);
    }
}

/// Every way round a slot's bit: set, landed, found, in any order of copies,
/// as a list of (slot, frame) says.
#[test]
fn what_was_seen_is_the_latest_copy_that_found_it() {
    for seed in 1..40u64 {
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let seen = Seen::new(128);
        let mut plain: HashMap<u32, u64> = HashMap::new();
        let mut landed: Vec<u64> = Vec::new();
        for _ in 0..300 {
            let frame = random.of(500);
            let words: Vec<u32> = (0..5).map(|_| if random.one_in(3) { random.of(1 << 31) as u32 } else { 0 }).collect();
            let got = seen.land(words.iter().copied(), frame);
            let want: Vec<u32> = (0..128).filter(|s| words[*s as usize / 32] >> (s % 32) & 1 == 1).collect();
            assert_eq!(got, want, "past the slots nothing, below them every one");
            for s in want {
                let e = plain.entry(s).or_insert(0);
                *e = (*e).max(frame + 1);
            }
            landed.push(frame);
            for _ in 0..20 {
                let (slot, cutoff) = (random.of(140) as u32, random.of(520));
                let want = slot >= 128 || plain.get(&slot).is_some_and(|&f| f > cutoff + 1);
                assert_eq!(seen.since(slot, cutoff), want);
                let (now, within) = (random.of(900), random.of(300));
                let last = *landed.iter().max().unwrap();
                assert_eq!(seen.stale(now, within), now > last + within);
                assert_eq!(seen.covers(cutoff, now, within), landed[0] <= cutoff && now <= last + within);
            }
        }
    }
}
