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
    let mut d = [0u32; 16];
    (d[0], d[1], d[2], d[5], d[10], d[11]) = (28, 4, 5768, 1, at as u32, (at >> 32) as u32);
    create_placed_srv(std::ptr::null(), &words(side), &d, heap.handle(slot).unwrap());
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
/// all the time: the ones that fit are served within 45 seconds at
/// `VICTORY_REVIEW_PAUSE` ms a frame.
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
    let (mut first, mut count, mut took, mut longest) = (None, 0u32, Duration::ZERO, Duration::ZERO);
    let mut freed = Instant::now();
    while began.elapsed() < most && first.is_none() {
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
