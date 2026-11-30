//! Which windows of title memory outside buffers are asked for the most, and
//! (`VICTORY_WINDOW_HEAT=1`; off by default) those in the card's memory.
//!
//! The room for windows on the card ([`super::window_card_most`]) goes to
//! whoever asks first and is never given again while the window is used. On
//! an 11 GB card 907 MB went while the world loaded, and the card read what
//! was asked of the other 4,400 MB over the bus from then on, whatever the
//! title drew: 430 MB a frame came in over it, of which some 40 were sent by
//! us, at 5.6 GB/s by the median and 11.7 at the most (PCIe 3.0 x16 full),
//! the card 93 % busy at 121 W with its memory at 8 % (run 2, RTX 2080 Ti,
//! 12-16 frames a second).
//!
//! Asks (of draws and of views made) are counted per window whatever the
//! switch says, and the frame line says how many of them windows on the card
//! answered, and how many the same room would answer with the windows asked
//! for the most. That says whether the switch is worth anything before it is
//! set. An ask is not a byte: what a draw reads of a window is the shader's
//! business and not known here.
//!
//! Against it, on another card: NotRexed (Project Mandy, docs/findings.md) had
//! half the windows in card memory the CPU maps and saw no difference (RTX 4060
//! Ti, 94.1 against 93.4 ms), and lost 9 ms with 345 windows given a side on
//! the card, whose bytes were then sent up. Both went there as they were made,
//! not by use; here the windows on the card are no more than before.
//!
//! With the switch, once a second, a few windows change places: a window that
//! is asked for at least twice as often by its size takes the place of the
//! coldest ones on the card. The copy is not moved: the table of windows lets
//! go of it, and the next ask makes another, on the side that is due. What was
//! recorded with the old one keeps it and brings it up to date, as a list does
//! with a window that was replaced by a longer one ([`super::tails`]).
//!
//! A descriptor slot goes on showing the old one until it is written again,
//! and a draw that reads through it finds the window by its address, which is
//! the new one. So the new one knows the copy it came in the place of as long
//! as anything but that copy itself holds its buffer, and whatever a list
//! declares of the new one (a refresh, shader writes) it declares of the old
//! one too ([`Heat::older`], asked in `HostList::defer_refresh`,
//! `HostList::defer_gpu_write` and where a heap's pass adds its refreshes).
//! Windows shaders ever wrote, or an unordered view was ever made of, do not
//! move at all: what is written through a view picked from the heap is declared
//! by nobody (`crate::picked`), and only the copy it was written in has it.
//!
//! A window only moves if something asks for it: no ask, no new copy. One on
//! the card that nothing asks for and nothing holds is let go of where its room
//! is wanted, and one a slot shows stays (the slot would keep its memory).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use super::Shadow;

/// Windows that move in a second, in bytes.
const MOVED_MOST: u64 = 96 << 20;

/// A window takes a place on the card from windows asked for at most one
/// in this many times as often by their size.
const COLDER: u64 = 2;

/// Old copies that slots still show, at most: past that nothing moves.
const OLDER_MOST: u64 = 64;

pub(super) fn on() -> bool {
    #[cfg(test)]
    if tests::ON.load(Relaxed) {
        return true;
    }
    static FROM: OnceLock<Option<std::time::Instant>> = OnceLock::new();
    FROM.get_or_init(|| {
        let after = after(&std::env::var("VICTORY_WINDOW_HEAT").ok()?)?;
        Some(std::time::Instant::now() + std::time::Duration::from_secs(after))
    })
    .is_some_and(|from| std::time::Instant::now() >= from)
}

/// The switch's value: `0` off, `1` from the start, a larger number from that
/// many seconds on: the frame lines before and behind that moment, in one
/// place of the title, are the two sides of one run.
fn after(value: &str) -> Option<u64> {
    match value.trim() {
        "0" => None,
        value => Some(value.parse().ok().filter(|&n| n > 1).unwrap_or(0)),
    }
}

/// What is known of a window.
#[derive(Default)]
pub(crate) struct Heat {
    /// Asks since the last look; and what the looks made of them.
    asks: AtomicU64,
    mean: AtomicU64,
    /// The copy this one came in the place of, while slots may show it, and
    /// the looks since.
    has_older: AtomicBool,
    older: Mutex<Option<(Arc<Shadow>, u32)>>,
    /// An unordered access view of it was made.
    unordered: AtomicBool,
}

impl Heat {
    /// Under the table's lock. (Some thousand times a frame.)
    pub(super) fn asked(&self) {
        self.asks.fetch_add(1, Relaxed);
    }

