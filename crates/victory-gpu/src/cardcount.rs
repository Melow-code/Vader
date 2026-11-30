//! Who holds the card's memory (`VICTORY_CARD_COUNT=1`; off by default): the
//! bytes alive of every heap, resource and descriptor heap the layer makes, by
//! what it is and by the line that asked for it, beside what the system says
//! the process uses. What is left over is the driver's, the swap chain's and
//! what is made by libraries (DLSS, frame generation).
//!
//! Counters only. With the switch off nothing is attached and nothing counted;
//! with it on an object of ours hangs on each thing counted (private data, as
//! the pool's pieces have) and takes its bytes off the count when the thing
//! goes. It takes no lock then: it may go inside any call.
//!
//! Rows are kept for the run; a row is a kind and a line of the source, so
//! there are some dozens.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::Location;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// Whether it counts.
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if tests::ON.get() {
        return true;
    }
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_CARD_COUNT").is_some_and(|v| v == "1"))
}

/// Where a thing lies.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
enum Place {
    Card,
    Pc,
}

#[derive(Default)]
struct Row {
    alive: AtomicU64,
    bytes: AtomicU64,
    /// Made since the start.
    made: AtomicU64,
}

type Key = (Place, &'static str, &'static Location<'static>);

/// (Rows are never freed: what hangs on a thing points at its row.)
static ROWS: Mutex<Option<HashMap<Key, &'static Row>>> = Mutex::new(None);

fn row(key: Key) -> &'static Row {
    let mut rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    rows.get_or_insert_default().entry(key).or_insert_with(|| Box::leak(Box::default()))
}

/// Pipelines the host made since the start.
static PIPELINES: AtomicU64 = AtomicU64::new(0);

/// What hangs on a thing counted.
#[repr(C)]
struct Tag {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    row: &'static Row,
    bytes: u64,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static TAG: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);
const KEY: GUID = GUID::from_u128(0x2d0c_5c1e_77b4_4c0e_9d1b_3a51_0c6b_8f42);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32 as i32);
    // SAFETY: a COM call's arguments.
    unsafe {
        if *iid != IUnknown::IID {
            *out = std::ptr::null_mut();
            return E_NOINTERFACE;
        }
        add_ref(this);
        *out = this;
    }
    HRESULT(0)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: a live tag.
    unsafe { (*this.cast::<Tag>()).references.fetch_add(1, Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: a live tag; freed by whoever drops the last reference.
    unsafe {
        let left = (*this.cast::<Tag>()).references.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            let tag = Box::from_raw(this.cast::<Tag>());
            tag.row.alive.fetch_sub(1, Ordering::Relaxed);
            tag.row.bytes.fetch_sub(tag.bytes, Ordering::Relaxed);
        }
        left
    }
}

fn hang(object: &ID3D12Object, key: Key, bytes: u64) {
    let row = row(key);
    row.made.fetch_add(1, Ordering::Relaxed);
    row.alive.fetch_add(1, Ordering::Relaxed);
    row.bytes.fetch_add(bytes, Ordering::Relaxed);
    let made = Box::into_raw(Box::new(Tag { methods: &TAG.0, references: AtomicU32::new(1), row, bytes }));
    // SAFETY: a COM object of ours with one reference, which this takes and
    // drops at the end; the thing takes its own. Refused, it goes here and
    // takes its bytes off again.
    unsafe {
        let tag = IUnknown::from_raw(made.cast());
        let _ = object.SetPrivateDataInterface(&KEY, &tag);
    }
}

fn place(heap: &D3D12_HEAP_PROPERTIES) -> Place {
    match heap.Type {
        D3D12_HEAP_TYPE_DEFAULT | D3D12_HEAP_TYPE_GPU_UPLOAD => Place::Card,
        D3D12_HEAP_TYPE_CUSTOM if heap.MemoryPoolPreference == D3D12_MEMORY_POOL_L1 => Place::Card,
        _ => Place::Pc,
    }
}

/// A committed resource was made: counted as `what`, under the caller's line.
#[track_caller]
pub(crate) fn resource(resource: &ID3D12Resource, what: &'static str) {
    if on() {
        resource_at(resource, what, Location::caller());
    }
}

/// The same under line `at`.
pub(crate) fn resource_at(resource: &ID3D12Resource, what: &'static str, at: &'static Location<'static>) {
    if !on() {
        return;
    }
    let mut heap = D3D12_HEAP_PROPERTIES::default();
    // SAFETY: plain queries of a live resource.
    let bytes = unsafe {
        if resource.GetHeapProperties(Some(&mut heap), None).is_err() {
            return; // reserved: no memory of its own
        }
        let mut device: Option<ID3D12Device> = None;
        if resource.GetDevice(&mut device).is_err() {
            return;
        }
        device.map_or(0, |d| d.GetResourceAllocationInfo(0, &[resource.GetDesc()]).SizeInBytes)
    };
    if bytes == u64::MAX {
        return;
    }
    if let Ok(object) = resource.cast() {
        hang(&object, (place(&heap), what, at), bytes);
    }
}

/// A heap was made.
#[track_caller]
pub(crate) fn heap(heap: &ID3D12Heap, what: &'static str) {
    if !on() {
        return;
    }
    // SAFETY: a plain query of a live heap.
    let desc = unsafe { heap.GetDesc() };
    if let Ok(object) = heap.cast() {
        hang(&object, (place(&desc.Properties), what, Location::caller()), desc.SizeInBytes);
    }
}

