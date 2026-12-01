//! Command queues: where the title submits, signals and presents.
//!
//! Forced by the title: it creates one direct queue and several compute
//! queues, picks the console's hardware pipe for each, and submits about
//! three times a frame in the first screens. Every title queue is a small
//! object here, and all of them feed the one line of [`crate::graph`]:
//! the host has one queue that draws, and the first screens need no more.
//! The queue's kind is kept because the title reads it from the object
//! (at 0x10) and asks for the description back.
//!
//! The newer table layout has two more methods before `Signal`, which
//! moved from slot 14 to 16 (`victory-gpu/src/queue.rs`, `newer_slot`).

use std::sync::atomic::{AtomicU64, Ordering};

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{Plane, QueueDesc, QueueDescX};
use crate::abi::object::{self, E_INVALIDARG, Header, Hresult, Kind, Ref, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::census;
use crate::fence::Fence;
use crate::graph;
use crate::list::List;
use crate::resource::Resource;

#[repr(C)]
pub struct Queue {
    header: Header,
    /// The list type, which the title reads right after the header.
    kind: u32,
    desc: QueueDesc,
}
const _: () = assert!(std::mem::offset_of!(Queue, kind) == 0x10);

impl Kind for Queue {
    const KIND: census::Kind = census::Kind::Queue;
    fn has_table(table: *const Slot) -> bool {
        [FUNCTIONS.0.as_ptr(), NEWER_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::QUEUE, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

fn new_queue(desc: QueueDesc, wanted: *const Iid, out: *mut This) -> Hresult {
    let table = if crate::device::newer() { &NEWER_FUNCTIONS } else { &FUNCTIONS };
    tracing::info!(kind = desc.kind, flags = desc.flags, "the title creates a command queue");
    object::hand_out(Box::new(Queue { header: Header::new(table), kind: desc.kind, desc }), wanted, out)
}

/// Device method `CreateCommandQueue(desc, iid, out)`.
pub extern "system" fn create(_: This, desc: *const QueueDesc, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 8);
    match read::value(desc) {
        Some(desc) => new_queue(desc, wanted, out),
        None => E_INVALIDARG,
    }
}

/// Device method `CreateCommandQueueX`: the console's description names a
/// hardware pipe and a queue on it; the host has one line.
pub extern "system" fn create_x(_: This, desc: *const QueueDescX, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 48);
    match read::value(desc) {
        Some(x) => new_queue(QueueDesc { kind: x.kind, priority: 0, flags: x.flags, nodes: 1 }, wanted, out),
        None => E_INVALIDARG,
    }
}

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Queue>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<Queue>(this)
}

/// `ExecuteCommandLists(count, lists)`: one submission of the lists'
/// recordings, in the order given. A list that is not closed has no
/// recording and is named.
extern "system" fn execute(_: This, count: u32, lists: *const u64) {
    census::called(census::Kind::Queue, 10);
    let mut recordings = Vec::new();
    for list in read::array(lists, count.min(1024)) {
        match object::cast::<List>(list as This).and_then(List::recording) {
            Some(recording) => recordings.push(recording),
            None => {
                census::unsupported_use(
                    census::Kind::Queue,
                    10,
                    format_args!("a list that is not closed (or not a list) was submitted: {list:#x}"),
                );
            }
        }
    }
    graph::submit(&recordings);
}

/// Queue method 0x108: a submission tagged with its frame `(count, lists,
/// frame token, flags)`. Frames are paced by [`crate::frame`]; the lists
/// run as any others.
extern "system" fn execute_x(this: This, count: u32, lists: *const u64, _token: u64, _flags: u32) {
    census::called(census::Kind::Queue, 33);
    execute(this, count, lists);
}

/// Markers and events label work for a debugger.
extern "system" fn marker<const SLOT: usize>(_: This) {
    census::called(census::Kind::Queue, SLOT);
}

/// `Signal(fence, value)`: the fence holds the value once everything
/// submitted before this has run.
extern "system" fn signal(_: This, fence: This, value: u64) -> Hresult {
    census::called(census::Kind::Queue, 14);
    match Ref::<Fence>::of(fence) {
        Some(fence) => {
            graph::signal(fence, value);
            S_OK
        }
        None => E_INVALIDARG,
    }
}

/// Queue method 0x100: a signal with values for the bottom and the top of
/// the pipe; served as the plain signal (as `victory-gpu` does).
extern "system" fn signal_x(this: This, fence: This, value: u64, _bottom: *const u8, _top: *const u8) -> Hresult {
    census::called(census::Kind::Queue, 32);
    signal(this, fence, value)
}

/// `Wait(fence, value)`: the queue runs nothing more until the fence
/// reaches the value. Served when the value is already there or comes
/// from work in flight; a value only later calls of the title would set
/// is named, and the queue goes on.
extern "system" fn wait(_: This, fence: This, value: u64) -> Hresult {
    census::called(census::Kind::Queue, 15);
    let Some(fence) = Ref::<Fence>::of(fence) else {
        return E_INVALIDARG;
    };
    graph::poll();
    if fence.completed() < value {
        graph::drain();
    }
    if fence.completed() < value {
        census::unsupported_use(
            census::Kind::Queue,
            15,
            format_args!(
                "a queue waits for fence value {value} (now {}) that nothing in flight sets: holding later \
                 submissions back is not written",
                fence.completed()
            ),
        );
    }
    S_OK
}

/// Ticks of the card's clock per second (`victory-gpu`'s value, which the
/// title's frame statistics were seen to work with).
pub const TIMESTAMP_FREQUENCY: u64 = 100_000_000;

extern "system" fn timestamp_frequency(_: This, out: *mut u64) -> Hresult {
    census::called(census::Kind::Queue, 16);
    if read::put(out, TIMESTAMP_FREQUENCY) { S_OK } else { E_INVALIDARG }
}

/// The card's clock: [`TIMESTAMP_FREQUENCY`] ticks a second since the
/// first time it was asked.
pub fn gpu_clock() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
    (elapsed.as_nanos() / (1_000_000_000 / u128::from(TIMESTAMP_FREQUENCY))) as u64
}

