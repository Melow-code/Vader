//! Command allocators and command lists: the title's calls, recorded.
//!
//! Forced by the title: its inlined code writes command packets straight
//! into a list while the list's put pointer is below a limit, and calls
//! the list's method otherwise. We keep the pointer and every limit at
//! zero, so each command arrives as a call (`victory-gpu/src/list.rs`
//! found the layout: the put pointer at 0x18, the title's own state up to
//! 0x560 and beyond). The title still writes into that part of the object
//! from its own code, so those fields are atomics: memory it may change
//! under us, which we never read.
//!
//! Each call becomes one [`Command`]. A call we do not serve is recorded
//! as such, so that the draws behind it are dropped rather than drawn
//! from incomplete state ([`crate::graph::replay`]).
//!
//! Barriers are accepted and not recorded: the host works out the state
//! each command needs from the command itself, and on one queue in order
//! the title's barriers add nothing to that. They will matter when
//! unordered access is written (they say when shader writes end).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicU64};

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{IndexView, ListDesc, Rect, VertexView, Viewport};
use crate::abi::object::{self, E_INVALIDARG, E_NOTIMPL, Header, Hresult, Kind, Ref, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::census;
use crate::command::{Bind, Command, Recorder, Recording, RootView, Written};
use crate::descriptor;
use crate::memory::title::Block;

mod entries;

#[repr(C)]
pub struct Allocator {
    header: Header,
    kind: u32,
}

impl Kind for Allocator {
    const KIND: census::Kind = census::Kind::Allocator;
    fn has_table(table: *const Slot) -> bool {
        [ALLOCATOR_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::ALLOCATOR, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

/// The layout the title's inlined code reads and writes, then ours.
#[repr(C)]
pub struct List {
    header: Header,
    kind: u32,
    /// The put pointer, then the plain, draw, API and unbiased API limits:
    /// all zero, so every inline check fails and the call is made.
    put: [AtomicU64; 5],
    reserved: [AtomicU32; 64],
    graphics_root_headers: [AtomicU32; 128],
    compute_root_headers: [AtomicU32; 128],
    pipeline_shadow: [AtomicU32; 8],
    /// The title's state flush writes past 0x560; how far is not known.
    newer: [AtomicU32; 256],
    recorder: Mutex<Recorder>,
    /// The recording of the last close, until the next reset: the title
    /// may submit a closed list more than once.
    closed: Mutex<Option<Recording>>,
    /// Memory handed to the title by `AllocateFromCommandAllocatorX`.
    uploads: Mutex<Vec<Block>>,
}
const _: () = assert!(std::mem::offset_of!(List, put) == 0x18);
const _: () = assert!(std::mem::offset_of!(List, pipeline_shadow) + 32 == 0x560);

impl Kind for List {
    const KIND: census::Kind = census::Kind::List;
    fn has_table(table: *const Slot) -> bool {
        [LIST_FUNCTIONS.0.as_ptr(), NEWER_LIST_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        const IIDS: [Iid; 10] = [
            iid::LISTS[0],
            iid::LISTS[1],
            iid::LISTS[2],
            iid::LISTS[3],
            iid::LISTS[4],
            iid::LISTS[5],
            iid::LISTS[6],
            iid::LISTS[7],
            iid::CHILD,
            iid::OBJECT,
        ];
        &IIDS
    }
}

impl List {
    /// The recording of the last close, if the list is closed.
    pub fn recording(&self) -> Option<Recording> {
        self.closed.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn record(&self, command: Command) {
        let mut recorder = self.recorder.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(why) = recorder.push(command) {
            census::unsupported_use(census::Kind::List, 9, format_args!("{why}"));
        }
    }

    fn reset(&self, pipeline: This) {
        self.recorder.lock().unwrap_or_else(|e| e.into_inner()).reset();
        *self.closed.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // What the title was handed for the last recording may still be
        // named by submissions in flight: it is freed behind them.
        let uploads = std::mem::take(&mut *self.uploads.lock().unwrap_or_else(|e| e.into_inner()));
        if !uploads.is_empty() {
            crate::graph::retire(Box::new(uploads));
        }
        if let Some(pipeline) = Ref::of(pipeline) {
            self.record(Command::SetPipeline(Some(pipeline)));
        }
    }
}

/// Records `command` into the list at `this`, and counts the call.
fn record(this: This, slot: usize, command: Command) {
    census::called(census::Kind::List, slot);
    if let Some(list) = object::cast::<List>(this) {
        list.record(command);
    }
}

/// Device method `CreateCommandAllocator(type, iid, out)`.
pub extern "system" fn create_allocator(_: This, kind: u32, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 9);
    object::hand_out(Box::new(Allocator { header: Header::new(&ALLOCATOR_FUNCTIONS), kind }), wanted, out)
}

fn new_list(kind: u32, pipeline: This, wanted: *const Iid, out: *mut This) -> Hresult {
    let table = if crate::device::newer() { &NEWER_LIST_FUNCTIONS } else { &LIST_FUNCTIONS };
    let list = Box::new(List {
        header: Header::new(table),
        kind,
        put: [const { AtomicU64::new(0) }; 5],
        reserved: [const { AtomicU32::new(0) }; 64],
        graphics_root_headers: [const { AtomicU32::new(0) }; 128],
        compute_root_headers: [const { AtomicU32::new(0) }; 128],
        pipeline_shadow: [const { AtomicU32::new(0) }; 8],
        newer: [const { AtomicU32::new(0) }; 256],
        recorder: Mutex::new(Recorder::default()),
        closed: Mutex::new(None),
        uploads: Mutex::new(Vec::new()),
    });
    // A list is created open, as on PC, with the pipeline it names.
    list.reset(pipeline);
    object::hand_out(list, wanted, out)
}

/// Device method `CreateCommandList(nodes, type, allocator, pipeline, iid,
/// out)`.
pub extern "system" fn create_list(
    _: This,
    _nodes: u32,
    kind: u32,
    _allocator: This,
    pipeline: This,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 12);
    new_list(kind, pipeline, wanted, out)
}

/// Device method 0x248, the console's list creation from a description.
pub extern "system" fn create_list_x(
    _: This,
    desc: *const ListDesc,
    _allocator: This,
    pipeline: This,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 73);
    match read::value(desc) {
        Some(desc) => new_list(desc.kind, pipeline, wanted, out),
        None => E_INVALIDARG,
    }
}

extern "system" fn allocator_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Allocator>(this, wanted, out)
}
extern "system" fn allocator_release(this: This) -> u32 {
    object::release::<Allocator>(this)
}
/// An allocator's reset: recordings own their commands, so there is
/// nothing of ours in an allocator to give back.
extern "system" fn allocator_reset(this: This) -> Hresult {
    census::called(census::Kind::Allocator, 8);
    let _ = object::cast::<Allocator>(this).map(|a| a.kind);
    S_OK
}

/// The console's allocation callback: an allocator of ours allocates
/// nothing, so it would never be called.
extern "system" fn allocator_callback(_: This) -> Hresult {
    census::called(census::Kind::Allocator, 9);
    S_OK
}

static ALLOCATOR_FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::Allocator as usize }, 24>();
    f[0] = allocator_query as Slot;
    f[2] = allocator_release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    f[8] = allocator_reset as Slot;
    f[9] = allocator_callback as Slot;
    Table(f)
};

/// The older table layout; the newer one has two more methods at 59, so
/// every slot from there on is two later (`victory-gpu`'s `newer_slot`).
static LIST_FUNCTIONS: Table<160> = Table(entries::table(false));
static NEWER_LIST_FUNCTIONS: Table<160> = Table(entries::table(true));

#[cfg(test)]
mod tests;
