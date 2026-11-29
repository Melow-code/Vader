//! When a texture picked by index is looked at again after its upload, apart
//! from the card: no host GPU needed, so it is tested without one.
//!
//! The title writes a texture's view and may fill, or write again, the
//! texture's memory afterwards with nothing to tell of it. So an uploaded
//! texture's memory is looked at again a few times (`crate::draw`), by a
//! fingerprint; only one found changed is uploaded again.
//!
//! What arrives late comes from the disk and from the title's threads, by the
//! clock. Counted in frames, the five looks came 0.1, 0.5, 1.9, 5.9 and 19 s
//! after the upload at 30 frames a second, 0.4, 1.6, 5.6, 18 and 58 s at 10,
//! and were over after 10 s at 60. Here they come at the first of these times
//! whatever the frame rate, with a sixth behind them (59 s), so that no frame
//! rate looks for less long than the slow ones did.
//!
//! What this does for a slow frame rate is little: the waits grow about
//! threefold, and 10 frames a second are a third of 30, so the old looks there
//! are the new ones but for the first. It is one look more, 0.1 s after the
//! upload, not another picture. `VICTORY_HEAP_RECHECK_FRAMES=1`: counted in
//! frames, as before.
//!
//! The report that asked for this (ProjectLeonida/mandy issue 2608: heads
//! stay black at 12 to 14 frames a second) found one spacing that helped,
//! twice the frames, where one a little wider or narrower did not. That is no
//! measure of a schedule: a look late or early is a texture shown late or
//! early, not one lost, unless the looks end before the write or cannot see
//! it ([`print_before`]).

use std::sync::OnceLock;

/// Frames after a whole upload at which its memory is looked at again, each
/// counted from the look before.
const FRAMES: [u64; 5] = [4, 12, 40, 120, 400];

/// The same in milliseconds: those frames' times at the console's 30 a
/// second, and one more look ([`crate::recheck`]).
const AFTER_MS: [u64; 6] = [133, 400, 1_333, 4_000, 13_333, 40_000];

/// The look count of a slot a look found changed ([`Looks::painted_ms`]).
pub(crate) const PAINTED: u8 = u8::MAX;

/// How the title's frames came lately: the middle one of their last times.
/// (Not the mean: a frame of seconds while a place loads would make every
/// wait one frame, and the looks would be over in six.)
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pace {
    last: Option<(u64, u64)>,
    times: [f32; Self::KEPT],
    noted: usize,
}

impl Pace {
    const KEPT: usize = 31;
    /// 30 frames a second, until frames were seen.
    const FIRST_MS: f32 = 1000.0 / 30.0;

    pub(crate) const fn new() -> Pace {
        Pace { last: None, times: [0.0; Self::KEPT], noted: 0 }
    }

    /// `frame` is under way at `now_ms` (any number of times a frame).
    pub(crate) fn note(&mut self, frame: u64, now_ms: u64) {
        match self.last {
            Some((at, ms)) if frame > at => {
                // (Frames without a pass in them shared what they took.)
                let each = now_ms.saturating_sub(ms) as f32 / (frame - at) as f32;
                self.times[self.noted % Self::KEPT] = each;
                self.noted += 1;
                self.last = Some((frame, now_ms));
            }
            Some(_) => {}
            None => self.last = Some((frame, now_ms)),
        }
    }

    /// What a frame takes, in milliseconds (1 at least).
    fn frame_ms(&self) -> f32 {
        let mut times = self.times;
        let known = &mut times[..self.noted.min(Self::KEPT)];
        if known.is_empty() {
            return Self::FIRST_MS;
        }
        known.sort_unstable_by(f32::total_cmp);
        known[known.len() / 2].max(1.0)
    }

    /// The frames that begin within `ms` milliseconds (1 at least).
    fn frames_in(&self, ms: u64) -> u64 {
        ((ms as f32 / self.frame_ms()).round() as u64).max(1)
    }
}

/// The looks at uploaded textures: when the next one is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Looks {
    /// Counted in frames, as before.
    pub(crate) by_frames: bool,
    /// Milliseconds between further looks once the usual ones are through (0:
    /// none), as long as the slot shows this texture.
    pub(crate) every_ms: u64,
    /// Milliseconds between looks at a texture a look found changed with
    /// nothing to tell of it (0: the usual looks from the first on).
    pub(crate) painted_ms: u64,
}