    /// A slot shows an unordered access view of it.
    pub(crate) fn shown_unordered(&self) {
        self.unordered.store(true, Relaxed);
    }

    /// The copy this one came in the place of, if a slot shows it: what is
    /// declared of this one is declared of it too.
    pub(crate) fn older(&self) -> Option<Arc<Shadow>> {
        if !self.has_older.load(Relaxed) {
            return None;
        }
        let older = self.older.lock().unwrap_or_else(|e| e.into_inner());
        older.as_ref().map(|(o, _)| o.clone())
    }

    /// A look: the copy that nothing shows any more is let go of.
    fn look_at_older(&self, gone: &mut Vec<Arc<Shadow>>) -> bool {
        if !self.has_older.load(Relaxed) {
            return false;
        }
        let mut older = self.older.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((o, looks)) = older.as_mut() {
            *looks += 1;
            // (Two looks: a thread that found it just before it was replaced
            // has made its slot long since.)
            if *looks > 2 && crate::host::references(&o.buffer) == 1 {
                gone.extend(older.take().map(|o| o.0));
            }
        }
        self.has_older.store(older.is_some(), Relaxed);
        older.is_some()
    }
}

/// A window, as a look sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Seen {
    key: (u64, u64),
    card: bool,
    asks: u64,
    heat: u64,
    /// It may change places: the next ask makes it on the other side.
    free: bool,
    /// On the card, with nothing that asks for it or holds it: it may be let go of.
    idle: bool,
}

impl Seen {
    /// Asks by size, for comparing.
    fn density(&self) -> u64 {
        (u128::from(self.heat) * (1 << 30) / u128::from(self.key.1.max(1))) as u64
    }
}

/// The asks that `room` bytes of the windows `of` picks would answer, the hottest by size first.
fn answered(seen: &[Seen], room: u64, of: impl Fn(&Seen) -> bool) -> u64 {
    let mut all: Vec<&Seen> = seen.iter().filter(|s| of(s)).collect();
    all.sort_by_key(|s| std::cmp::Reverse((s.density(), s.key)));
    let mut left = room;
    all.iter()
        .filter(|s| {
            let fits = s.key.1 <= left;
            left -= if fits { s.key.1 } else { 0 };
            fits
        })
        .map(|s| s.asks)
        .sum()
}

/// What a look moves.
#[derive(Debug, Default, PartialEq, Eq)]
struct Moves {
    to_card: Vec<(u64, u64)>,
    off_card: Vec<(u64, u64)>,
}

/// The windows to move: `now` is the room on the card this moment, `soon`
/// with what is leaving it already gone (what leaves now can be used by a
/// later look only: its memory goes when the last list that names it has run).
fn moves(seen: &[Seen], mut now: u64, mut soon: u64, most: u64) -> Moves {
    let mut out = Moves::default();
    let pick = |card: bool| seen.iter().filter(move |s| s.card == card);
    let mut hot: Vec<&Seen> = pick(false).filter(|s| s.free && s.heat > 0).collect();
    hot.sort_by_key(|s| std::cmp::Reverse((s.density(), s.key)));
    let mut cold: Vec<&Seen> = pick(true).filter(|s| s.free || s.idle).collect();
    cold.sort_by_key(|s| (s.density(), s.key));
    let mut cold = cold.into_iter().peekable();
    let mut moved = 0;
    for s in hot {
        let len = s.key.1;
        if moved + len > most {
            break;
        }
        if len <= now {
            (now, soon) = (now - len, soon.saturating_sub(len));
            out.to_card.push(s.key);
            moved += len;
            continue;
        }
        while soon < len
            && let Some(c) = cold.next_if(|c| c.density().saturating_mul(COLDER) < s.density())
        {
            soon += c.key.1;
            moved += c.key.1;
            out.off_card.push(c.key);
        }
        if soon < len {
            // Nothing on the card is that much colder, for this one or a colder one.
            break;
        }
        // Its place is kept for it: the next look gives it.
        soon -= len;
    }
    out
}

/// Windows taken out of the table whose next copy goes to the card (`true`)
/// or to the PC's memory, with their copy so far.
static DUE: Mutex<Option<HashMap<(u64, u64), (bool, Arc<Shadow>)>>> = Mutex::new(None);

/// Whether the room on the card has been full: from then on, windows go there by heat alone.
static FULL: AtomicBool = AtomicBool::new(false);

/// Windows moved since the start: to the card, off it.
static MOVED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Old copies that slots still show, by the last look.
static OLDERS: AtomicU64 = AtomicU64::new(0);

