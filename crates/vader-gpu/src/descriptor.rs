//! Descriptor heaps, and the calls that write views into their slots.
//!
//! Forced by the title: it brings the memory of its big view heap itself
//! (a placement after the heap description), copies records into it as
//! bytes while it records lists, and its shaders index it freely. So the
//! heap is title memory of the "CPU writes, card reads" class: at a
//! release point the slots whose bytes changed are decoded again and the
//! card's heap follows. Which slots changed is known two ways, both
//! exact: our own entry points note the slots they wrote, and for memory
//! the title brought, the write watch reports the pages it wrote itself.
//!
//! [`record`] is the slot format and the table of views.

use std::collections::BTreeSet;
use std::sync::Mutex;

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{DescriptorHeapDesc, HeapPlacement};
use crate::abi::object::{self, E_INVALIDARG, E_OUTOFMEMORY, Header, Hresult, Kind, Ref, Slot, Table, This};
use crate::abi::read;
use crate::census;
use crate::command::TargetView;
use crate::memory::release::Known;
use crate::memory::title::{self, Block};
use crate::memory::{self, Span};
use crate::resource::{self, Resource};

pub mod host_view;
pub mod record;
pub mod sampler;

pub use record::{Placed, Record, View};

pub const VIEWS: u32 = 0;
pub const SAMPLERS: u32 = 1;
const SAMPLERS_UNBOUNDED: u32 = 4;
const SHADER_VISIBLE: u32 = 1;

static TABLE: Mutex<Option<record::Table>> = Mutex::new(None);

fn with_table<T>(f: impl FnOnce(&mut record::Table) -> T) -> T {
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    f(table.get_or_insert_with(record::Table::default))
}

/// A resource was freed: its views are forgotten.
pub fn forget_resource(serial: u64) {
    with_table(|table| table.forget_resource(serial));
}

#[repr(C)]
pub struct Heap {
    header: Header,
    desc: DescriptorHeapDesc,
    /// The first slot: in `block`, or in memory the title brought.
    start: u64,
    block: Option<Block>,
    /// Slots our entry points wrote since the last release.
    touched: Mutex<BTreeSet<u32>>,
    /// What the write watch last said of a heap the title brought.
    known: Mutex<Known>,
    #[cfg(windows)]
    pub(crate) host: crate::host::HeapSlot,
}