/// The CPU's performance counter, which the title compares the card's
/// stamps with.
pub fn system_clock() -> u64 {
    #[cfg(windows)]
    {
        crate::host::raw::performance_counter()
    }
    #[cfg(not(windows))]
    {
        gpu_clock()
    }
}

extern "system" fn desc(this: This, out: *mut QueueDesc) {
    census::called(census::Kind::Queue, 26);
    if let Some(queue) = object::cast::<Queue>(this) {
        read::put(out, queue.desc);
    }
}

static FRAMES: AtomicU64 = AtomicU64::new(0);

/// Presents so far.
pub fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// Bytes between the planes of a present: the part we read ([`Plane`]),
/// then source rectangles, destinations, a colour space and options
/// (`victory-gpu`'s `RetailPlane`).
const PLANE_STRIDE: usize = 72;

/// The texture plane `index` shows, if it shows one of ours.
fn plane_texture(planes: *const Plane, index: usize) -> Option<Ref<Resource>> {
    let plane = read::value(planes.cast::<u8>().wrapping_add(index * PLANE_STRIDE).cast::<Plane>())?;
    let first = read::value(plane.resources as *const u64).filter(|_| plane.count > 0)?;
    Ref::<Resource>::of(first as This)
}

/// `PresentX(plane count, planes, parameters)`: the first resource of the
/// first plane, and over it that of the second (the title's interface).
extern "system" fn present(_: This, planes: u32, plane_parameters: *const Plane, _parameters: *const u8) -> Hresult {
    census::called(census::Kind::Queue, 30);
    if planes == 0 || plane_parameters.is_null() {
        return E_INVALIDARG;
    }
    if planes > 2 {
        census::unsupported_use(census::Kind::Queue, 30, format_args!("{planes} planes: only the first two are shown"));
    }
    let Some(resource) = plane_texture(plane_parameters, 0) else {
        census::unsupported_use(census::Kind::Queue, 30, format_args!("a present without a resource of ours"));
        return E_INVALIDARG;
    };
    let overlay = if planes > 1 { plane_texture(plane_parameters, 1) } else { None };
    graph::present(&resource, overlay.as_ref());
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    if frame.is_power_of_two() || frame.is_multiple_of(600) {
        let counts = graph::counts();
        let tally = crate::memory::with(|shared| shared.tally);
        tracing::info!(
            frame,
            submissions = counts.submissions,
            recordings = counts.recordings,
            draws = counts.draws,
            dropped_draws = counts.dropped_draws,
            waits_unmet = counts.waits_unmet,
            named_mb = tally.named >> 20,
            copied_mb = tally.copied >> 20,
            unproven_mb = tally.unproven >> 20,
            "vader-gpu: presented (totals since the start; unproven = copied whole with no write watch)"
        );
        census::log_report();
    }
    S_OK
}

/// The methods by their slot in the older layout.
const METHODS: [(usize, Slot); 16] = [
    (0, query as Slot),
    (2, release as Slot),
    (6, object::set_name as Slot),
    (7, crate::device::parent as Slot),
    (10, execute as Slot),
    (11, marker::<11> as Slot),
    (12, marker::<12> as Slot),
    (13, marker::<13> as Slot),
    (14, signal as Slot),
    (15, wait as Slot),
    (16, timestamp_frequency as Slot),
    (26, desc as Slot),
    (30, present as Slot),
    (32, signal_x as Slot),
    (33, execute_x as Slot),
    (1, object::add_ref as Slot),
];

const fn table(newer: bool) -> [Slot; 36] {
    let mut f = object::table::<{ census::Kind::Queue as usize }, 36>();
    let mut i = 0;
    while i < METHODS.len() {
        let (slot, method) = METHODS[i];
        f[if newer && slot >= 14 { slot + 2 } else { slot }] = method;
        i += 1;
    }
    f
}

static FUNCTIONS: Table<36> = Table(table(false));
static NEWER_FUNCTIONS: Table<36> = Table(table(true));

#[cfg(test)]
mod tests;
