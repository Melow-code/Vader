//! Review of work/neo-room: the pass over textures picked by index with the
//! card at its line, end to end on the card (`VICTORY_TEXTURE_PLACES`), each
//! setting in a process of its own.
use super::*;
use crate::descriptor::{Heap, create_placed_srv, test_heap};
use crate::pool::places_review::blocks;
use crate::resource::{KINDS, made_copy, texture_at};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};

const CHILD: &str = "VICTORY_REVIEW_ROOM";
const MIB: u64 = 1 << 20;

fn child(name: &str, env: &[(&str, &str)]) -> String {
    let mut run = std::process::Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", &format!("draw::review_room::{name}"), "--ignored", "--nocapture"]);
    // (Without the allowance past the line for slots that show nothing, which would serve
    // them without a place; a test that wants it sets it.)
    run.env_remove("VICTORY_TEXTURE_PLACES")
        .env(CHILD, "1")
        .env("VICTORY_VRAM_BUDGET_MB", "4096")
        .env("VICTORY_TEXTURE_FIRST_UPLOAD_MB", "0")
        .envs(env.iter().copied());
    let out = run.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for l in text.lines().filter(|l| l.contains("REVIEW")) {
        eprintln!("{env:?}: {l}");
    }
    assert!(out.status.success() && text.contains("1 passed"), "{env:?}: {text}");
    text
}

fn wait(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// A square RGBA8 texture of one level.
fn words(side: u32) -> [u32; 14] {
    [3, 0, 0, 0, side, 0, side, 0x1_0001, 28, 1, 0, 0x105, 0, 0]
}

fn memory(bytes: usize) -> u64 {
    // SAFETY: memory of our own that stays.
    let at = unsafe { VirtualAlloc(std::ptr::null(), bytes, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as u64;
    assert_ne!(at, 0);
    at
}

/// The bytes one such texture has in title memory.
fn bytes(side: u32) -> usize {
    (crate::resource::placed_bytes(&words(side)).unwrap() as usize).next_multiple_of(0x1_0000)
}

/// Slot `slot` of the title's shows the texture at `at`.
fn show(heap: &Heap, slot: u32, at: u64, side: u32) {
    show_at(heap.handle(slot).unwrap(), at, side);
}

/// The slot whose record is at `handle` shows the texture at `at`.
fn show_at(handle: u64, at: u64, side: u32) {
    let mut d = [0u32; 16];
    (d[0], d[1], d[2], d[5], d[10], d[11]) = (28, 4, 5768, 1, at as u32, (at >> 32) as u32);
    create_placed_srv(std::ptr::null(), &words(side), &d, handle);
}

/// A card whose texture blocks have `n` places of a square RGBA8 texture free, as many taken,
/// and the queue's line a quarter of a percent of the budget behind it.
fn full(n: usize, side: u32) -> Option<Vec<ID3D12Resource>> {
    std::env::var_os(CHILD)?;
    let host = crate::host::host()?;
    wait(200);
    crate::frame::test_advance();
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(side),
        Height: side,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let all: Vec<_> = (0..2 * n)
        // SAFETY: a valid description.
        .map(|_| unsafe { crate::pool::texture(&host.device, &desc, D3D12_RESOURCE_STATE_COPY_DEST) }.unwrap())
        .collect();
    let kept = all.into_iter().step_by(2).collect();
    wait(2900);
    // Past the floor under which there is always room.
    KINDS[1].fetch_add(3 << 30, Ordering::Relaxed);
    let [budget, used, ..] = host.video_memory().unwrap();
    let weighed = used.saturating_sub(crate::pool::texture_room()) + crate::shadow::card_room_kept();
    let aim = crate::resource::room_line(budget) + budget / 400;
    let keep = aim.checked_sub(weighed).expect("a card with room") / MIB;
    // SAFETY: no other thread of this test reads the environment now.
    unsafe { std::env::set_var("VICTORY_CARD_ROOM_FOR_TARGETS_MB", keep.to_string()) };
    assert!(!crate::resource::room(host.video_memory()), "the card has room");
    Some(kept)
}

struct Passes(HostList);

impl Passes {
    fn new() -> Passes {
        Passes(crate::host::host().unwrap().new_list().unwrap())
    }

    /// One frame's pass, and its list run.
    fn run(&self, heap: &Heap) -> Duration {
        crate::frame::test_advance();
        let began = Instant::now();
        State::default().heap_textures(&self.0, heap, heap.host().unwrap(), None);
        let took = began.elapsed();
        self.0.close();
        crate::host::host().unwrap().execute_sync_internal(&self.0);
        self.0.reset();
        took
    }
}

/// The first level of host texture `t` (RGBA8, `side` texels), in `state`.
fn texels(t: &ID3D12Resource, state: u32, side: u32) -> Vec<u8> {
    let host = crate::host::host().unwrap();
    let len = u64::from(side) * u64::from(side) * 4;
    let (buffer, data) = host.shared_buffer_own(len).unwrap();
    let state = D3D12_RESOURCE_STATES(state as i32);
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
    let turn = |from, to| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(t.clone())),
                Subresource: 0,
                StateBefore: from,
                StateAfter: to,
            }),
        },
    };
    // SAFETY: a copy between live resources, waited for before they go.
    unsafe {
        let d = &host.device;
        let queue: ID3D12CommandQueue =
            d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
        let allocator: ID3D12CommandAllocator = d.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(t.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        Width: side,
                        Height: side,
                        Depth: 1,
                        RowPitch: side * 4,
                    },
                },
            },
        };
        if state != source {
            list.ResourceBarrier(&[turn(state, source)]);
        }
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        if state != source {
            list.ResourceBarrier(&[turn(source, state)]);
        }
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).unwrap())]);
        let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        let began = Instant::now();
        while fence.GetCompletedValue() < 1 {
            assert!(began.elapsed() < Duration::from_secs(20));
            std::thread::yield_now();
        }
        // (A device that went ends the fence, and its copies half done.)
        assert_ne!(fence.GetCompletedValue(), u64::MAX, "the device is gone");
        std::slice::from_raw_parts(data, len as usize).to_vec()
    }
}