impl Looks {
    /// The run's, from its switches:
    ///
    /// - `VICTORY_HEAP_RECHECK_FRAMES=1`: counted in frames;
    /// - `VICTORY_HEAP_RECHECK_EVERY_MS=<ms>` (0, off): a look every so often
    ///   for good. Characters' skin and clothes are streamed in and rewritten
    ///   long after their views are written, and a change after the last look
    ///   stays on the card for the rest of the run. Each of some ten thousand
    ///   slots is then looked at for good, 48 KiB a look, ahead of the first
    ///   uploads: every 10 s (10000) is what Project Mandy does by default at
    ///   30 frames a second; a third of that took it from 13 frames a second
    ///   to 3 to 6, with the textures it uploaded again (issue 2608 there).
    ///   After fxceless/victory-fork, from RyanCase94 920423a9, GPL-3.0.
    /// - `VICTORY_PAINTED_EVERY_MS=<ms>` (0, off): a texture found changed is
    ///   one the title paints through another view of its pages, again and
    ///   again, 13 to 53 frames after its upload and later; between the looks
    ///   it is shown as it was. Looked at on that beat for good, at its memory
    ///   under any slot. Project Mandy: 8 frames, 267 ms at 30 a second. After
    ///   trustno1-coder/VIctory-NVIDIA cbf5d68d and 76db3ec3 (Chris James), as
    ///   in Project Mandy 8fb974878, GPL-3.0.
    pub(crate) fn of_the_run() -> Looks {
        static RUN: OnceLock<Looks> = OnceLock::new();
        *RUN.get_or_init(|| {
            let ms = |name: &str| {
                std::env::var(name).ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0).min(600_000)
            };
            Looks {
                by_frames: std::env::var_os("VICTORY_HEAP_RECHECK_FRAMES").is_some_and(|v| v == "1"),
                every_ms: ms("VICTORY_HEAP_RECHECK_EVERY_MS"),
                painted_ms: ms("VICTORY_PAINTED_EVERY_MS"),
            }
        })
    }

    /// Frames from an upload to the first look at what it was made from.
    pub(crate) fn first(&self, pace: &Pace) -> u64 {
        if self.by_frames { FRAMES[0] } else { pace.frames_in(AFTER_MS[0]) }
    }

    /// Frames from the look number `looks` (0 the first), which found the
    /// memory as it was, to the next, and that one's number. None: the last.
    pub(crate) fn next(&self, looks: u8, pace: &Pace) -> Option<(u64, u8)> {
        if looks == PAINTED && self.painted_ms > 0 {
            return Some((pace.frames_in(self.painted_ms), PAINTED));
        }
        let after = usize::from(looks).saturating_add(1);
        let usual = if self.by_frames {
            FRAMES.get(after).copied()
        } else {
            AFTER_MS.get(after).map(|&ms| pace.frames_in(ms))
        };
        match (usual, self.every_ms) {
            (Some(wait), _) => Some((wait, looks + 1)),
            (None, 0) => None,
            // (The count stays: past the usual looks.)
            (None, every) => Some((pace.frames_in(every), looks)),
        }
    }

    /// Frames from an upload to its first look and that look's number.
    /// `changed`: the look that led to the upload found the memory changed
    /// (looked at again in the next frame if `soon`); `painted`: memory found
    /// painted before.
    pub(crate) fn after_upload(&self, changed: bool, soon: bool, painted: bool, pace: &Pace) -> (u64, u8) {
        let wait = if changed && soon { 1 } else { self.first(pace) };
        if self.painted_ms > 0 && (changed || painted) {
            (wait.min(pace.frames_in(self.painted_ms)), PAINTED)
        } else {
            (wait, 0)
        }
    }
}

/// The memory (start addresses) of textures a look found painted
/// ([`Looks::painted_ms`]): one uploaded there again starts at that pace under
/// whatever slot (the mark is a slot's, and a slot written again loses it). At
/// most [`Painted::MOST`] addresses; memory used for another texture costs
/// that one a look now and then.
#[derive(Debug, Default)]
pub(crate) struct Painted(std::collections::BTreeSet<u64>);

impl Painted {
    const MOST: usize = 4096;

