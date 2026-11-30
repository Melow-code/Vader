//! Watches the PC's memory and the card's, on a thread of its own.
//!
//! The sweep that lets go of what nothing needs runs with the submissions. A
//! PC that pages makes them rare, which is when memory has to be let go: this
//! thread looks once a second whatever the submissions do, lets go of spares
//! at the edge and says where the memory is (`memory watch` in the log: at
//! each change of state, every minute, every ten seconds past the edge).
//! `VICTORY_MEMORY_WATCH=0`: no thread.

use std::sync::atomic::{AtomicU8, Ordering};

#[cfg(windows)]
const MIB: u64 = 1 << 20;

/// How near the edge the PC and the card are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum State {
    #[default]
    Easy = 0,
    /// Physical memory or commit is near its end, or the card at its budget.
    Short = 1,
    /// The next allocations may fail, or the PC pages to go on.
    Edge = 2,
}

/// What was looked at, in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub physical_free: u64,
    pub commit_left: u64,
    /// The card's own memory in use, and its budget; 0: not known.
    pub card_used: u64,
    pub card_budget: u64,
    /// The PC's memory shared with the card in use, and the most of it.
    pub shared_used: u64,
    pub shared_budget: u64,
}

/// The state `s` is in with `floor` bytes of physical memory kept, after
/// `was`: a state is left once a quarter more than its line is there again.
pub fn state(was: State, s: Sample, floor: u64) -> State {
    const GIB: u64 = 1 << 30;
    let at_least = |line: State| {
        // Further lines while in the state already.
        let wide = |bytes: u64| if was >= line { bytes + bytes / 4 } else { bytes };
        let (physical, commit, shared) = match line {
            State::Edge => (floor / 2, 3 * GIB / 2, 97),
            _ => (floor, 4 * GIB, 92),
        };
        let shared_line = s.shared_budget / 100 * if was >= line { shared - 2 } else { shared };
        let card_line = if was >= line { s.card_budget / 100 * 98 } else { s.card_budget };
        s.physical_free < wide(physical)
            || s.commit_left < wide(commit)
            || s.shared_budget > 0 && s.shared_used >= shared_line
            || line == State::Short && s.card_budget > 0 && s.card_used >= card_line
    };
    if at_least(State::Edge) {
        State::Edge
    } else if at_least(State::Short) {
        State::Short
    } else {
        State::Easy
    }
}

static STATE: AtomicU8 = AtomicU8::new(0);

/// The state as of the last look.
pub fn now() -> State {
    match STATE.load(Ordering::Relaxed) {
        0 => State::Easy,
        1 => State::Short,
        _ => State::Edge,
    }
}

/// Whether a line is said: `since` ms after the last one.
pub fn says(was: State, now: State, since_ms: u64) -> bool {
    was != now || since_ms >= if now == State::Edge { 10_000 } else { 60_000 }
}

/// Starts the thread, once.
#[cfg(windows)]
pub(crate) fn start() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        if std::env::var_os("VICTORY_MEMORY_WATCH").is_some_and(|v| v == "0") {
            return;
        }
        let made = std::thread::Builder::new().name("victory-memory".into()).spawn(|| {
            let Some(host) = crate::host::host() else { return };
            let floor = crate::memprofile::keeps().physical_floor_mb * MIB;
            let (mut was, mut said) = (State::Easy, 0u64);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let Some(status) = crate::residency::memory_status() else { continue };
                let card = host.video_memory().unwrap_or_default();
                let sample = Sample {
                    physical_free: status.ullAvailPhys,
                    commit_left: status.ullAvailPageFile,
                    card_budget: card[0],
                    card_used: card[1],
                    shared_budget: card[2],
                    shared_used: card[3],
                };
                let now = state(was, sample, floor);
                STATE.store(now as u8, Ordering::Relaxed);
                crate::residency::refresh();
                crate::targets_book::note();
                let freed = if crate::memprofile::edge() { crate::host::let_spares_go() } else { 0 };
                let ms = crate::host::now_ms();
                if says(was, now, ms.saturating_sub(said)) || freed >= 64 * MIB {
                    said = ms;
                    say(now, sample, freed);
                }
                was = now;
            }
        });
        if made.is_err() {
            tracing::warn!("no thread to watch the memory");
        }
    });
}