fn on() -> bool {
    std::env::var_os("VICTORY_TEXTURE_PLACES").is_some_and(|v| v == "1")
}

/// Slots waiting with the card at its line: without the switch none is
/// served and nothing made; with it all are, no block is made, the card's use
/// does not grow and each texture holds what its memory holds. One whose copy
/// was there already is shown with its memory's bytes, not its old ones.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn served_child() {
    let Some(kept) = full(48, 1024) else { return };
    let host = crate::host::host().unwrap();
    const N: u32 = 120;
    let heap = test_heap(512);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    let side = |i: u32| if i % 5 == 4 { 512 } else { 256 };
    let mine: Vec<_> = (0..N)
        .map(|i| {
            let at = memory(bytes(side(i)));
            // SAFETY: memory of our own.
            unsafe { std::ptr::write_bytes(at as *mut u8, 1 + i as u8, bytes(side(i))) };
            show(heap, i, at, side(i));
            at
        })
        .collect();
    // Two whose copy stands already, made outside of the pass and then
    // written over by the title.
    let there = [0u32, 1].map(|i| {
        let t = texture_at(mine[i as usize], &words(side(i))).unwrap();
        assert!(crate::resource::host_copy(t).is_some());
        t
    });
    let (blocks_before, used_before) = (blocks(), host.video_memory().unwrap()[1]);
    for _ in 0..24 {
        passes.run(heap);
        wait(40);
    }
    let made = |i: u32| made_copy(texture_at(mine[i as usize], &words(side(i))).unwrap());
    let served = (0..N).filter(|&i| slots.texture_slot_made_from(i, heap.handle(i).unwrap())).count();
    let there_now = there.map(|t| made_copy(t).is_some());
    let ways = HEAP_TEXTURES_PLACED.each_ref().map(|n| n.load(Ordering::Relaxed));
    let used_after = host.video_memory().unwrap()[1];
    eprintln!(
        "REVIEW {served} of {N} served ({ways:?} made, there), blocks {blocks_before} -> {}, the card's use {} -> {} KiB, places {:?}",
        blocks(),
        used_before >> 10,
        used_after >> 10,
        crate::pool::places::placed()
    );
    let left: Vec<_> = (0..N).filter(|&i| !slots.texture_slot_made_from(i, heap.handle(i).unwrap())).collect();
    eprintln!(
        "REVIEW left {left:?}, open {}, weighed {:?}, outcomes {:?}, passes {:?}, queue {:?}",
        crate::resource::places_open(host.video_memory()),
        crate::resource::room_terms(host.video_memory()),
        HEAP_TEXTURE_SLOTS.each_ref().map(|n| n.load(Ordering::Relaxed)),
        HEAP_TEXTURE_PASSES.each_ref().map(|n| n.load(Ordering::Relaxed)),
        HEAP_TEXTURES_QUEUE.each_ref().map(|n| n.load(Ordering::Relaxed)),
    );
    assert_eq!(blocks(), blocks_before, "a block was made");
    assert_eq!(there_now, [true; 2]);
    if on() {
        assert_eq!(served as u32, N);
        assert_eq!(ways[0], u64::from(N) - 2);
        assert!(ways[1] >= 2);
        assert!(used_after <= used_before + 4 * MIB);
        for i in 0..N {
            let copy = made(i).unwrap();
            assert!(crate::pool::is_pooled(&copy.texture));
            let got = texels(&copy.texture, copy.state.load(Ordering::Relaxed), side(i));
            let wrong: Vec<_> = got.iter().enumerate().filter(|&(_, &b)| b != 1 + i as u8).map(|(at, &b)| (at, b)).collect();
            let ends = wrong.first().zip(wrong.last());
            assert!(wrong.is_empty(), "texture {i} ({} texels wide): {} wrong bytes of {}, from and to {ends:?}", side(i), wrong.len(), got.len());
        }
    } else {
        assert_eq!((served, ways), (0, [0, 0]));
        assert_eq!(crate::pool::places::placed(), [0, 0, 0]);
        assert!((2..N).all(|i| made(i).is_none()));
    }
    assert_eq!(host.log_messages(), None, "the debug layer found an error");
    drop(kept);
}