    pub(crate) const fn new() -> Painted {
        Painted(std::collections::BTreeSet::new())
    }

    pub(crate) fn note(&mut self, at: u64) {
        if self.0.len() >= Self::MOST && !self.0.contains(&at) {
            self.0.clear();
        }
        self.0.insert(at);
    }

    pub(crate) fn holds(&self, at: u64) -> bool {
        self.0.contains(&at)
    }
}

/// The memory an upload was made from and its fingerprint, for the looks
/// after it: `before` is the one taken before anything read that memory for
/// the upload, `read` where the upload reads (address, bytes).
///
/// Taken once the upload had read it, as before, the fingerprint was of what
/// came in between too: a texture whose last bytes landed while it was read
/// was uploaded without them, and every look after found the memory just as
/// its fingerprint said, so it stayed so until something wrote the slot. (The
/// more a frame streams and the longer its reads take, the more textures.)
/// Taken before, at worst a look uploads a texture once for nothing. Of other
/// memory than was looked at before (a staging buffer of more levels than
/// this view's) it is taken now, as before: no fingerprint at all would have
/// such a texture uploaded at every look.
///
/// `VICTORY_PRINT_AFTER=1`: taken after (`now` takes it), as before.
pub(crate) fn print_before(
    before: Option<(u64, u64, u64)>,
    read: (u64, u64),
    after: bool,
    now: impl FnOnce(u64, u64) -> u64,
) -> (u64, u64, u64) {
    let (at, len) = read;
    match before {
        Some((a, n, print)) if (a, n) == read && !after => (at, len, print),
        _ => (at, len, now(at, len)),
    }
}

