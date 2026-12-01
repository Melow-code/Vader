//! Heaps and resources: buffers and textures the title creates.
//!
//! Forced by the title: a resource is first of all a range of title
//! memory. The title asks where it is (`GetGPUVirtualAddress`), writes
//! there, places views over it, and checks that its back buffers fill the
//! block it set aside for them. So every resource has an address range,
//! taken from the title's own allocator as on the console, even one whose
//! bytes live on the card only (a render target): there the range is an
//! address and nothing else, we neither read nor write it.
//!
//! The owner is decided once, at creation, from the creation flags
//! ([`crate::memory::class`]), and claimed in the ledger. A claim that is
//! refused does not fail the creation, which would stop the title where it
//! makes everything at once: it is said by name, the resource exists, and
//! every use of it is refused. The protections of the pages are not asked
//! here: one resource spans pages of several (the title's 174 MB buffer
//! over its 32-bit heap), so they refuse single writes, not resources.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{AllocationInfo, HeapDesc, HeapProperties, PlacedFootprint, ResourceDesc};
use crate::abi::object::{self, E_INVALIDARG, E_OUTOFMEMORY, Header, Hresult, Kind, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::census;
use crate::memory::class::{self, Owner};
use crate::memory::ledger::ClaimId;
use crate::memory::release::Known;
use crate::memory::title::Block;
use crate::memory::{self, Span};

pub mod footprint;
mod live;
pub mod placed;
pub mod upload;

pub use live::find;

pub type AllocRoutine = extern "system" fn(usize, u64) -> *mut core::ffi::c_void;
pub type FreeRoutine = extern "system" fn(*mut core::ffi::c_void, u64);
static ALLOCATOR: std::sync::OnceLock<(AllocRoutine, FreeRoutine)> = std::sync::OnceLock::new();

/// The title's general allocator, which committed resources take their
/// memory from, as on the console (titles hook it to place graphics
/// memory). Named by the runtime before the device exists.
pub fn use_allocator(alloc: AllocRoutine, free: FreeRoutine) {
    let _ = ALLOCATOR.set((alloc, free));
}

/// Where a resource's address range comes from.
enum Backing {
    /// The title's allocator, with these attributes (it goes back there).
    Allocator(u64),
    /// Memory of ours (no allocator was named: tests).
    Block(#[allow(dead_code)] Block),
    /// The title placed it: in a heap, or at an address.
    Placed,
}

#[repr(C)]
pub struct Resource {
    header: Header,
    desc: ResourceDesc,
    heap: HeapProperties,
    heap_flags: u32,
    /// Tells resources apart that had one address one after the other.
    serial: u64,
    span: Span,
    owner: Owner,
    backing: Backing,
    claim: Option<ClaimId>,
    /// Why its bytes have no single owner, if they have none: every use of
    /// it is refused with this.
    disputed: Option<String>,
    /// What the card has of a title-owned resource's bytes.
    known: Mutex<Known>,
    /// The card's side, made when a command first uses the resource.
    #[cfg(windows)]
    pub(crate) host: crate::host::ResourceSlot,
}

impl Kind for Resource {
    const KIND: census::Kind = census::Kind::Resource;
    fn has_table(table: *const Slot) -> bool {
        [RESOURCE_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::RESOURCE, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

impl Resource {
    pub fn desc(&self) -> &ResourceDesc {
        &self.desc
    }
    pub fn span(&self) -> Span {
        self.span
    }
    pub fn owner(&self) -> Owner {
        self.owner
    }
    pub fn serial(&self) -> u64 {
        self.serial
    }
    pub fn is_buffer(&self) -> bool {
        self.desc.dimension == footprint::BUFFER
    }

    /// Whether commands may use it; the reason when they may not.
    pub fn usable(&self) -> Result<(), &str> {
        self.disputed.as_deref().map_or(Ok(()), Err)
    }

    /// A resource of ours over title memory, which claims nothing and which
    /// the title holds no pointer to.
    fn unclaimed(desc: ResourceDesc, heap: HeapProperties, span: Span, backing: Backing) -> object::Ref<Resource> {
        let made = build(desc, heap, 0, span, backing, Owner::Title, None, None);
        let (serial, at) = (made.serial, (&raw const *made) as usize);
        let held = object::Ref::new(made);
        live::add(serial, span.start, at);
        held
    }

    /// What was asked for at the last release point did not reach the card:
    /// the next one copies everything.
    pub fn release_failed(&self) {
        *self.known.lock().unwrap_or_else(|e| e.into_inner()) = Known::Never;
    }

    /// The pieces of this title-owned resource to copy to the card now.
    /// Remembers that they were asked for: call it once per release point.
    pub fn release(&self) -> Vec<Span> {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        let (pieces, now) = memory::release(self.span, *known);
        *known = now;
        pieces
    }
}

impl Drop for Resource {
    fn drop(&mut self) {
        live::remove(self.serial, self.span.start);
        crate::descriptor::forget_resource(self.serial);
        if let Some(claim) = self.claim {
            memory::with(|shared| shared.ledger.free(self.span, claim));
        }
        if let (Backing::Allocator(attributes), Some(&(_, free))) = (&self.backing, ALLOCATOR.get()) {
            free(self.span.start as *mut _, *attributes);
        }
    }
}

static SERIAL: AtomicU64 = AtomicU64::new(0);

#[allow(clippy::too_many_arguments)] // the fields themselves
fn build(
    desc: ResourceDesc,
    heap: HeapProperties,
    heap_flags: u32,
    span: Span,
    backing: Backing,
    owner: Owner,
    claim: Option<ClaimId>,
    disputed: Option<String>,
) -> Box<Resource> {
    Box::new(Resource {
        header: Header::new(&RESOURCE_FUNCTIONS),
        desc,
        heap,
        heap_flags,
        serial: SERIAL.fetch_add(1, Ordering::Relaxed) + 1,
        span,
        owner,
        backing,
        claim,
        disputed,
        known: Mutex::new(Known::Never),
        #[cfg(windows)]
        host: Default::default(),
    })
}

/// A placed resource over pages of more than one protection, or over pages
/// the card may not write: said once for each such place, the first few.
fn say_protections(desc: &ResourceDesc, span: Span, owner: Owner, placed: bool) {
    static SAID: Mutex<std::collections::BTreeSet<Span>> = Mutex::new(std::collections::BTreeSet::new());
    if !placed {
        return;
    }
    let stated = memory::with(|shared| shared.ledger.stated_in(span));
    let writes = owner != Owner::Title;
    if stated.len() < 2 && !(writes && stated.iter().any(|(_, a)| a.read_only_for_the_card())) {
        return;
    }
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if said.len() < 32 && said.insert(span) {
        let parts: Vec<String> =
            stated.iter().map(|(part, access)| format!("{:#x}+{:#x} {access:?}", part.start, part.len)).collect();
        tracing::info!(?desc, ?owner, start = format_args!("{:#x}", span.start), len = format_args!("{:#x}", span.len),
            stated = %parts.join("; "), "vader-gpu: a resource over pages of several protections");
    }
}

fn hand_out(
    desc: ResourceDesc,
    heap: HeapProperties,
    heap_flags: u32,
    span: Span,
    backing: Backing,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    let owner = class::owner(class::use_of(desc.flags), desc.dimension == footprint::BUFFER);
    say_protections(&desc, span, owner, matches!(backing, Backing::Placed));
    let (claim, disputed) = match memory::with(|shared| shared.ledger.claim(span, owner)) {
        Ok(claim) => (Some(claim), None),
        Err(conflict) => {
            let why = format!("two owners of the same bytes (aliased resources are not written): {conflict}");
            census::unsupported_use(census::Kind::Device, 29, format_args!("{desc:?}: {why}"));
            (None, Some(why))
        }
    };
    let resource = build(desc, heap, heap_flags, span, backing, owner, claim, disputed);
    let (serial, at) = (resource.serial, (&raw const *resource) as usize);
    let hr = object::hand_out(resource, wanted, out);
    if hr == S_OK {
        live::add(serial, span.start, at);
    }
    hr
}

/// Device method `GetResourceAllocationInfo`, which returns its structure
/// through a first hidden argument, before `this` (as `victory-gpu` found
/// the title to call it): the sum of the descriptions' footprints.
pub extern "system" fn allocation_info(
    out: *mut AllocationInfo,
    _: This,
    _visible: u32,
    count: u32,
    descs: *const ResourceDesc,
) -> *mut AllocationInfo {
    census::called(census::Kind::Device, 25);
    let mut total = AllocationInfo { size: 0, alignment: 64 << 10 };
    for desc in read::array(descs, count) {
        match footprint::of(&desc) {
            Ok(info) => {
                total.size = total.size.next_multiple_of(info.alignment) + info.size;
                total.alignment = total.alignment.max(info.alignment);
            }
            Err(why) => {
                census::unsupported_use(census::Kind::Device, 25, format_args!("{desc:?}: {why}"));
                total = AllocationInfo { size: u64::MAX, alignment: 0 };
                break;
            }
        }
    }
    read::put(out, total);
    out
}

/// Device method `GetCustomHeapProperties(node mask, heap type)`, which
/// returns its structure through a first hidden argument, before `this` (as
/// `GetResourceAllocationInfo` does): what a standard heap type is as a
/// custom heap. PC's definition, on the console's memory: unified and
/// cache-coherent (as the architecture query says), so every type is in the
/// one pool (1), the default heap's pages are not the CPU's (1), the others
/// are write-back (3). The title asks for the default heap (type 1, node 1).
pub extern "system" fn custom_heap_properties(
    out: *mut HeapProperties,
    _: This,
    nodes: u32,
    kind: u32,
) -> *mut HeapProperties {
    census::called(census::Kind::Device, 26);
    const CUSTOM: u32 = 4;
    let cpu_pages = match kind {
        1 => 1,
        2 | 3 => 3,
        _ => 0,
    };
    if cpu_pages == 0 {
        census::unsupported_use(census::Kind::Device, 26, format_args!("heap type {kind} is not one of PC's three"));
    }
    let nodes = nodes.max(1);
    let pool = u32::from(cpu_pages != 0);
    read::put(out, HeapProperties { kind: CUSTOM, cpu_pages, pool, creation_nodes: nodes, visible_nodes: nodes });
    out
}

/// Device methods `CreateCommittedResource` and the console's
/// `CreateCommittedResourceX` (its extra options tune compression we do
/// not have): memory from the title's allocator, then the resource.
pub extern "system" fn create_committed(
    _: This,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    _state: u32,
    _clear: *const u8,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 27);
    let (Some(heap), Some(desc)) = (read::value(heap), read::value(desc)) else {
        return E_INVALIDARG;
    };
    let info = match footprint::of(&desc) {
        Ok(info) => info,
        Err(why) => {
            census::unsupported_use(census::Kind::Device, 27, format_args!("{desc:?}: {why}"));
            return E_INVALIDARG;
        }
    };
    let (span, backing) = match ALLOCATOR.get() {
        Some(&(alloc, _)) => {
            let attributes = footprint::allocator_attributes(info, heap.kind);
            let at = alloc(info.size as usize, attributes) as u64;
            if at == 0 {
                return E_OUTOFMEMORY;
            }
            let span = Span::new(at, info.size);
            memory::title::zero(span);
            (span, Backing::Allocator(attributes))
        }
        None => match Block::zeroed(info.size, info.alignment) {
            Some(block) => (block.span(), Backing::Block(block)),
            None => return E_OUTOFMEMORY,
        },
    };
    hand_out(desc, heap, heap_flags, span, backing, wanted, out)
}

/// Device method 0x3f8, the committed creation of the enhanced-barrier
/// interfaces `(heap, heap flags, desc, initial layout, clear value,
/// protected session, castable count, castable formats, iid, out)`: the
/// title's back buffers come through it.
#[allow(clippy::too_many_arguments)] // the method's own arguments
pub extern "system" fn create_committed3(
    this: This,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    _layout: u32,
    clear: *const u8,
    _protected: This,
    _castable_count: u32,
    _castable: *const u32,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 127);
    create_committed(this, heap, heap_flags, desc, 0, clear, wanted, out)
}

/// Device method 0x428: a resource at an address the title chose.
pub extern "system" fn create_at_address(
    _: This,
    address: u64,
    desc: *const ResourceDesc,
    _layout: u32,
    _clear: *const u8,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 133);
    let Some(desc) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let info = match footprint::of(&desc) {
        Ok(info) if address != 0 => info,
        Ok(_) => return E_INVALIDARG,
        Err(why) => {
            census::unsupported_use(census::Kind::Device, 133, format_args!("{desc:?}: {why}"));
            return E_INVALIDARG;
        }
    };
    let heap = HeapProperties { kind: 1, ..HeapProperties::default() };
    hand_out(desc, heap, 0, Span::new(address, info.size), Backing::Placed, wanted, out)
}

/// A heap: a block of title memory resources are placed in.
#[repr(C)]
pub struct Heap {
    header: Header,
    desc: HeapDesc,
    span: Span,
    backing: Backing,
}

impl Kind for Heap {
    const KIND: census::Kind = census::Kind::Heap;
    fn has_table(table: *const Slot) -> bool {
        [HEAP_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::HEAP, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

impl Drop for Heap {
    fn drop(&mut self) {
        if let (Backing::Allocator(attributes), Some(&(_, free))) = (&self.backing, ALLOCATOR.get()) {
            free(self.span.start as *mut _, *attributes);
        }
    }
}

/// Device method `CreateHeap`.
pub extern "system" fn create_heap(_: This, desc: *const HeapDesc, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 28);
    let Some(desc) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let info = AllocationInfo { size: desc.size, alignment: desc.alignment.max(64 << 10) };
    if info.size == 0 || !info.alignment.is_power_of_two() {
        return E_INVALIDARG;
    }
    let (span, backing) = match ALLOCATOR.get() {
        Some(&(alloc, _)) => {
            let attributes = footprint::allocator_attributes(info, desc.properties.kind);
            let at = alloc(info.size as usize, attributes) as u64;
            if at == 0 {
                return E_OUTOFMEMORY;
            }
            (Span::new(at, info.size), Backing::Allocator(attributes))
        }
        None => match Block::zeroed(info.size, info.alignment) {
            Some(block) => (block.span(), Backing::Block(block)),
            None => return E_OUTOFMEMORY,
        },
    };
    object::hand_out(Box::new(Heap { header: Header::new(&HEAP_FUNCTIONS), desc, span, backing }), wanted, out)
}

/// Device method `CreatePlacedResource(heap, offset, desc, state, clear,
/// iid, out)`.
pub extern "system" fn create_placed(
    _: This,
    heap: This,
    offset: u64,
    desc: *const ResourceDesc,
    _state: u32,
    _clear: *const u8,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 29);
    let (Some(heap), Some(desc)) = (object::cast::<Heap>(heap), read::value(desc)) else {
        return E_INVALIDARG;
    };
    let info = match footprint::of(&desc) {
        Ok(info) => info,
        Err(why) => {
            census::unsupported_use(census::Kind::Device, 29, format_args!("{desc:?}: {why}"));
            return E_INVALIDARG;
        }
    };
    let Some(start) = heap.span.start.checked_add(offset) else {
        return E_INVALIDARG;
    };
    let span = Span::new(start, info.size);
    if !heap.span.contains(span) {
        return E_INVALIDARG;
    }
    hand_out(desc, heap.desc.properties, heap.desc.flags, span, Backing::Placed, wanted, out)
}

/// Device method `GetCopyableFootprints`, by PC's rules: rows aligned to
/// 256 bytes, subresources to 512, mips then array slices.
#[allow(clippy::too_many_arguments)] // the method's own arguments
pub extern "system" fn copyable_footprints(
    _: This,
    desc: *const ResourceDesc,
    first: u32,
    count: u32,
    base: u64,
    layouts: *mut PlacedFootprint,
    rows: *mut u32,
    row_sizes: *mut u64,
    total: *mut u64,
) {
    census::called(census::Kind::Device, 38);
    let Some(desc) = read::value(desc) else {
        return;
    };
    let Some(format) = victory_formats::texture::format(desc.format).filter(|_| desc.dimension != footprint::BUFFER)
    else {
        census::unsupported_use(census::Kind::Device, 38, format_args!("footprints of {desc:?}"));
        read::put(total, u64::MAX);
        return;
    };
    let mips = u32::from(desc.mip_levels.max(1));
    let mut offset = base;
    for i in 0..count {
        let mip = (first + i) % mips;
        let side = |texels: u64| (texels >> mip).max(1);
        let (width, height) = (side(desc.width) as u32, side(u64::from(desc.height)) as u32);
        let depth = if desc.dimension == 4 { side(u64::from(desc.depth_or_array_size)) as u32 } else { 1 };
        let (row_bytes, row_count) =
            (u64::from(width.div_ceil(format.block)) * u64::from(format.bytes), height.div_ceil(format.block));
        let pitch = row_bytes.next_multiple_of(256);
        offset = offset.next_multiple_of(512);
        let placed = PlacedFootprint { offset, format: desc.format, width, height, depth, row_pitch: pitch as u32, pad: 0 };
        read::put_at(layouts, i as usize, placed);
        read::put_at(rows, i as usize, row_count);
        read::put_at(row_sizes, i as usize, row_bytes);
        offset += pitch * u64::from(row_count) * u64::from(depth);
    }
    read::put(total, offset - base);
}

extern "system" fn resource_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Resource>(this, wanted, out)
}
extern "system" fn resource_release(this: This) -> u32 {
    object::release::<Resource>(this)
}
/// `Map`: memory is the title's already; the answer is the address.
extern "system" fn map(this: This, _sub: u32, _read: *const u8, out: *mut u64) -> Hresult {
    census::called(census::Kind::Resource, 8);
    let Some(resource) = object::cast::<Resource>(this) else {
        return E_INVALIDARG;
    };
    // (A buffer both processors write is mapped for the CPU's part of it.)
    if resource.owner == Owner::Card {
        // The title would read or fill a texture the card owns through
        // the CPU: that is the "both" class, which is not written.
        census::unsupported_use(census::Kind::Resource, 8, format_args!("Map of a card-owned resource {:?}", resource.desc));
    }
    read::put(out, resource.span.start);
    S_OK
}
extern "system" fn unmap(_: This, _sub: u32, _written: *const u8) {
    census::called(census::Kind::Resource, 9);
}
extern "system" fn resource_desc(this: This, out: *mut ResourceDesc) {
    census::called(census::Kind::Resource, 10);
    if let Some(resource) = object::cast::<Resource>(this) {
        read::put(out, resource.desc);
    }
}
extern "system" fn gpu_address(this: This) -> u64 {
    census::called(census::Kind::Resource, 11);
    object::cast::<Resource>(this).map_or(0, |r| r.span.start)
}
extern "system" fn heap_properties(this: This, properties: *mut HeapProperties, flags: *mut u32) -> Hresult {
    census::called(census::Kind::Resource, 14);
    let Some(resource) = object::cast::<Resource>(this) else {
        return E_INVALIDARG;
    };
    read::put(properties, resource.heap);
    read::put(flags, resource.heap_flags);
    S_OK
}
extern "system" fn heap_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Heap>(this, wanted, out)
}
extern "system" fn heap_release(this: This) -> u32 {
    object::release::<Heap>(this)
}
extern "system" fn heap_desc(this: This, out: *mut HeapDesc) {
    census::called(census::Kind::Heap, 8);
    if let Some(heap) = object::cast::<Heap>(this) {
        read::put(out, heap.desc);
    }
}

static HEAP_FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::Heap as usize }, 24>();
    f[0] = heap_query as Slot;
    f[2] = heap_release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    f[8] = heap_desc as Slot;
    Table(f)
};

static RESOURCE_FUNCTIONS: Table<32> = {
    let mut f = object::table::<{ census::Kind::Resource as usize }, 32>();
    f[0] = resource_query as Slot;
    f[2] = resource_release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    f[8] = map as Slot;
    f[9] = unmap as Slot;
    f[10] = resource_desc as Slot;
    f[11] = gpu_address as Slot;
    f[14] = heap_properties as Slot;
    Table(f)
};

#[cfg(test)]
mod tests;