#[test]
fn slots_are_served_from_places_and_only_when_asked() {
    if crate::host::host().is_none() {
        return;
    }
    child("served_child", &[("VICTORY_TEXTURE_PLACES", "0")]);
    child("served_child", &[("VICTORY_TEXTURE_PLACES", "1")]);
    // Shown at once instead of after their upload.
    child("served_child", &[("VICTORY_TEXTURE_PLACES", "1"), ("VICTORY_SHOW_AFTER", "0")]);
    // With the allowance for first uploads, as the game runs: what has a place takes none of it.
    child("served_child", &[("VICTORY_TEXTURE_PLACES", "1"), ("VICTORY_TEXTURE_FIRST_UPLOAD_MB", "128")]);
}

/// `VICTORY_REVIEW_SLOTS` slots of a texture no place holds, and in the
/// middle of them (by age, served last) some that fit, while pieces come free
/// all the time: the ones that fit are served within the passes of 45 seconds
/// at `VICTORY_REVIEW_PAUSE` ms a frame.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn behind_child() {
    let Some(mut kept) = full(480, 256) else { return };
    let number = |name: &str| -> u32 { std::env::var(name).unwrap().parse().unwrap() };
    let (n, pause) = (number("VICTORY_REVIEW_SLOTS"), number("VICTORY_REVIEW_PAUSE"));
    const SMALL: u32 = 40;
    let heap = test_heap(n + SMALL);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    const WIDE: u32 = 320;
    // One texture in all of those slots, or one in each.
    // (Each in an allocation of its own: asking what is mapped of one costs
    // by how far its region goes on.)
    let apart = std::env::var_os("VICTORY_REVIEW_APART").is_some();
    let wide = memory(bytes(WIDE));
    let place = || if apart { memory(bytes(WIDE)) } else { wide };
    for i in 0..n / 2 {
        show(heap, i, place(), WIDE);
    }
    for i in 0..SMALL {
        show(heap, n + i, memory(bytes(128)), 128);
    }
    for i in n / 2..n {
        show(heap, i, place(), WIDE);
    }
    let served = || (n..n + SMALL).filter(|&i| slots.texture_slot_made_from(i, heap.handle(i).unwrap())).count() as u32;
    let began = Instant::now();
    let cost = std::env::var_os("VICTORY_REVIEW_COST").is_some();
    let most = Duration::from_secs(if on() && !cost { 45 } else { 12 });
    // And as many passes as that is on a PC with nothing else to do, however
    // long they take: which slots a pass reaches goes by passes.
    let passes_most = if on() && !cost { most.as_millis() as u32 / (pause + 5) } else { 0 };
    let (mut first, mut count, mut took, mut longest) = (None, 0u32, Duration::ZERO, Duration::ZERO);
    let mut freed = Instant::now();
    while (began.elapsed() < most || count < passes_most) && began.elapsed() < Duration::from_secs(600) && first.is_none() {
        let one = passes.run(heap);
        count += 1;
        took += one;
        longest = longest.max(one);
        if freed.elapsed() > Duration::from_millis(400) && kept.len() > 300 {
            freed = Instant::now();
            kept.pop();
        }
        if served() == SMALL && first.is_none() && !cost {
            first = Some((count, began.elapsed()));
        }
        wait(u64::from(pause));
    }
    eprintln!(
        "REVIEW {n} slots no place holds, {pause} ms a frame: {} of {SMALL} served, all after {first:?}; {count} passes of {:.2} ms, the \
         longest {:.2}; {} looked for a place and found none",
        served(),
        took.as_secs_f64() * 1e3 / f64::from(count),
        longest.as_secs_f64() * 1e3,
        crate::pool::places::placed()[2],
    );
    let taken = HEAP_TEXTURE_SLOTS[0].load(Ordering::Relaxed);
    eprintln!("REVIEW {taken} slots taken, {:.1} us each", took.as_secs_f64() * 1e6 / taken as f64);
    if on() && !cost {
        // (More than a few passes' slots: a part of those that fit, each time
        // the queue was gone through. They are reached at all.)
        assert!(served() == SMALL || n > 2048 && served() > 0, "slots that fit are never looked at");
    }
}

