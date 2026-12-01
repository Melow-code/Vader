//! Fences, with the title's value semantics.
//!
//! Forced by the title:
//!
//! * A fence is a 64-bit number *in memory*. The console hands out its
//!   address (fence method `+0x60`), and the title reads it there, waits
//!   for it inside lists, and lets lists of other queues write it at the
//!   bottom of the pipe. So the value lives at a fixed address inside the
//!   object for the object's whole life, and is only ever stored whole.
//! * A queue's `Signal(fence, value)` promises: "when everything I was
//!   given before this has run, the fence holds `value`". The value is
//!   stored, not raised: the title may signal any number.
//! * The title frees and reuses memory when a fence is reached. So a
//!   signal must never fire before the work ahead of it is done, and
//!   everything we free ourselves is ordered by the same counter
//!   ([`Recycler`]).
//!
//! [`Order`] is that promise for one queue, with no host in it: work gets a
//! serial, a signal waits for the serial ahead of it, and completion
//! releases signals in the order they were made. [`Fence`] is the object.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::abi::iid::{self, Iid};
use crate::abi::object::{self, Header, Hresult, Kind, S_OK, Slot, Table, This};
use crate::census;

/// The number of a piece of work on a queue, counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Serial(pub u64);

/// What one queue promised, in order.
#[derive(Debug)]
pub struct Order<F> {
    submitted: u64,
    completed: u64,
    /// Signals that wait for work: (the serial that must complete, fence,
    /// value), in the order they were made.
    waiting: VecDeque<(u64, F, u64)>,
}

impl<F> Default for Order<F> {
    fn default() -> Self {
        Order { submitted: 0, completed: 0, waiting: VecDeque::new() }
    }
}

impl<F> Order<F> {
    /// A piece of work was given to the queue.
    pub fn submit(&mut self) -> Serial {
        self.submitted += 1;
        Serial(self.submitted)
    }

    /// The title signalled. `Some`: nothing is ahead of it, store the
    /// value now. `None`: it is kept until the work ahead completes.
    pub fn signal(&mut self, fence: F, value: u64) -> Option<(F, u64)> {
        if self.completed >= self.submitted && self.waiting.is_empty() {
            return Some((fence, value));
        }
        self.waiting.push_back((self.submitted, fence, value));
        None
    }

    /// The card finished everything up to `serial`. The signals that are
    /// due, in the order the title made them.
    pub fn complete(&mut self, serial: Serial) -> Vec<(F, u64)> {
        self.completed = self.completed.max(serial.0.min(self.submitted));
        let mut due = Vec::new();
        while self.waiting.front().is_some_and(|w| w.0 <= self.completed) {
            let (_, fence, value) = self.waiting.pop_front().expect("checked");
            due.push((fence, value));
        }
        due
    }

    pub fn completed(&self) -> Serial {
        Serial(self.completed)
    }

    pub fn submitted(&self) -> Serial {
        Serial(self.submitted)
    }

    /// Whether work is still in flight.
    pub fn busy(&self) -> bool {
        self.completed < self.submitted
    }
}

/// Things of ours that work in flight still uses (a host allocator, an
/// upload buffer): given back with the serial that last used them, taken
/// again only once that serial has completed.
#[derive(Debug)]
pub struct Recycler<T> {
    resting: VecDeque<(Serial, T)>,
}

impl<T> Default for Recycler<T> {
    fn default() -> Self {
        Recycler { resting: VecDeque::new() }
    }
}

impl<T> Recycler<T> {
    /// `item` was last used by `serial`.
    pub fn give_back(&mut self, serial: Serial, item: T) {
        self.resting.push_back((serial, item));
    }

    /// An item whose work has completed, if any.
    pub fn take(&mut self, completed: Serial) -> Option<T> {
        let ready = self.resting.iter().position(|(serial, _)| *serial <= completed)?;
        self.resting.remove(ready).map(|(_, item)| item)
    }

    /// Drops every item whose work has completed; how many.
    pub fn retire(&mut self, completed: Serial) -> usize {
        let before = self.resting.len();
        self.resting.retain(|(serial, _)| *serial > completed);
        before - self.resting.len()
    }

    pub fn resting(&self) -> usize {
        self.resting.len()
    }
}