#[cfg(windows)]
fn say(state: State, s: Sample, freed: u64) {
    let mb = |b: u64| b / MIB;
    let (working, private) = process();
    let [uploads, scratch] = crate::host::spares();
    let (copies, windows, arenas) = crate::shadow::card_bytes_now();
    let line = format!(
        "memory watch: {state:?}; the process {} MB in memory, {} MB private; the PC {} MB free, {} MB left to commit; the card {} of {} MB, \
         shared with it {} of {} MB; ours: mirrors of card buffers {} MB pageable, card buffers {} + {} + {} MB, textures the title fills {} MB, \
         holes of their blocks {} MB, texture staging {} MB, spare copy sources {} MB, spare list scratch {} MB; let go now {} MB",
        mb(working),
        mb(private),
        mb(s.physical_free),
        mb(s.commit_left),
        mb(s.card_used),
        mb(s.card_budget),
        mb(s.shared_used),
        mb(s.shared_budget),
        mb(crate::shadow::PRIVATE_CPU_BYTES.load(Ordering::Relaxed)),
        mb(copies),
        mb(windows),
        mb(arenas),
        mb(crate::resource::KINDS[1].load(Ordering::Relaxed)),
        mb(crate::pool::places::census()[0]),
        mb(crate::texture::live_staging_bytes()),
        mb(uploads),
        mb(scratch),
        mb(freed),
    );
    if state == State::Edge {
        tracing::warn!("{line}");
    } else {
        tracing::info!("{line}");
    }
}

/// The process's bytes in physical memory, and committed.
#[cfg(windows)]
fn process() -> (u64, u64) {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut c = PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    (c.WorkingSetSize as u64, c.PagefileUsage as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1 << 30;
    const MB: u64 = 1 << 20;
    const FLOOR: u64 = GIB;

    fn easy() -> Sample {
        Sample {
            physical_free: 8 * GIB,
            commit_left: 20 * GIB,
            card_used: 6 * GIB,
            card_budget: 7 * GIB,
            shared_used: 3 * GIB,
            shared_budget: 8 * GIB,
        }
    }

    #[test]
    fn each_of_the_four_can_be_the_one_that_is_short() {
        let at = |s| state(State::Easy, s, FLOOR);
        assert_eq!(at(easy()), State::Easy);
        assert_eq!(at(Sample { physical_free: GIB - 1, ..easy() }), State::Short);
        assert_eq!(at(Sample { physical_free: GIB / 2 - 1, ..easy() }), State::Edge);
        assert_eq!(at(Sample { commit_left: 3 * GIB, ..easy() }), State::Short);
        assert_eq!(at(Sample { commit_left: GIB, ..easy() }), State::Edge);
        assert_eq!(at(Sample { card_used: 7 * GIB, ..easy() }), State::Short);
        assert_eq!(at(Sample { shared_used: 7_700 * MB, ..easy() }), State::Short);
        assert_eq!(at(Sample { shared_used: 8_000 * MB, ..easy() }), State::Edge);
        // A card that is not known is never short.
        let none = Sample { card_used: 0, card_budget: 0, shared_used: 0, shared_budget: 0, ..easy() };
        assert_eq!(at(none), State::Easy);
    }

    #[test]
    fn a_state_is_left_a_quarter_past_its_line() {
        let s = |mb: u64| Sample { physical_free: mb * MB, ..easy() };
        assert_eq!(state(State::Easy, s(1_100), FLOOR), State::Easy);
        assert_eq!(state(State::Short, s(1_100), FLOOR), State::Short);
        assert_eq!(state(State::Short, s(1_300), FLOOR), State::Easy);
        assert_eq!(state(State::Edge, s(600), FLOOR), State::Edge);
        assert_eq!(state(State::Short, s(600), FLOOR), State::Short);
        assert_eq!(state(State::Edge, s(700), FLOOR), State::Short);
    }

    #[test]
    fn the_line_is_said_at_a_change_and_now_and_then() {
        assert!(says(State::Easy, State::Short, 0) && says(State::Edge, State::Easy, 0));
        assert!(!says(State::Easy, State::Easy, 59_000) && says(State::Easy, State::Easy, 60_000));
        assert!(!says(State::Edge, State::Edge, 9_000) && says(State::Edge, State::Edge, 10_000));
    }
}