/// A slot that lost what it shows after its upload, with nothing to tell of
/// it, is shown again by a later look at its memory.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn lost_child() {
    if std::env::var_os(CHILD).is_none() || crate::host::host().is_none() {
        return;
    }
    let heap = test_heap(64);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    let at = memory(bytes(256));
    // SAFETY: memory of our own.
    unsafe { std::ptr::write_bytes(at as *mut u8, 7, bytes(256)) };
    show(heap, 3, at, 256);
    let shown = || slots.texture_slot_made_from(3, heap.handle(3).unwrap());
    let within = |seconds: u64| {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(seconds) && !shown() {
            passes.run(heap);
            wait(40);
        }
        shown()
    };
    assert!(within(10), "never served");
    // (Not in the second in which its texture counts as made just now.)
    wait(1200);
    slots.test_lose(3);
    assert!(!shown());
    assert!(within(12), "never shown again");
    let copy = made_copy(texture_at(at, &words(256)).unwrap()).unwrap();
    let got = texels(&copy.texture, copy.state.load(Ordering::Relaxed), 256);
    assert!(got.iter().all(|&b| b == 7));
    assert_eq!(crate::host::host().unwrap().log_messages(), None, "the debug layer found an error");
}

#[test]
fn a_slot_that_lost_its_texture_is_shown_again() {
    if crate::host::host().is_none() {
        return;
    }
    child("lost_child", &[]);
    child("lost_child", &[("VICTORY_SHOW_AFTER", "1")]);
}

/// Frames of passes (40 ms each) until `done`, for `seconds` at most.
fn passes_until(passes: &Passes, heap: &Heap, seconds: u64, done: impl Fn() -> bool) -> bool {
    paced_until(passes, heap, (seconds, 40), done)
}

/// Frames of passes, `pause` ms apart, until `done`, for `seconds` at most.
fn paced_until(passes: &Passes, heap: &Heap, (seconds, pause): (u64, u64), done: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(seconds) && !done() {
        passes.run(heap);
        wait(pause);
    }
    done()
}