/// Since the last frame line: asks, those windows on the card answered,
/// those the hottest windows in the same room would, and in twice the room.
static SHARES: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

std::thread_local! {
    /// The window being made on this thread is due on the card.
    static MAKING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Around the making of a window's copy.
pub(super) struct Making {
    key: (u64, u64),
    /// What was due of it.
    due: Option<(bool, Arc<Shadow>)>,
}

impl Making {
    /// The copy of window `key` is about to be made.
    pub(super) fn of(key: (u64, u64)) -> Making {
        let due = if on() {
            DUE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|due| due.remove(&key))
        } else {
            None
        };
        if let Some((true, _)) = due {
            MAKING.set(true);
        }
        Making { key, due }
    }

    /// Whether it changes places.
    pub(super) fn due(&self) -> bool {
        self.due.is_some()
    }

    /// The new copy takes the old one's place.
    pub(super) fn done(&mut self, shadow: &Shadow) {
        if let Some((_, old)) = self.due.take() {
            shadow.heat.mean.store(old.heat.mean.load(Relaxed), Relaxed);
            *shadow.heat.older.lock().unwrap_or_else(|e| e.into_inner()) = Some((old, 0));
            shadow.heat.has_older.store(true, Relaxed);
        }
    }
}

impl Drop for Making {
    fn drop(&mut self) {
        MAKING.set(false);
        // Not made after all: slots and lists may show the one it had.
        if let Some(due) = self.due.take() {
            DUE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(self.key, due);
        }
    }
}

/// For a window about to be made: `Some(true)` it goes to the card if the
/// windows' share has room, whatever else is on the card (windows that left
/// made that room); `Some(false)` it does not go there; `None` as without
/// the switch.
pub(super) fn verdict() -> Option<bool> {
    if MAKING.get() {
        return Some(true);
    }
    (on() && FULL.load(Relaxed)).then_some(false)
}

/// Whether window `s` may change places; `older`: a slot may show the copy it came in the place of.
fn free(s: &Shadow, older: bool) -> bool {
    !older && !s.mapped && !s.written.load(Relaxed) && !s.heat.unordered.load(Relaxed)
}

/// Once a second, with the table of windows held alone: counts, and with the
/// switch moves. Returns the copies to be let go of (lists may name them). `most`: the windows' room
/// on the card, `there`: the bytes of it taken, those leaving among them.
pub(super) fn look(map: &mut BTreeMap<(u64, u64), Arc<Shadow>>, most: u64, there: u64) -> Vec<Arc<Shadow>> {
    let mut gone = Vec::new();
    let mut due = DUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(due) = due.as_mut() {
        // What was due and not asked for since the last look stays as it was:
        // slots may show it.
        for (key, (_, old)) in due.drain() {
            map.entry(key).or_insert(old);
        }
    }
    let mut olders = 0;
    let seen: Vec<Seen> = map
        .iter()
        .filter(|(_, s)| !s.in_place())
        .map(|(&key, s)| {
            let asks = s.heat.asks.swap(0, Relaxed);
            let heat = (s.heat.mean.load(Relaxed) * 3 + asks * 16).div_ceil(4);
            s.heat.mean.store(heat, Relaxed);
            let older = s.heat.look_at_older(&mut gone);
            olders += u64::from(older);
            let card = s.card.is_some() || s.mapped;
            let mut free = free(s, older);
            // (A slot that shows it keeps the card's memory.)
            if card && free {
                free = crate::host::references(&s.buffer) == 1;
            }
            Seen {
                key,
                card,
                asks,
                heat,
                free: free && asks > 0,
                idle: free && card && asks == 0 && Arc::strong_count(s) == 1 && crate::host::long_ago(s.used.load(Relaxed), 1000, 4),
            }
        })
        .collect();
    OLDERS.store(olders, Relaxed);
    let on_card: u64 = seen.iter().filter(|s| s.card).map(|s| s.key.1).sum();
    let asks = [
        seen.iter().map(|s| s.asks).sum(),
        seen.iter().filter(|s| s.card).map(|s| s.asks).sum(),
        answered(&seen, on_card, |_| true),
        answered(&seen, 2 * on_card, |_| true),
    ];
    for (sum, more) in SHARES.iter().zip(asks) {
        sum.fetch_add(more, Relaxed);
    }
    if !on() || most == 0 {
        return gone;
    }
    let now = most.saturating_sub(there);
    // (Those mapped on the card are not of it: `window_mapped_most`.)
    let taken: u64 = map.iter().filter(|(_, s)| s.card.is_some()).map(|(key, _)| key.1).sum();
    let soon = most.saturating_sub(taken);
    // (Less than the window of an ask without a length.)
    if now < 2 * super::WINDOW {
        FULL.store(true, Relaxed);
    }
    if !FULL.load(Relaxed) || olders > OLDER_MOST {
        return gone;
    }
    let moves = moves(&seen, now, soon, MOVED_MOST);
    let due = due.get_or_insert_with(HashMap::new);
    for (keys, card) in [(&moves.to_card, true), (&moves.off_card, false)] {
        for key in keys {
            let Some(old) = map.remove(key) else { continue };
            MOVED[usize::from(!card)].fetch_add(1, Relaxed);
            if seen.iter().any(|s| s.key == *key && s.idle) {
                // (As the idle sweep lets it go, under the table's lock.)
                gone.push(old);
            } else {
                due.insert(*key, (card, old));
            }
        }
    }
    gone
}

