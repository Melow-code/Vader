//! Reviewer's tests of the counts of the card's memory.

use super::*;
use crate::host::host;

/// `[alive, bytes, made]` of `what`, over the lines of this file alone.
fn of(what: &str) -> [u64; 3] {
    let rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
    rows.iter().flatten().filter(|(key, _)| key.1 == what && key.2.file().ends_with("review.rs")).fold([0; 3], |sum, (_, row)| {
        let n = [&row.alive, &row.bytes, &row.made].map(|n| n.load(Ordering::Relaxed));
        std::array::from_fn(|i| sum[i] + n[i])
    })
}

fn desc(side: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(side),
        Height: side,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        ..Default::default()
    }
}

fn card_heap(bytes: u64) -> Option<ID3D12Heap> {
    let d = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
        ..Default::default()
    };
    let mut made = None;
    // SAFETY: plain creation.
    unsafe { host()?.device.CreateHeap(&d, &mut made) }.ok()?;
    made
}

#[test]
fn made_and_dropped_on_several_threads_comes_to_nothing() {
    let Some(host) = host() else { return };
    let queue = std::sync::mpsc::channel::<ID3D12Heap>();
    std::thread::scope(|s| {
        for _ in 0..4 {
            let send = queue.0.clone();
            s.spawn(move || {
                tests::ON.set(true);
                for k in 0..50 {
                    if k % 5 == 0 {
                        // Dropped on another thread, by one whose count is off.
                        let h = card_heap(1 << 20).unwrap();
                        heap(&h, "review: shared heap");
                        send.send(h).unwrap();
                    }
                    let b = host.uav_buffer(70_000).unwrap();
                    resource(&b, "review: threads");
                }
            });
        }
        drop(queue.0);
        let mut n = 0;
        for h in queue.1 {
            assert!(of("review: shared heap")[0] >= 1);
            drop(h);
            n += 1;
        }
        assert_eq!(n, 40);
    });
    assert_eq!(of("review: threads"), [0, 0, 200]);
    assert_eq!(of("review: shared heap"), [0, 0, 40]);
}

/// A heap shared by two placed textures: its bytes once, until the last of
/// them goes (they hold it).
#[test]
fn a_heap_under_placed_textures_is_counted_once() {
    let Some(host) = host() else { return };
    tests::ON.set(true);
    let h = card_heap(4 << 20).unwrap();
    heap(&h, "review: placed under");
    let place = |at: u64| {
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation inside the heap.
        unsafe { host.device.CreatePlacedResource(&h, at, &desc(256), D3D12_RESOURCE_STATE_COMMON, None, &mut made) }.unwrap();
        made.unwrap()
    };
    let (a, b) = (place(0), place(1 << 20));
    assert_eq!(of("review: placed under"), [1, 4 << 20, 1]);
    drop((a, b));
    drop(h);
    assert_eq!(of("review: placed under"), [0, 0, 1]);
}

/// The same thing told twice is one thing; a reserved one has no memory.
#[test]
fn told_twice_is_once_and_reserved_is_nothing() {
    let Some(host) = host() else { return };
    tests::ON.set(true);
    let (b, line) = (host.uav_buffer(65536).unwrap(), line!());
    // (The other tests make such buffers on other lines, meanwhile.)
    let first = || {
        let rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        let row = rows.iter().flatten().find(|(k, _)| k.1 == "buffer shaders write" && k.2.file().ends_with("review.rs") && k.2.line() == line);
        row.map(|(_, r)| r.alive.load(Ordering::Relaxed))
    };
    assert_eq!(first(), Some(1));
    resource(&b, "review: twice");
    resource(&b, "review: twice");
    assert_eq!(of("review: twice"), [1, 65536, 2]);
    assert_eq!(first(), Some(0), "the first count is taken back");
    let mut made: Option<ID3D12Resource> = None;
    let d = D3D12_RESOURCE_DESC { Layout: D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE, ..desc(1024) };
    // SAFETY: plain creation.
    unsafe { host.device.CreateReservedResource(&d, D3D12_RESOURCE_STATE_COMMON, None, &mut made) }.unwrap();
    resource(made.as_ref().unwrap(), "review: reserved");
    assert_eq!(of("review: reserved"), [0; 3]);
}

/// The buffers' makers name the line that asked (this one), and a piece of a
/// block counts nothing of its own.
#[test]
fn buffers_are_told_by_the_line_that_asked() {
    let Some(host) = host() else { return };
    tests::ON.set(true);
    let up = host.upload_buffer_own(1 << 20).unwrap();
    let shared = host.shared_buffer_own(1 << 20).unwrap();
    let back = host.read_back_buffer(1 << 20).unwrap();
    for what in ["upload buffer", "shared buffer", "read back"] {
        let [alive, bytes, _] = of(what);
        assert!(alive >= 1 && bytes >= 1 << 20, "{what}: {alive} of {bytes}");
    }
    let before = of("upload buffer");
    let cut = crate::pool::cpu_buffer(&host.device, crate::pool::CpuBuffer::Upload, 1 << 16).is_some();
    let piece = host.upload_buffer(1 << 16).unwrap();
    if cut {
        assert_eq!(of("upload buffer"), before, "a piece of a block");
    }
    drop((up.0, shared.0, back, piece.0));
}

/// The heaps of levels given on demand, the largest of the layer's when they
/// are on.
#[test]
fn the_heaps_of_levels_on_demand_are_counted() {
    let Some(host) = host() else { return };
    tests::ON.set(true);
    let alive = || {
        let rows = ROWS.lock().unwrap_or_else(|e| e.into_inner());
        rows.iter().flatten().filter(|(key, _)| key.1 == "levels on demand").map(|(_, r)| r.alive.load(Ordering::Relaxed)).sum::<u64>()
    };
    let before = alive();
    let h = crate::tiles::new_heap(&host.device).unwrap();
    assert_eq!(alive(), before + 1);
    drop(h);
    assert_eq!(alive(), before);
}

/// Off, the line asks the system nothing (it answers slowly, and the answer
/// is remembered for other lines).
#[test]
fn off_the_line_asks_nothing() {
    if !on() {
        log(|| panic!("asked"));
    }
    tests::ON.set(true);
    let mut asked = false;
    log(|| {
        asked = true;
        // Less in use than counted, as with things the system put out.
        Some([8 << 30, 0, 8 << 30, 0])
    });
    assert!(asked);
}