/// A slot noted as made from its record that holds nothing (its view could
/// not be made at that moment: `HostHeap::mirror` notes it so) is shown by a
/// later look too.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn empty_child() {
    if std::env::var_os(CHILD).is_none() || crate::host::host().is_none() {
        return;
    }
    let heap = test_heap(64);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    let at = memory(bytes(256));
    // SAFETY: memory of our own.
    unsafe { std::ptr::write_bytes(at as *mut u8, 7, bytes(256)) };
    show(heap, 3, at, 256);
    let shown = || slots.texture_slot_made_from(3, heap.handle(3).unwrap());
    assert!(passes_until(&passes, heap, 10, shown), "never served");
    wait(1200);
    slots.test_refused(3, heap.handle(3).unwrap());
    assert!(!shown());
    assert!(passes_until(&passes, heap, 12, shown), "never shown again");
    assert_eq!(crate::host::host().unwrap().log_messages(), None, "the debug layer found an error");
}

#[test]
fn a_slot_made_of_nothing_is_shown_again() {
    if crate::host::host().is_none() {
        return;
    }
    child("empty_child", &[]);
    child("empty_child", &[("VICTORY_SHOW_AFTER", "1")]);
}

/// A view the host refuses for good is not uploaded for over and over.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn refused_child() {
    if std::env::var_os(CHILD).is_none() || crate::host::host().is_none() {
        return;
    }
    let heap = test_heap(64);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    let at = memory(bytes(256));
    // A view of another format family than the texture's.
    let mut d = [0u32; 16];
    (d[0], d[1], d[2], d[5], d[10], d[11]) = (98, 4, 5768, 1, at as u32, (at >> 32) as u32);
    create_placed_srv(std::ptr::null(), &words(256), &d, heap.handle(3).unwrap());
    // The first second, in which the texture counts as made just now.
    passes_until(&passes, heap, 2, || false);
    let before = HEAP_TEXTURES.load(Ordering::Relaxed);
    let taken = HEAP_TEXTURE_SLOTS[0].load(Ordering::Relaxed);
    passes_until(&passes, heap, 8, || false);
    let uploads = HEAP_TEXTURES.load(Ordering::Relaxed) - before;
    let taken = HEAP_TEXTURE_SLOTS[0].load(Ordering::Relaxed) - taken;
    eprintln!("REVIEW a refused view: {uploads} uploads, taken {taken} times in eight seconds");
    assert!(!slots.texture_slot_made_from(3, heap.handle(3).unwrap()));
    assert!(uploads <= 5 && taken <= 10, "{uploads} uploads, taken {taken} times");
}