/// A descriptor heap was made.
#[track_caller]
pub(crate) fn descriptors(heap: &ID3D12DescriptorHeap, what: &'static str) {
    if !on() {
        return;
    }
    // SAFETY: plain queries of a live heap.
    let (desc, step) = unsafe {
        let desc = heap.GetDesc();
        let mut device: Option<ID3D12Device> = None;
        if heap.GetDevice(&mut device).is_err() {
            return;
        }
        (desc, device.map_or(0, |d| d.GetDescriptorHandleIncrementSize(desc.Type)))
    };
    let place = if desc.Flags.contains(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE) { Place::Card } else { Place::Pc };
    if let Ok(object) = heap.cast() {
        hang(&object, (place, what, Location::caller()), u64::from(desc.NumDescriptors) * u64::from(step));
    }
}

/// The host made a pipeline.
pub(crate) fn pipeline() {
    if on() {
        PIPELINES.fetch_add(1, Ordering::Relaxed);
    }
}

/// The rows with the most bytes in `place`, as text, and all its bytes.
fn rows(place: Place, most: usize) -> (String, u64) {
    let mut all: Vec<(Key, [u64; 3])> = ROWS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .flatten()
        .filter(|(key, _)| key.0 == place)
        .map(|(key, row)| (*key, [&row.alive, &row.bytes, &row.made].map(|n| n.load(Ordering::Relaxed))))
        .collect();
    let sum = all.iter().map(|r| r.1[1]).sum();
    all.sort_unstable_by_key(|r| (std::cmp::Reverse(r.1[1]), r.0.1, r.0.2.line()));
    let mut text = String::new();
    for ((_, what, at), [alive, bytes, made]) in all.iter().take(most) {
        let file = at.file().rsplit(['/', '\\']).next().unwrap_or_default();
        text += &format!("; {what} ({file}:{}): {alive} of {} MB ({made} made)", at.line(), bytes >> 20);
    }
    if all.len() > most {
        let rest: u64 = all[most..].iter().map(|r| r.1[1]).sum();
        text += &format!("; {} more kinds: {} MB", all.len() - most, rest >> 20);
    }
    (text, sum)
}

/// For the log, with the frame-rate line: `video` is the card's budget and
/// use, and the use of the PC's memory, as the system counts them (asked only
/// when it counts).
pub(crate) fn log(video: impl FnOnce() -> Option<[u64; 4]>) {
    if !on() {
        return;
    }
    let (card, card_bytes) = rows(Place::Card, 24);
    let (pc, pc_bytes) = rows(Place::Pc, 16);
    let [budget, used, _, shared] = video().unwrap_or_default();
    tracing::info!(
        "the card's memory by who made it (VICTORY_CARD_COUNT=1): the system says {} MB in use of a budget of {} MB, counted here {} MB, \
         not accounted for {} MB ({} pipelines made){card}",
        used >> 20,
        budget >> 20,
        card_bytes >> 20,
        (used as i64 - card_bytes as i64) >> 20,
        PIPELINES.load(Ordering::Relaxed),
    );
    tracing::info!(
        "the PC's memory shared with the card by who made it: the system says {} MB in use, counted here {} MB, not accounted for {} MB{pc}",
        shared >> 20,
        pc_bytes >> 20,
        (shared as i64 - pc_bytes as i64) >> 20,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // (A thread's own: the tests run side by side.)
    thread_local! {
        pub(super) static ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn bytes_of(what: &str) -> [u64; 3] {
        let rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        rows.iter().flatten().filter(|(key, _)| key.1 == what).fold([0; 3], |mut sum, (_, row)| {
            sum[0] += row.alive.load(Ordering::Relaxed);
            sum[1] += row.bytes.load(Ordering::Relaxed);
            sum[2] += row.made.load(Ordering::Relaxed);
            sum
        })
    }

    #[test]
    fn what_is_made_is_counted_while_it_lives() {
        let Some(host) = crate::host::host() else { return };
        ON.set(true);
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: 3 << 20,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
            ..Default::default()
        };
        let mut made: Option<ID3D12Heap> = None;
        // SAFETY: plain creation.
        unsafe { host.device.CreateHeap(&desc, &mut made) }.unwrap();
        let made = made.unwrap();
        heap(&made, "a test's heap");
        let buffer = host.uav_buffer(100_000).unwrap();
        resource(&buffer, "a test's buffer");
        assert_eq!(bytes_of("a test's heap"), [1, 3 << 20, 1]);
        assert_eq!(bytes_of("a test's buffer"), [1, 128 << 10, 1]);
        let again = buffer.clone();
        drop(buffer);
        assert_eq!(bytes_of("a test's buffer")[0], 1, "a reference is left");
        drop(again);
        drop(made);
        assert_eq!(bytes_of("a test's heap"), [0, 0, 1]);
        assert_eq!(bytes_of("a test's buffer"), [0, 0, 1]);
        let (text, _) = rows(Place::Card, 64);
        assert!(text.contains("a test's heap (cardcount.rs:"), "{text}");
        ON.set(false);
    }

    #[test]
    fn counting_changes_no_reference_count() {
        let Some(host) = crate::host::host() else { return };
        let buffer = host.uav_buffer(65536).unwrap();
        let before = crate::host::references(&buffer);
        resource_at_on(&buffer);
        assert_eq!(crate::host::references(&buffer), before, "idle sweeps go by it");
    }

    fn resource_at_on(buffer: &ID3D12Resource) {
        ON.set(true);
        resource(buffer, "a test's reference");
        ON.set(false);
    }
}

#[cfg(test)]
mod review;