/// With the frame line, over `frames` frames.
pub(crate) fn line(frames: f64) {
    let [asks, card, best, twice] = [0, 1, 2, 3].map(|i| SHARES[i].swap(0, Relaxed) as f64);
    if asks == 0.0 {
        return;
    }
    let share = |n: f64| 100.0 * n / asks;
    tracing::info!(
        "windows outside title buffers by heat: {:.0} asks per frame, {:.1} % of them of windows in the card's memory; the \
         hottest windows in the same room would have {:.1} %, in twice the room {:.1} % (VICTORY_WINDOW_HEAT=1 moves them: now {}); \
         moved since the start: {} to the card, {} off it; {} old copies still shown by slots",
        asks / frames,
        share(card),
        share(best),
        share(twice),
        if on() { "on" } else { "off" },
        MOVED[0].load(Relaxed),
        MOVED[1].load(Relaxed),
        OLDERS.load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// [`on`], for tests that move windows (one at a time).
    pub(super) static ON: AtomicBool = AtomicBool::new(false);

    /// The tests that use the table of what is due, one at a time.
    pub(super) static ALONE: Mutex<()> = Mutex::new(());

    /// A window is replaced while a slot shows its old copy: the old copy goes
    /// on being brought up to date with the new one, and is let go when nothing
    /// shows it any more.
    #[test]
    fn the_old_copy_is_kept_up_to_date_while_a_slot_shows_it() {
        let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        let Some(host) = crate::host::host() else {
            return;
        };
        // SAFETY: memory of our own that stays.
        let at = unsafe { VirtualAlloc(std::ptr::null(), 16 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
        assert_ne!(at, 0);
        let ask = at.next_multiple_of(crate::shadow::WINDOW) + 4096;
        let byte = |s: &Shadow| {
            // SAFETY: inside the copy's mapping (its CPU side, if it has two).
            unsafe { s.data.add((ask - s.start) as usize).read_volatile() }
        };
        let put = |shadow: &Arc<Shadow>, value: u8| {
            // SAFETY: inside the memory above.
            unsafe { std::ptr::write_bytes(ask as *mut u8, value, 256) };
            let list = host.new_list().unwrap();
            shadow.refresh(&list, ask, 256);
            list.close();
            host.execute(&[&list]);
        };
        let old = crate::shadow::find(ask, 256).expect("a window");
        put(&old, 0x11);
        assert_eq!(byte(&old), 0x11);
        // A descriptor slot keeps the buffer it shows.
        let slot = old.buffer.clone();
        let key = (old.start, old.len);
        {
            let mut map = crate::shadow::LOOSE.write().unwrap_or_else(|e| e.into_inner());
            let out = map.remove(&key).expect("in the table");
            DUE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(key, (false, out));
        }
        ON.store(true, Relaxed);
        let new = crate::shadow::find(ask, 256).expect("a window");
        ON.store(false, Relaxed);
        assert!(!Arc::ptr_eq(&old, &new));
        assert!(new.heat.older().is_some_and(|o| Arc::ptr_eq(&o, &old)));
        put(&new, 0x77);
        assert_eq!((byte(&new), byte(&old)), (0x77, 0x77), "what the slot shows is as it was");
        // Looks while the slot shows it, and after.
        let mut gone = Vec::new();
        for _ in 0..5 {
            assert!(new.heat.look_at_older(&mut gone));
        }
        drop(slot);
        assert!(!new.heat.look_at_older(&mut gone));
        assert!(gone.len() == 1 && new.heat.older().is_none());
    }

    const MIB: u64 = 1 << 20;

    fn seen(n: u64, mib: u64, card: bool, heat: u64) -> Seen {
        Seen { key: (n << 32, mib * MIB), card, asks: heat, heat, free: true, idle: false }
    }

    #[test]
    fn the_switch_says_from_when() {
        assert_eq!(["0", "1", "600", " 30 ", "on"].map(after), [None, Some(0), Some(600), Some(30), Some(0)]);
    }

    #[test]
    fn the_hottest_by_size_come_first() {
        let all = [seen(1, 6, true, 10), seen(2, 6, false, 100), seen(3, 12, false, 150), seen(4, 4, false, 1)];
        // 100 in 6 MiB is more by size than 150 in 12.
        assert_eq!(answered(&all, 6 * MIB, |_| true), 100);
        assert_eq!(answered(&all, 18 * MIB, |_| true), 250);
        // What does not fit is passed over, not the end.
        assert_eq!(answered(&all, 10 * MIB, |_| true), 101);
        assert_eq!(answered(&all, 64 * MIB, |s| s.card), 10);
    }

    /// A hot window asks a cold one off the card, and goes there when that one's memory is gone.
    #[test]
    fn a_hot_window_takes_a_cold_ones_place() {
        let all = [seen(1, 6, true, 1), seen(2, 6, true, 50), seen(3, 6, false, 100)];
        let first = moves(&all, 0, 0, 96 * MIB);
        assert_eq!(first, Moves { to_card: vec![], off_card: vec![(1 << 32, 6 * MIB)] });
        // The cold one is out of the table, its memory not gone yet: nothing moves.
        let next = [seen(2, 6, true, 50), seen(1, 6, false, 1), seen(3, 6, false, 100)];
        assert_eq!(moves(&next, 0, 6 * MIB, 96 * MIB), Moves::default());
        // Gone.
        assert_eq!(moves(&next, 6 * MIB, 6 * MIB, 96 * MIB), Moves { to_card: vec![(3 << 32, 6 * MIB)], off_card: vec![] });
    }

    #[test]
    fn nothing_moves_for_little_or_for_nothing() {
        // Not twice as hot.
        assert_eq!(moves(&[seen(1, 6, true, 60), seen(2, 6, false, 100)], 0, 0, 96 * MIB), Moves::default());
        // Not asked for at all, with room.
        assert_eq!(moves(&[seen(2, 6, false, 0)], 12 * MIB, 12 * MIB, 96 * MIB), Moves::default());
        // Not free: a slot shows it.
        let mut shown = seen(1, 6, true, 0);
        shown.free = false;
        assert_eq!(moves(&[shown, seen(2, 6, false, 100)], 0, 0, 96 * MIB), Moves::default());
        let mut shown = seen(2, 6, false, 100);
        shown.free = false;
        assert_eq!(moves(&[seen(1, 6, true, 0), shown], 12 * MIB, 12 * MIB, 96 * MIB), Moves::default());
    }

    #[test]
    fn a_look_moves_no_more_than_its_share() {
        let all: Vec<Seen> = (1..=40).map(|n| seen(n, 6, false, 100)).collect();
        let m = moves(&all, 1 << 30, 1 << 30, 96 * MIB);
        assert_eq!(m.to_card.len(), 16);
        // No more than there is room.
        assert_eq!(moves(&all, 13 * MIB, 13 * MIB, 96 * MIB).to_card.len(), 2);
    }

    /// What moved answers the next look's question: steady windows settle and stay.
    #[test]
    fn steady_windows_settle() {
        let mut all: Vec<Seen> = (0..32).map(|n| seen(n + 1, 6, n < 8, n * 10)).collect();
        let room = 8 * 6 * MIB;
        let mut last = u64::MAX;
        for _ in 0..40 {
            let on_card: u64 = all.iter().filter(|s| s.card).map(|s| s.key.1).sum();
            let m = moves(&all, room - on_card, room - on_card, 96 * MIB);
            last = (m.to_card.len() + m.off_card.len()) as u64;
            for s in &mut all {
                s.card = (s.card || m.to_card.contains(&s.key)) && !m.off_card.contains(&s.key);
            }
        }
        assert_eq!(last, 0, "windows go on changing places");
        assert!(all.iter().filter(|s| s.card).map(|s| s.key.1).sum::<u64>() <= room);
        let there: u64 = all.iter().filter(|s| s.card).map(|s| s.asks).sum();
        // The first eight had 280 of 4,960; the best eight have 2,200.
        assert!(there >= 2000, "{there}");
    }
}

#[cfg(test)]
mod review;