#[test]
fn a_view_the_host_refuses_is_not_uploaded_for_ever() {
    if crate::host::host().is_none() {
        return;
    }
    let mut failed = Vec::new();
    for env in [
        &[][..],
        &[("VICTORY_SHOW_AFTER", "1")],
        &[("VICTORY_TEXTURE_SAME", "0")],
        &[("VICTORY_SHOW_AFTER", "1"), ("VICTORY_TEXTURE_SAME", "0")],
        &[("VICTORY_SHOW_AFTER", "1"), ("VICTORY_SHOW_NEW_LATER", "1"), ("VICTORY_UPLOAD_AHEAD", "1")],
    ] {
        if let Err(e) = std::panic::catch_unwind(|| child("refused_child", env)) {
            failed.push(format!("{env:?}: {:?}", e.downcast_ref::<String>().map(|s| s.lines().find(|l| l.contains("uploads,")).unwrap_or("").to_owned())));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// Slots rewritten at random (by a thread beside the passes), and lists that
/// are never sent (`VICTORY_REVIEW_UNSENT`): once that stops, every slot shows
/// its own texture, with its bytes, within ten seconds, and the passes upload
/// nothing any more. Slots that lose what they show at any moment
/// (`VICTORY_REVIEW_LOSE`): within the longest wait between two looks. (As
/// many frames a second as in the storm: the looks are counted in frames.)
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn live_child() {
    if std::env::var_os(CHILD).is_none() || crate::host::host().is_none() {
        return;
    }
    const SLOTS: u32 = 96;
    const TEXTURES: usize = 160;
    let heap = test_heap(SLOTS + 8);
    let slots = heap.host().unwrap();
    let passes = Passes::new();
    let side = |t: usize| if t.is_multiple_of(7) { 128 } else { 64 };
    let at: Vec<u64> = (0..TEXTURES)
        .map(|t| {
            let at = memory(bytes(side(t)));
            // SAFETY: memory of our own.
            unsafe { std::ptr::write_bytes(at as *mut u8, 1 + t as u8, bytes(side(t))) };
            at
        })
        .collect();
    let [unsent, lose] = ["VICTORY_REVIEW_UNSENT", "VICTORY_REVIEW_LOSE"].map(|v| std::env::var_os(v).is_some());
    let stop = std::sync::atomic::AtomicBool::new(false);
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut random = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let shows: Vec<AtomicU32> = (0..SLOTS).map(|_| AtomicU32::new(0)).collect();
    let handles: Vec<u64> = (0..SLOTS).map(|s| heap.handle(s).unwrap()).collect();
    let write = |slot: u32, t: usize| {
        show_at(handles[slot as usize], at[t], side(t));
        shows[slot as usize].store(t as u32, Ordering::Relaxed);
    };
    (0..SLOTS).for_each(|s| write(s, random(TEXTURES)));
    let began = Instant::now();
    std::thread::scope(|scope| {
        // Two slots rewritten all the time, the others now and then.
        scope.spawn(|| {
            let mut n = 0x9e37_79b9u64;
            while !stop.load(Ordering::Relaxed) {
                n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                let t = (n >> 33) as usize % TEXTURES;
                write((n >> 50) as u32 % 2, t);
                if n >> 40 & 7 == 0 {
                    write((n >> 20) as u32 % SLOTS, t);
                }
                std::thread::sleep(Duration::from_millis(3));
            }
        });
        while began.elapsed() < Duration::from_secs(12) {
            crate::frame::test_advance();
            State::default().heap_textures(&passes.0, heap, slots, None);
            passes.0.close();
            // One list in four is never sent.
            if !unsent || random(4) > 0 {
                crate::host::host().unwrap().execute_sync_internal(&passes.0);
            }
            passes.0.reset();
            if lose {
                slots.test_lose(random(SLOTS as usize) as u32);
            }
            wait(10);
        }
        stop.store(true, Ordering::Relaxed);
    });
    let left = || (0..SLOTS).filter(|&i| !slots.texture_slot_made_from(i, heap.handle(i).unwrap())).collect::<Vec<_>>();
    eprintln!("REVIEW at the end of the storm {} slots do not show their texture, {} uploads", left().len(), HEAP_TEXTURES.load(Ordering::Relaxed));
    let ended = Instant::now();
    let most = if lose { 40 } else { 10 };
    let all = paced_until(&passes, heap, (most, 10), || left().is_empty());
    eprintln!("REVIEW all shown after {:?}, left {:?}", ended.elapsed(), left());
    eprintln!(
        "REVIEW outcomes {:?}, nothing {:?}",
        HEAP_TEXTURE_SLOTS.each_ref().map(|n| n.load(Ordering::Relaxed)),
        HEAP_TEXTURE_NOTHING.each_ref().map(|n| n.load(Ordering::Relaxed))
    );
    for &s in &left() {
        eprintln!(
            "REVIEW slot {s}: queued {}, look {:?} at frame {}, tried {:?}",
            slots.texture_slot_queued(s),
            slots.texture_slot_checked(s),
            crate::frame::current(),
            slots.test_tried(s)
        );
    }
    // (One that loses what it shows once it has left the queue is nobody's: only a look finds it.)
    let for_good = || left().into_iter().filter(|&s| !lose || slots.texture_slot_queued(s)).count();
    assert!(all || for_good() == 0, "slots left for good");
    for s in (0..SLOTS).filter(|s| !left().contains(s)) {
        let t = shows[s as usize].load(Ordering::Relaxed) as usize;
        let copy = made_copy(texture_at(at[t], &words(side(t))).unwrap()).expect("a copy");
        let got = texels(&copy.texture, copy.state.load(Ordering::Relaxed), side(t));
        assert!(got.iter().all(|&b| b == 1 + t as u8), "slot {s}, texture {t}: {:?}", &got[..8]);
    }
    // Nothing goes on being uploaded.
    paced_until(&passes, heap, (2, 10), || false);
    let before = HEAP_TEXTURES.load(Ordering::Relaxed);
    paced_until(&passes, heap, (4, 10), || false);
    assert_eq!(HEAP_TEXTURES.load(Ordering::Relaxed), before, "uploads that do not end");
    assert_eq!(crate::host::host().unwrap().log_messages(), None, "the debug layer found an error");
}

#[test]
fn every_slot_shows_its_texture_once_the_storm_is_over() {
    if crate::host::host().is_none() {
        return;
    }
    let play = [("VICTORY_SHOW_AFTER", "1"), ("VICTORY_SHOW_NEW_LATER", "1"), ("VICTORY_UPLOAD_AHEAD", "1")];
    let unsent = ("VICTORY_REVIEW_UNSENT", "1");
    // (Shown at once, a slot shows a texture whose list is never sent.)
    child("live_child", &[]);
    child("live_child", &[play[0], unsent]);
    for keep in ["0", "1", "2", "checked"] {
        let mut env = play.to_vec();
        env.extend([unsent, ("VICTORY_KEEP_SHOWN", keep)]);
        child("live_child", &env);
    }
}

#[test]
fn slots_that_lose_what_they_show_are_shown_again() {
    if crate::host::host().is_none() {
        return;
    }
    child("live_child", &[("VICTORY_REVIEW_LOSE", "1")]);
    child("live_child", &[("VICTORY_REVIEW_LOSE", "1"), ("VICTORY_SHOW_AFTER", "1")]);
}

/// Slots that fit nowhere do not keep those that fit from being looked at,
/// in the pass (`NO_PLACE_MOST`) or in the queue (the ones behind when all
/// are due again every second).
#[test]
fn slots_that_fit_are_served_behind_ones_that_do_not() {
    if crate::host::host().is_none() {
        return;
    }
    for (slots, pause) in [("100", "30"), ("1500", "30"), ("6000", "95")] {
        child("behind_child", &[("VICTORY_TEXTURE_PLACES", "1"), ("VICTORY_REVIEW_SLOTS", slots), ("VICTORY_REVIEW_PAUSE", pause)]);
    }
    // For the pass's cost without.
    child("behind_child", &[("VICTORY_REVIEW_SLOTS", "6000"), ("VICTORY_REVIEW_PAUSE", "95")]);
}

/// Each slot is looked at within a few turns, whatever the parts, also when
/// every second or fourth turn is another pass's; with few slots, always.
#[test]
fn every_slot_has_its_turn() {
    for parts in 1..=8u32 {
        for stride in 1..=8u32 {
            for index in (0..4096).chain(1_000_000..1_000_512) {
                assert!((0..256).any(|k| looks_in_turn(index, k * stride, parts)), "{index} of {parts}, every {stride}");
            }
        }
        // A pass's slots (1,024 at most; neighbours in the heap, or every so
        // many) in one turn: well under what a pass looks at.
        for step in [1u32, 2, 3, 7, 16, 64, 100] {
            for from in (0..720_000u32).step_by(4_999) {
                let many = (0..128 * parts).filter(|k| looks_in_turn(from + k * step, from, parts)).count();
                assert!(parts == 1 || many < 256, "{many} of {parts} parts from {from} every {step}");
            }
        }
        let n = (0..10_000).filter(|&i| looks_in_turn(i, 3, parts)).count() as u32;
        assert!(n.abs_diff(10_000 / parts) < 10_000 / parts / 8, "{n} of {parts} parts");
    }
}

/// What a pass costs with 4,000 textures of their own waiting that fit
/// nowhere, with and without places (a measurement).
#[test]
fn what_a_pass_costs() {
    if crate::host::host().is_none() {
        return;
    }
    for places in ["0", "1"] {
        child(
            "behind_child",
            &[
                ("VICTORY_TEXTURE_PLACES", places),
                ("VICTORY_REVIEW_SLOTS", "4000"),
                ("VICTORY_REVIEW_PAUSE", "30"),
                ("VICTORY_REVIEW_APART", "1"),
                ("VICTORY_REVIEW_COST", "1"),
            ],
        );
    }
}
