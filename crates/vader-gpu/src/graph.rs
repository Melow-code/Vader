//! The frame graph: submissions in the title's order, each recording
//! replayed once, fences and bottom-of-pipe writes released behind the
//! work they follow.
//!
//! Forced by the title: it submits from several queues and ties them by
//! numbers in memory (fences, values lists wait for, values lists write
//! when they have run). The console runs its queues side by side; one PC
//! queue runs them in a line. So there is one line here: every submission,
//! from whatever title queue, takes the next serial, and a signal or a
//! write made behind a submission happens when that serial has completed
//! on the card, never earlier ([`crate::fence::Order`]). That is stricter
//! than the console (a queue's signal also waits for the other queues'
//! earlier work) and never looser.
//!
//! Not done yet, and said when met: a list that waits for a value which
//! only a *later* submission writes. In the first screens every wait is
//! met when its list is submitted (`docs/title-frame.md` 2.1).
//!
//! [`Card`] is all the graph knows of the host. On Windows it is host
//! D3D12 (`crate::host`); without one (tests, no GPU) work completes as it
//! is submitted, so the order of signals and writes is still the real one.

use std::sync::Mutex;

use crate::abi::object::Ref;
use crate::census;
use crate::command::{Recording, Written, compares};
use crate::fence::{Held, Order, Serial};
use crate::memory::title;
use crate::resource::Resource;

pub mod barrier;
pub mod dump;
pub mod geometry;
pub mod replay;
#[cfg(test)]
mod tests;

pub use replay::{Dispatch, Draw, DrawCall, Dropped, Replay, RootArg, RootArgs, Step};

/// The host, as the graph sees it.
pub trait Card: Send {
    /// Gives the steps of one submission to the card, in order.
    fn run(&mut self, serial: Serial, steps: Vec<Step>);
    /// The last serial the card has finished.
    fn completed(&mut self) -> Serial;
    /// Returns once the card has finished `serial`.
    fn wait(&mut self, serial: Serial);
    /// Shows `plane`, with `overlay` over it, once the work up to `serial`
    /// is done.
    fn present(&mut self, plane: &Ref<Resource>, overlay: Option<&Ref<Resource>>, serial: Serial);
}

/// What the line counts, since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub submissions: u64,
    pub recordings: u64,
    pub draws: u64,
    pub dropped_draws: u64,
    pub waits_unmet: u64,
    pub presents: u64,
}

#[derive(Default)]
struct Line {
    card: Option<Box<dyn Card>>,
    order: Order<Held>,
    /// Bottom-of-pipe writes, due when their serial completes.
    writes: Vec<(Serial, u64, Written, bool)>,
    counts: Counts,
}

static LINE: Mutex<Option<Line>> = Mutex::new(None);

fn with_line<T>(f: impl FnOnce(&mut Line) -> T) -> T {
    let mut line = LINE.lock().unwrap_or_else(|e| e.into_inner());
    f(line.get_or_insert_with(Line::default))
}

/// Makes `card` the host of everything submitted from now on.
pub fn install(card: Box<dyn Card>) {
    with_line(|line| line.card = Some(card));
}

pub fn has_card() -> bool {
    with_line(|line| line.card.is_some())
}

pub fn counts() -> Counts {
    with_line(|line| line.counts)
}

/// The value a write stores, taken when the write happens.
fn written_value(what: Written) -> u64 {
    match what {
        Written::Value(value) => value,
        Written::GpuTimestamp => crate::queue::gpu_clock(),
        Written::SystemTimestamp => crate::queue::system_clock(),
    }
}

impl Line {
    /// Releases what the card has finished: first the writes of completed
    /// work (in the order recorded), then the fences signalled behind it.
    fn settle(&mut self) {
        let completed = match self.card.as_mut() {
            Some(card) => card.completed(),
            None => self.order.submitted(),
        };
        let mut due = Vec::new();
        self.writes.retain(|&(serial, address, what, wide)| {
            let done = serial <= completed;
            if done {
                due.push((address, what, wide));
            }
            !done
        });
        for (address, what, wide) in due {
            let value = written_value(what).to_le_bytes();
            title::write(address, if wide { &value } else { &value[..4] });
        }
        for (fence, value) in self.order.complete(completed) {
            fence.store(value);
        }
    }

