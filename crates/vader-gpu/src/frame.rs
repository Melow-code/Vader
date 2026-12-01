//! Frame pacing: the clock the title waits on.
//!
//! Forced by the title: it sets a frame interval, schedules frame events,
//! and blocks in `WaitFrameEventX` for each frame to begin; its main loop
//! polls the frame origin and its render thread waits for the flip before
//! a present (`docs/title-frame.md` 2.1). Without that clock it would
//! spin. The clock is ours: ticks at the interval from the moment the
//! interval is set, one event of each kind per tick, the token of an
//! origin wait being the frame's number. This is the behaviour
//! `victory-gpu/src/frame.rs` found the title to accept, written again
//! with the arithmetic apart from the sleeping so it can be tested.
//!
//! `VICTORY_FRAME_INTERVAL_MS` is honoured as there: the loader patches
//! the title's own frame rate from the same variable, and the two must
//! agree.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crate::abi::object::{Hresult, S_FALSE, S_OK, This};
use crate::abi::read;
use crate::census;

const SIXTIETH: Duration = Duration::from_micros(16_667);
/// The frame-origin event: the one that starts frames and makes tokens.
const ORIGIN: u32 = 0;
/// Make the frame's token even if the wait times out.
const TOKEN_ON_TIMEOUT: u32 = 2;
const KINDS: usize = 3;

/// The clock's arithmetic, with time passed in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticks {
    interval: Duration,
    /// The tick number when the interval was set.
    first: u64,
    /// Per event kind: the last tick a wait for it ended on.
    last: [u64; KINDS],
}

impl Ticks {
    pub fn new(interval: Duration, first: u64) -> Ticks {
        Ticks { interval, first, last: [first; KINDS] }
    }

    fn last(&mut self, kind: u32) -> &mut u64 {
        &mut self.last[(kind as usize).min(KINDS - 1)]
    }

    /// The tick a wait for `kind` asked `elapsed` after the interval was
    /// set ends on, and how long until then. An event happens once per
    /// tick, so the tick is after the last one a wait for it ended on. A
    /// wait that comes late (a tick passed unwaited) ends at once on that
    /// tick instead of sleeping to the next.
    pub fn next(&mut self, kind: u32, elapsed: Duration) -> (u64, Duration) {
        let after_last = *self.last(kind) + 1;
        if self.interval.is_zero() {
            return (after_last, Duration::ZERO);
        }
        let interval = self.interval.as_nanos();
        let passed = self.first + (elapsed.as_nanos() / interval) as u64;
        if passed >= after_last {
            return (passed, Duration::ZERO);
        }
        let at = u128::from(after_last - self.first) * interval;
        (after_last, Duration::from_nanos(at.saturating_sub(elapsed.as_nanos()) as u64))
    }

    pub fn ended(&mut self, kind: u32, tick: u64) {
        let last = self.last(kind);
        *last = (*last).max(tick);
    }

    fn latest(&self) -> u64 {
        self.last.iter().copied().max().unwrap_or(self.first)
    }
}

struct Clock {
    start: Instant,
    ticks: Ticks,
}

static CLOCK: Mutex<Option<Clock>> = Mutex::new(None);
static FRAME: AtomicU64 = AtomicU64::new(0);

fn clock() -> std::sync::MutexGuard<'static, Option<Clock>> {
    CLOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// `16.667` -> 16,667 us; 0 -> no wait; anything else unreadable.
pub fn parse_ms(spec: &str) -> Option<Duration> {
    let ms = spec.trim().parse::<f64>().ok().filter(|ms| ms.is_finite() && (0.0..=1000.0).contains(ms))?;
    Some(Duration::from_nanos((ms * 1e6).round() as u64))
}

fn asked() -> Option<Duration> {
    static ASKED: std::sync::OnceLock<Option<Duration>> = std::sync::OnceLock::new();
    *ASKED.get_or_init(|| parse_ms(&std::env::var("VICTORY_FRAME_INTERVAL_MS").ok()?))
}