/// `VICTORY_PRINT_AFTER=1` ([`print_before`]).
pub(crate) fn print_after() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PRINT_AFTER").is_some_and(|v| v == "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const USUAL: Looks = Looks { by_frames: false, every_ms: 0, painted_ms: 0 };
    const BY_FRAMES: Looks = Looks { by_frames: true, every_ms: 0, painted_ms: 0 };

    fn at_rate(fps: f64) -> Pace {
        let mut pace = Pace::new();
        for frame in 0..100u64 {
            pace.note(frame, (frame as f64 * 1000.0 / fps) as u64);
        }
        pace
    }

    /// The times (ms after the upload) of all looks that find nothing.
    fn looks(of: Looks, pace: &Pace, fps: f64) -> Vec<f64> {
        let mut at = of.first(pace);
        let mut looks = 0;
        let mut times = vec![at as f64 * 1000.0 / fps];
        while let Some((wait, next)) = of.next(looks, pace) {
            (at, looks) = (at + wait, next);
            times.push(at as f64 * 1000.0 / fps);
            if times.len() > 50 {
                break;
            }
        }
        times
    }

    /// The looks come at the same times whatever the frame rate, to a frame.
    #[test]
    fn looks_come_by_the_clock() {
        let want = [133.0, 533.0, 1_866.0, 5_866.0, 19_199.0, 59_199.0];
        for fps in [10.0, 12.5, 14.0, 30.0, 60.0] {
            let got = looks(USUAL, &at_rate(fps), fps);
            assert_eq!(got.len(), want.len());
            for (look, (got, want)) in got.iter().zip(want).enumerate() {
                let off = (got - want).abs();
                let allowed = (look + 1) as f64 * 1000.0 / fps + want * 0.04;
                assert!(off <= allowed, "{fps} fps, look {look}: {got:.0} ms, not {want:.0}");
            }
        }
    }

    /// At the console's 30 they are the frames they were.
    #[test]
    fn at_thirty_frames_the_looks_are_as_before() {
        let pace = at_rate(30.0);
        let before = looks(BY_FRAMES, &pace, 30.0);
        let now = looks(USUAL, &pace, 30.0);
        assert_eq!(before.len(), 5);
        for (a, b) in before.iter().zip(&now) {
            assert!((a - b).abs() <= a * 0.04 + 34.0, "{before:?} {now:?}");
        }
    }

    /// What is written after an upload stays unseen for at most the same time
    /// at every frame rate (a wait, to a frame), and is looked for at least
    /// as long as when the looks were counted in frames at 10 a second.
    #[test]
    fn a_change_is_seen_within_the_same_time_at_any_rate() {
        for fps in [10.0, 12.0, 14.0, 20.0, 30.0, 60.0] {
            let pace = at_rate(fps);
            let (before, now) = (looks(BY_FRAMES, &pace, fps), looks(USUAL, &pace, fps));
            for (look, wait) in now.windows(2).enumerate() {
                let longest = AFTER_MS[look + 1] as f64 * 1.04 + 1000.0 / fps;
                assert!(wait[1] - wait[0] <= longest, "{fps} fps, look {look}: {now:?}");
            }
            assert!(now[5] >= before[4] && now[5] >= 57_000.0, "{fps} fps: {now:?} {before:?}");
        }
    }

    /// A frame of seconds does not make the waits a frame long: the looks
    /// would be over before the place has loaded.
    #[test]
    fn a_hitch_does_not_bring_the_looks_forward() {
        let mut pace = at_rate(12.0);
        pace.note(100, 8_300 + 5_000);
        assert_eq!(pace.frames_in(4_000), 48);
        // Frames that stay slow do change it.
        for frame in 101..140u64 {
            pace.note(frame, 13_300 + (frame - 100) * 500);
        }
        assert_eq!(pace.frames_in(4_000), 8);
    }

    /// Several passes a frame, frames without a pass, and no frame at all.
    #[test]
    fn the_pace_is_per_frame() {
        let mut pace = Pace::new();
        assert_eq!(pace.frames_in(133), 4);
        for frame in 0..60u64 {
            for pass in 0..4 {
                pace.note(frame * 2, frame * 200 + pass * 10);
            }
        }
        assert_eq!(pace.frames_in(1_000), 10, "a pass each second frame of 100 ms");
        // (Time that does not go on is no division by nothing.)
        let mut still = Pace::new();
        for frame in 0..60 {
            still.note(frame, 7);
        }
        assert_eq!(still.frames_in(133), 133);
    }

    #[test]
    fn the_frames_form_is_what_it_was() {
        for fps in [10.0, 30.0] {
            let pace = at_rate(fps);
            let mut waits = vec![BY_FRAMES.first(&pace)];
            let mut looks = 0;
            while let Some((wait, next)) = BY_FRAMES.next(looks, &pace) {
                waits.push(wait);
                looks = next;
            }
            assert_eq!(waits, FRAMES);
        }
    }

    /// The beat goes on for good; off, the looks end.
    #[test]
    fn further_looks_go_on_if_asked_for() {
        let pace = at_rate(10.0);
        let beat = Looks { every_ms: 10_000, ..USUAL };
        assert_eq!(beat.next(5, &pace), Some((100, 5)));
        assert_eq!(USUAL.next(5, &pace), None);
        assert_eq!(BY_FRAMES.next(4, &pace), None);
        assert_eq!(Looks { every_ms: 10_000, ..BY_FRAMES }.next(4, &pace), Some((100, 4)));
        // A slot marked painted in a run that does not ask for it: no look
        // count past the last, and none of ours overflows.
        assert_eq!(USUAL.next(PAINTED, &pace), None);
        assert_eq!(Looks { every_ms: 10_000, ..USUAL }.next(PAINTED, &pace), Some((100, PAINTED)));
    }

    /// One found changed is looked at on the beat for good if asked for, and
    /// else as any upload.
    #[test]
    fn a_painted_texture_keeps_its_pace() {
        let pace = at_rate(10.0);
        let painted = Looks { painted_ms: 267, ..USUAL };
        assert_eq!(painted.after_upload(false, true, false, &pace), (1, 0));
        assert_eq!(painted.after_upload(true, true, false, &pace), (1, PAINTED));
        assert_eq!(painted.next(PAINTED, &pace), Some((3, PAINTED)));
        assert_eq!(painted.after_upload(false, true, true, &pace).1, PAINTED);
        assert_eq!(USUAL.after_upload(true, true, true, &pace), (1, 0));
        assert_eq!(USUAL.after_upload(true, false, false, &at_rate(30.0)), (4, 0));
    }

    #[test]
    fn painted_memory_is_remembered_within_bounds() {
        let mut painted = Painted::new();
        for at in 0..Painted::MOST as u64 {
            painted.note(at);
        }
        painted.note(7);
        assert!(painted.holds(0), "one known already makes no room");
        painted.note(1 << 40);
        assert!(painted.holds(1 << 40) && !painted.holds(0));
    }

    /// A texture whose last bytes land while it is uploaded is found changed
    /// by the first look; by a fingerprint taken after, it never was.
    #[test]
    fn what_lands_while_a_texture_is_read_is_seen() {
        let print = |memory: &[u8]| memory.iter().fold(0u64, |p, &b| p.wrapping_mul(0x100_0000_01b3) ^ u64::from(b)) | 1;
        let mut memory = vec![0u8; 64];
        let read = (0x1000, memory.len() as u64);
        let before = Some((read.0, read.1, print(&memory)));
        let uploaded = memory.clone();
        memory[40] = 8; // lands now
        let found = |after| {
            let (_, _, kept) = print_before(before, read, after, |_, _| print(&memory));
            print(&memory) != kept
        };
        assert_ne!(uploaded, memory);
        assert!(found(false), "the texture keeps what it was uploaded with");
        assert!(!found(true), "(as before)");
    }

    /// Of the memory looked at before, that look's; of any other, one taken
    /// now (no texture is uploaded again and again for want of one).
    #[test]
    fn a_print_of_other_memory_is_taken_now() {
        let now = |at: u64, len: u64| at * 1000 + len;
        assert_eq!(print_before(Some((16, 8, 99)), (16, 8), false, |_, _| unreachable!()), (16, 8, 99));
        assert_eq!(print_before(Some((16, 8, 99)), (16, 4), false, now), (16, 4, 16_004));
        assert_eq!(print_before(None, (16, 4), false, now), (16, 4, 16_004));
        assert_eq!(print_before(Some((16, 8, 99)), (16, 8), true, now), (16, 8, 16_008));
    }
}