    fn submit(&mut self, recordings: &[Recording]) -> Serial {
        let serial = self.order.submit();
        self.counts.submissions += 1;
        let mut steps = Vec::new();
        for recording in recordings {
            self.counts.recordings += 1;
            let replayed = replay::replay(recording);
            for why in &replayed.dropped {
                self.counts.dropped_draws += 1;
                census::unsupported_use(census::Kind::Queue, 10, format_args!("a draw was dropped: {why}"));
            }
            for step in replayed.steps {
                match step {
                    Step::Wait { address, comparison, reference, wide } => {
                        let value = title::peek(address, wide);
                        if !value.is_some_and(|v| compares(comparison, v, reference)) {
                            self.counts.waits_unmet += 1;
                            census::unsupported_use(
                                census::Kind::List,
                                if wide { 72 } else { 71 },
                                format_args!(
                                    "a list waits for a value no earlier work wrote: at {address:#x}, comparison \
                                     {comparison}, reference {reference}, now {value:?}; the list runs without waiting"
                                ),
                            );
                        }
                    }
                    Step::Write { address, what, wide } => self.writes.push((serial, address, what, wide)),
                    Step::Draw(_) => {
                        self.counts.draws += 1;
                        steps.push(step);
                    }
                    other => steps.push(other),
                }
            }
        }
        if let Some(card) = self.card.as_mut() {
            card.run(serial, steps);
        }
        self.settle();
        serial
    }
}

/// A queue was given closed lists: one submission.
pub fn submit(recordings: &[Recording]) -> Serial {
    with_line(|line| line.submit(recordings))
}

/// A queue's signal: `fence` holds `value` once the work ahead is done.
pub fn signal(fence: Held, value: u64) {
    with_line(|line| {
        line.settle();
        if let Some((fence, value)) = line.order.signal(fence, value) {
            fence.store(value);
        }
    });
}

/// Looks at what the card has finished and releases what waited for it.
pub fn poll() {
    with_line(Line::settle);
}

/// Returns when `met` is true, waiting for the card's work in between.
/// `met` must not call into the graph: it runs under the line's lock.
/// With nothing in flight and `met` still false, only the title can make
/// it true: then this sleeps briefly and looks again.
pub fn block_until(met: impl Fn() -> bool) {
    loop {
        let waited = with_line(|line| {
            line.settle();
            if met() || !line.order.busy() {
                return None;
            }
            let next = Serial(line.order.completed().0 + 1);
            if let Some(card) = line.card.as_mut() {
                card.wait(next);
            }
            line.settle();
            Some(())
        });
        if met() {
            return;
        }
        if waited.is_none() {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }
}

/// The title presents `plane`, with `overlay` over it: shown once
/// everything submitted is done.
pub fn present(plane: &Ref<Resource>, overlay: Option<&Ref<Resource>>) {
    with_line(|line| {
        line.counts.presents += 1;
        let serial = line.order.submitted();
        if let Some(card) = line.card.as_mut() {
            card.present(plane, overlay, serial);
        }
        line.settle();
    });
}

/// For tests: a fresh line with `card`, replacing what was there.
#[cfg(test)]
pub(crate) fn test_reset(card: Option<Box<dyn Card>>) {
    *LINE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Line { card, ..Line::default() });
}

/// For tests that use the one line: they run one at a time.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Things to free once everything submitted so far has completed: memory
/// the title was handed for a recording, which lists in flight may name.
static RETIRED: Mutex<Vec<(Serial, Box<dyn Send>)>> = Mutex::new(Vec::new());

/// Frees `what` when the work submitted up to now is done.
pub fn retire(what: Box<dyn Send>) {
    let (submitted, completed) = with_line(|line| {
        line.settle();
        (line.order.submitted(), line.order.completed())
    });
    let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    retired.retain(|(serial, _)| *serial > completed);
    if submitted > completed {
        retired.push((submitted, what));
    }
}

/// Waits for everything submitted so far.
pub fn drain() {
    loop {
        let busy = with_line(|line| {
            line.settle();
            if !line.order.busy() {
                return false;
            }
            let next = Serial(line.order.completed().0 + 1);
            if let Some(card) = line.card.as_mut() {
                card.wait(next);
            }
            line.settle();
            line.order.busy()
        });
        if !busy {
            return;
        }
    }
}