impl Kind for Heap {
    const KIND: census::Kind = census::Kind::DescriptorHeap;
    fn has_table(table: *const Slot) -> bool {
        [FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::DESCRIPTOR_HEAP, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

impl Heap {
    pub fn count(&self) -> u32 {
        self.desc.count
    }
    pub fn start(&self) -> u64 {
        self.start
    }
    pub fn is_samplers(&self) -> bool {
        matches!(self.desc.kind, SAMPLERS | SAMPLERS_UNBOUNDED)
    }
    pub fn step(&self) -> u32 {
        record::increment(self.desc.kind).unwrap_or(32)
    }
    pub fn span(&self) -> Span {
        Span::new(self.start, u64::from(self.step()) * u64::from(self.desc.count))
    }

    /// The slot index of a handle in this heap.
    pub fn index_of(&self, handle: u64) -> Option<u32> {
        let index = handle.checked_sub(self.start)? / u64::from(self.step());
        (index < u64::from(self.desc.count)).then_some(index as u32)
    }

    /// The view slot `index` holds now; `None` for an empty slot, a slot
    /// of a forgotten view, or memory that cannot be read.
    pub fn view_at(&self, index: u32) -> Option<View> {
        view_at(self.start + u64::from(index) * u64::from(self.step()))
    }

    /// The slots to decode again at this release point: those our entry
    /// points wrote and, for memory the title brought, those in pages it
    /// wrote. The first release of a heap gives every slot.
    pub fn release(&self) -> Vec<std::ops::Range<u32>> {
        let mut pieces = Vec::new();
        if self.block.is_none() {
            let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
            let (written, now) = memory::release(self.span(), *known);
            *known = now;
            pieces = written;
        } else {
            let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
            if std::mem::replace(&mut *known, Known::Unwatched) == Known::Never {
                pieces.push(self.span());
            }
        }
        let step = u64::from(self.step());
        let touched = std::mem::take(&mut *self.touched.lock().unwrap_or_else(|e| e.into_inner()));
        pieces.extend(touched.into_iter().map(|i| Span::new(self.start + u64::from(i) * step, step)));
        pieces.sort_unstable();
        record::slots_in(&pieces, self.start, self.step(), self.desc.count)
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        let at = std::ptr::from_ref::<Heap>(self) as usize;
        heaps().retain(|&(_, heap)| heap != at);
    }
}

/// Heaps by the memory their slots lie in, to note which slots a
/// descriptor call wrote.
static HEAPS: Mutex<Vec<(Span, usize)>> = Mutex::new(Vec::new());

fn heaps() -> std::sync::MutexGuard<'static, Vec<(Span, usize)>> {
    HEAPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Our entry points wrote `len` bytes of slots at `handle`.
fn touched(handle: u64, len: u64) {
    let heaps = heaps();
    let Some(&(_, at)) = heaps.iter().find(|(span, _)| span.overlaps(Span::new(handle, len))) else {
        return;
    };
    // Under the registry's lock a heap being dropped has not left it yet.
    let Some(heap) = Ref::<Heap>::of_alive(at as This) else {
        return;
    };
    let step = u64::from(heap.step());
    let first = handle.saturating_sub(heap.start) / step;
    let end = (handle + len - heap.start).div_ceil(step).min(u64::from(heap.desc.count));
    heap.touched.lock().unwrap_or_else(|e| e.into_inner()).extend(first as u32..end as u32);
}

/// Writes `view`'s record into the slot at `handle`.
fn write(handle: u64, view: View) {
    if handle == 0 {
        return;
    }
    let record = with_table(|table| table.intern(view));
    title::write(handle, &record.encode());
    touched(handle, record::RECORD_BYTES as u64);
}

/// The view the slot at `handle` holds.
pub fn view_at(handle: u64) -> Option<View> {
    let mut bytes = [0u8; record::RECORD_BYTES];
    title::read(Span::new(handle, record::RECORD_BYTES as u64), &mut bytes).ok()?;
    let record = Record::decode(&bytes)?;
    with_table(|table| table.get(record))
}

/// The records of `count` slots of `step` bytes from `handle`, as they are
/// now: `None` where a slot holds none of ours. `Err` if the memory cannot
/// be read.
pub fn records(handle: u64, count: u32, step: u32) -> Result<Vec<Option<Record>>, title::Unreadable> {
    let bytes = title::read_vec(Span::new(handle, u64::from(count) * u64::from(step)))?;
    Ok(bytes.chunks_exact(step as usize).map(Record::decode).collect())
}

/// The views `records` name, under one take of the table's lock.
pub fn views(records: &[Option<Record>]) -> Vec<Option<View>> {
    with_table(|table| records.iter().map(|r| table.get((*r)?)).collect())
}

/// The render target or depth view at `handle`, as a command keeps it.
pub fn target_at(handle: u64) -> Result<TargetView, &'static str> {
    let Some(View::Target { resource, desc, depth }) = view_at(handle) else {
        return Err("the handle holds no target view of ours");
    };
    let (format, mip, slice) = record::target_parts(desc, depth)?;
    let resource = resource::find(resource).ok_or("the view's resource was released")?;
    Ok(TargetView { resource, format, mip, slice })
}

fn serial_of(resource: This) -> u64 {
    object::cast::<Resource>(resource).map_or(0, Resource::serial)
}

/// Device method `CreateDescriptorHeap`. The title follows the
/// description with memory of its own for the slots when it has some: an
/// address and a size equal to the slots' (as `victory-gpu` recognises it;
/// the plain and extended descriptions share the slot).
pub extern "system" fn create_heap(_: This, desc: *const DescriptorHeapDesc, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 14);
    let Some(description) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let Some(step) = record::increment(description.kind) else {
        return E_INVALIDARG;
    };
    let size = u64::from(step) * u64::from(description.count.max(1));
    // Read as a hint only: a plain description has other data behind it.
    let placement = read::value(desc.wrapping_add(1).cast::<HeapPlacement>()).unwrap_or_default();
    let placed = placement.address != 0 && placement.size == size;
    let (start, block) = if placed {
        (placement.address, None)
    } else {
        match Block::zeroed(size, 64) {
            Some(block) => (block.span().start, Some(block)),
            None => return E_OUTOFMEMORY,
        }
    };
    let heap = Box::new(Heap {
        header: Header::new(&FUNCTIONS),
        desc: description,
        start,
        block,
        touched: Mutex::new(BTreeSet::new()),
        known: Mutex::new(Known::Never),
        #[cfg(windows)]
        host: Default::default(),
    });
    let (span, at) = (heap.span(), (&raw const *heap) as usize);
    let hr = object::hand_out(heap, wanted, out);
    if hr == object::S_OK && description.flags & SHADER_VISIBLE != 0 {
        heaps().push((span, at));
    }
    hr
}

/// Device method `GetDescriptorHandleIncrementSize`.
pub extern "system" fn increment_size(_: This, kind: u32) -> u32 {
    census::called(census::Kind::Device, 15);
    record::increment(kind).unwrap_or(0)
}

/// Device method `CreateConstantBufferView(desc, handle)`.
pub extern "system" fn create_cbv(_: This, desc: *const [u32; 4], handle: u64) {
    census::called(census::Kind::Device, 17);
    if let Some([low, high, size, _]) = read::value(desc) {
        write(handle, View::Constants { address: u64::from(low) | u64::from(high) << 32, size });
    }
}

/// Device method `CreateShaderResourceView(resource, desc, handle)`.
pub extern "system" fn create_srv(_: This, resource: This, desc: *const [u32; 10], handle: u64) {
    census::called(census::Kind::Device, 18);
    write(handle, View::Shader { resource: serial_of(resource), desc: read::value(desc) });
}

/// Device method `CreateUnorderedAccessView(resource, counter, desc,
/// handle)`.
pub extern "system" fn create_uav(_: This, resource: This, counter: This, desc: *const [u32; 10], handle: u64) {
    census::called(census::Kind::Device, 19);
    let view = View::Unordered { resource: serial_of(resource), counter: serial_of(counter), desc: read::value(desc) };
    write(handle, view);
}

/// Device method `CreateRenderTargetView(resource, desc, handle)`.
pub extern "system" fn create_rtv(_: This, resource: This, desc: *const [u32; 6], handle: u64) {
    census::called(census::Kind::Device, 20);
    write(handle, View::Target { resource: serial_of(resource), desc: read::value(desc), depth: false });
}

/// Device method `CreateDepthStencilView(resource, desc, handle)`.
pub extern "system" fn create_dsv(_: This, resource: This, desc: *const [u32; 6], handle: u64) {
    census::called(census::Kind::Device, 21);
    write(handle, View::Target { resource: serial_of(resource), desc: read::value(desc), depth: true });
}

/// Device method `CreateSampler(desc, handle)`.
pub extern "system" fn create_sampler(_: This, desc: *const [u32; 13], handle: u64) {
    census::called(census::Kind::Device, 22);
    if let Some(desc) = read::value(desc) {
        write(handle, View::Sampler(desc));
    }
}

/// Device method 0x1e8, the console's sampler form (27 words).
pub extern "system" fn create_sampler_x(_: This, desc: *const [u32; 27], handle: u64) {
    census::called(census::Kind::Device, 61);
    if let Some(desc) = read::value(desc) {
        write(handle, View::ConsoleSampler(desc));
    }
}

/// Device methods 0x230 and 0x238: read and write views of memory the
/// title placed itself `(resource desc, view desc and address, handle)`.
/// They name bytes with no resource object; what owns those bytes is asked
/// when a draw reads them ([`crate::resource::placed`]).
pub extern "system" fn create_placed_view<const SLOT: usize>(
    _: This,
    resource: *const [u32; 14],
    desc: *const [u32; 16],
    handle: u64,
) {
    census::called(census::Kind::Device, SLOT);
    if let (Some(resource), Some(desc)) = (read::value(resource), read::value(desc)) {
        write(handle, View::Placed(Placed::of(SLOT == 71, resource, &desc)));
    }
}

/// Device method `CopyDescriptorsSimple(count, dst, src, type)`: the
/// slots' bytes.
pub extern "system" fn copy_simple(_: This, count: u32, dst: u64, src: u64, kind: u32) {
    census::called(census::Kind::Device, 24);
    let Some(step) = record::increment(kind) else {
        return;
    };
    let len = u64::from(count) * u64::from(step);
    if title::copy(dst, src, len) {
        touched(dst, len);
    }
}

/// Device method `CopyDescriptors`: ranges of slots to ranges of slots, in
/// order, as on PC (null size arrays mean one slot per range).
#[allow(clippy::too_many_arguments)] // the method's own arguments
pub extern "system" fn copy(
    this: This,
    dst_ranges: u32,
    dst_starts: *const u64,
    dst_sizes: *const u32,
    src_ranges: u32,
    src_starts: *const u64,
    src_sizes: *const u32,
    kind: u32,
) {
    census::called(census::Kind::Device, 23);
    let Some(step) = record::increment(kind).map(u64::from) else {
        return;
    };
    let slots = |starts: *const u64, sizes: *const u32, ranges: u32| -> Vec<u64> {
        let sizes = read::array(sizes, ranges);
        let starts = read::array(starts, ranges);
        let each = |(i, &start): (usize, &u64)| {
            let n = sizes.get(i).copied().unwrap_or(1);
            (0..u64::from(n)).map(move |k| start + k * step)
        };
        starts.iter().enumerate().flat_map(each).collect()
    };
    let (to, from) = (slots(dst_starts, dst_sizes, dst_ranges), slots(src_starts, src_sizes, src_ranges));
    for (&dst, &src) in to.iter().zip(&from) {
        copy_simple(this, 1, dst, src, kind);
    }
}

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Heap>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<Heap>(this)
}
extern "system" fn desc(this: This, out: *mut DescriptorHeapDesc) {
    census::called(census::Kind::DescriptorHeap, 8);
    if let Some(heap) = object::cast::<Heap>(this) {
        read::put(out, heap.desc);
    }
}
/// The same address for the CPU and the GPU start: one memory.
extern "system" fn start(this: This) -> u64 {
    census::called(census::Kind::DescriptorHeap, 9);
    object::cast::<Heap>(this).map_or(0, |h| h.start)
}

static FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::DescriptorHeap as usize }, 24>();
    f[0] = query as Slot;
    f[2] = release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    f[8] = desc as Slot;
    f[9] = start as Slot;
    f[10] = start as Slot;
    Table(f)
};

#[cfg(test)]
mod tests;