/// Frames begun so far.
pub fn current() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Device method `SetFrameIntervalX(output, microseconds, period, flags)`.
pub extern "system" fn set_interval(_: This, _output: This, length: u32, period: u32, flags: u32) -> Hresult {
    census::called(census::Kind::Device, 78);
    let title = if length == 0 { SIXTIETH } else { Duration::from_micros(u64::from(length)) };
    let interval = asked().unwrap_or(title);
    tracing::info!(?interval, ?title, period, flags, "vader-gpu: frame interval");
    let mut clock = clock();
    let first = clock.as_ref().map_or(0, |c| c.ticks.latest());
    *clock = Some(Clock { start: Instant::now(), ticks: Ticks::new(interval, first) });
    S_OK
}

/// Device method `ScheduleFrameEventX`: every kind of event happens at
/// every tick, so there is nothing to schedule. Offsets are not applied.
pub extern "system" fn schedule(_: This, _kind: u32, _offset: u32, _list: *const u8, _flags: u32) -> Hresult {
    census::called(census::Kind::Device, 79);
    S_OK
}

/// Device method `WaitFrameEventX(kind, timeout ms, list, flags, token)`.
pub extern "system" fn wait(_: This, kind: u32, timeout_ms: u32, _list: *const u8, flags: u32, token: *mut u64) -> Hresult {
    census::called(census::Kind::Device, 80);
    let (tick, wait) = {
        let mut clock = clock();
        let c = clock.get_or_insert_with(|| Clock {
            start: Instant::now(),
            ticks: Ticks::new(asked().unwrap_or(SIXTIETH), 0),
        });
        let elapsed = c.start.elapsed();
        c.ticks.next(kind, elapsed)
    };
    let limit = Duration::from_millis(u64::from(timeout_ms));
    let hr = if wait > limit {
        std::thread::sleep(limit);
        S_FALSE
    } else {
        std::thread::sleep(wait);
        if let Some(c) = clock().as_mut() {
            c.ticks.ended(kind, tick);
        }
        S_OK
    };
    if kind == ORIGIN && (hr == S_OK || flags & TOKEN_ON_TIMEOUT != 0) {
        read::put(token, FRAME.fetch_add(1, Ordering::Relaxed) + 1);
    }
    hr
}

/// Device method `GetFrameStatisticsX(token, kinds, count, out)`: no
/// statistics are kept, and the title is told there are none.
pub extern "system" fn statistics(_: This, _token: u64, _kinds: u32, count: *mut u32, _out: *mut u8) -> Hresult {
    census::called(census::Kind::Device, 81);
    read::put(count, 0);
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn an_event_happens_once_per_tick() {
        let mut ticks = Ticks::new(10 * MS, 0);
        // 3 ms in: the first tick is 7 ms away.
        assert_eq!(ticks.next(0, 3 * MS), (1, 7 * MS));
        ticks.ended(0, 1);
        // Woken a little early: the next wait must not end on tick 1 again.
        assert_eq!(ticks.next(0, 10 * MS - MS / 2), (2, 10 * MS + MS / 2));
        // Another kind has its own tick 1.
        assert_eq!(ticks.next(2, 9 * MS), (1, MS));
    }

    #[test]
    fn a_late_wait_ends_at_once_on_the_tick_that_passed() {
        let mut ticks = Ticks::new(10 * MS, 0);
        ticks.ended(0, 1);
        assert_eq!(ticks.next(0, 47 * MS), (4, Duration::ZERO));
        ticks.ended(0, 4);
        assert_eq!(ticks.next(0, 48 * MS), (5, 2 * MS));
    }

    #[test]
    fn a_zero_interval_never_waits_and_a_new_interval_goes_on_counting() {
        let mut free = Ticks::new(Duration::ZERO, 0);
        assert_eq!(free.next(0, 5 * MS), (1, Duration::ZERO));
        free.ended(0, 1);
        assert_eq!(free.next(0, 5 * MS), (2, Duration::ZERO));
        let mut later = Ticks::new(10 * MS, free.latest());
        assert_eq!(later.next(0, MS), (2, 9 * MS));
    }

    #[test]
    fn the_interval_variable_reads_milliseconds() {
        assert_eq!(parse_ms("16.667"), Some(Duration::from_micros(16_667)));
        assert_eq!(parse_ms(" 0 "), Some(Duration::ZERO));
        assert_eq!(parse_ms("-1"), None);
        assert_eq!(parse_ms("2000"), None);
        assert_eq!(parse_ms("fast"), None);
    }
}