#[cfg(test)]
mod review_mandy {
    use super::*;

    const USUAL: Looks = Looks { by_frames: false, every_ms: 0, painted_ms: 0 };

    /// At any frame rate there is, an unchanged texture costs six looks, no
    /// two in one frame, and the queue lets go of it.
    #[test]
    fn six_looks_and_no_more_at_any_rate() {
        for ms in [1u64, 4, 7, 16, 33, 66, 100, 250, 1_000, 5_000, 60_000] {
            let mut pace = Pace::new();
            for frame in 0..64 {
                pace.note(frame, frame * ms);
            }
            let (mut looks, mut look, mut frames) = (1, 0u8, USUAL.first(&pace));
            assert!(frames >= 1);
            while let Some((wait, next)) = USUAL.next(look, &pace) {
                assert!(wait >= 1 && next == look + 1);
                (frames, look, looks) = (frames + wait, next, looks + 1);
            }
            assert_eq!(looks, 6, "{ms} ms");
            assert!(frames * ms >= 57_000, "{ms} ms: over after {} ms", frames * ms);
        }
    }

    /// The pace follows a rate that changes within its 31 frames, and half of
    /// them are enough; a clock or a count that goes back changes nothing.
    #[test]
    fn the_pace_takes_the_rate_of_the_last_frames() {
        let mut pace = Pace::new();
        let mut now = 0;
        for frame in 0..40 {
            now += 16;
            pace.note(frame, now);
        }
        assert_eq!(pace.frames_in(1_600), 100);
        for frame in 40..56 {
            now += 100;
            pace.note(frame, now);
        }
        assert_eq!(pace.frames_in(1_600), 16);
        let before = pace.frame_ms();
        pace.note(3, now + 5_000);
        pace.note(55, now + 9_000);
        assert_eq!(pace.frame_ms(), before, "a frame before, or the same one");
        pace.note(56, 0);
        assert!(pace.frames_in(u64::from(u32::MAX)) > 0 && pace.frame_ms() >= 1.0);
    }

    /// One that lands after the print and before the read is uploaded, and
    /// looked at once for nothing: the next upload's print is the memory's.
    #[test]
    fn a_print_taken_before_costs_one_look_at_most() {
        let mut memory = 1u64;
        let mut uploads = 0;
        let mut kept = 0;
        for turn in 0..10 {
            if turn == 0 || memory != kept {
                let before = memory;
                if turn == 0 {
                    memory = 2; // before the read
                }
                kept = print_before(Some((0, 8, before)), (0, 8), false, |_, _| memory).2;
                uploads += 1;
            }
        }
        assert_eq!(uploads, 2);
    }
}