/// The fence object. The title reads `value` at its address.
#[repr(C)]
pub struct Fence {
    header: Header,
    value: AtomicU64,
    flags: u32,
    /// Events to set once the value reaches theirs (handles as integers).
    waiters: Mutex<Vec<(u64, usize)>>,
}

impl Kind for Fence {
    const KIND: census::Kind = census::Kind::Fence;
    fn has_table(table: *const Slot) -> bool {
        [FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::FENCES[0], iid::FENCES[1], iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

/// Sets a Windows event the title waits on. Nothing off Windows.
fn set_event(event: usize) {
    #[cfg(windows)]
    crate::host::raw::set_event(event);
    #[cfg(not(windows))]
    let _ = event;
}

impl Fence {
    /// The address the title reads the value at.
    pub fn address(&self) -> u64 {
        (&raw const self.value) as u64
    }

    pub fn completed(&self) -> u64 {
        self.value.load(Ordering::Acquire)
    }

    /// Stores `value` and wakes what waited for it or less. The events
    /// are set under the waiters' lock, so a wait registered meanwhile
    /// either saw the new value or is in the list.
    pub fn store(&self, value: u64) {
        let mut waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        self.value.store(value, Ordering::Release);
        waiters.retain(|&(wanted, event)| {
            let reached = wanted <= value;
            if reached {
                set_event(event);
            }
            !reached
        });
    }

    /// The title's wait: `event` is set when the value reaches `wanted`.
    /// `true` if it already has.
    fn on_completion(&self, wanted: u64, event: usize) -> bool {
        let mut waiters = self.waiters.lock().unwrap_or_else(|e| e.into_inner());
        if self.value.load(Ordering::Acquire) >= wanted {
            return true;
        }
        waiters.push((wanted, event));
        false
    }
}

/// Device method `CreateFence(initial, flags, iid, out)`.
pub extern "system" fn create(_: This, initial: u64, flags: u32, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 36);
    let fence = Box::new(Fence {
        header: Header::new(&FUNCTIONS),
        value: AtomicU64::new(initial),
        flags,
        waiters: Mutex::new(Vec::new()),
    });
    object::hand_out(fence, wanted, out)
}

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Fence>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<Fence>(this)
}
extern "system" fn completed(this: This) -> u64 {
    census::called(census::Kind::Fence, 8);
    // The card may have finished since the title last looked.
    crate::graph::poll();
    object::cast::<Fence>(this).map_or(0, Fence::completed)
}
extern "system" fn set_event_on_completion(this: This, value: u64, event: usize) -> Hresult {
    census::called(census::Kind::Fence, 9);
    let Some(fence) = object::cast::<Fence>(this) else {
        return object::E_INVALIDARG;
    };
    crate::graph::poll();
    if event == 0 {
        // A null event: the call returns when the value is reached.
        crate::graph::block_until(|| fence.completed() >= value);
        return S_OK;
    }
    if fence.on_completion(value, event) {
        set_event(event);
    }
    S_OK
}
/// The fence's own `Signal(value)`: the title stores the value itself.
extern "system" fn signal(this: This, value: u64) -> Hresult {
    census::called(census::Kind::Fence, 10);
    match object::cast::<Fence>(this) {
        Some(fence) => {
            fence.store(value);
            S_OK
        }
        None => object::E_INVALIDARG,
    }
}
extern "system" fn creation_flags(this: This) -> u32 {
    census::called(census::Kind::Fence, 11);
    object::cast::<Fence>(this).map_or(0, |f| f.flags)
}
extern "system" fn value_address(this: This) -> u64 {
    census::called(census::Kind::Fence, 12);
    object::cast::<Fence>(this).map_or(0, Fence::address)
}

/// IUnknown 3, object 4, device child 1, then the fence's five.
static FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::Fence as usize }, 24>();
    f[0] = query as Slot;
    f[2] = release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    f[8] = completed as Slot;
    f[9] = set_event_on_completion as Slot;
    f[10] = signal as Slot;
    f[11] = creation_flags as Slot;
    f[12] = value_address as Slot;
    Table(f)
};

/// A fence a queue call names: a reference of our own, so a signal kept
/// behind work outlives the title's release of the fence.
pub type Held = object::Ref<Fence>;

#[cfg(test)]
mod tests;
