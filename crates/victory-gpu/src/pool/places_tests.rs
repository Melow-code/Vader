//! Textures placed in what is free inside the blocks there are.
use super::places::{KEEP, Scope, WIDE, census, take_there};
use super::places::{from_asked, opens};
use super::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

thread_local! {
    /// Blocks of textures this thread made ([`super::texture`]).
    pub(super) static BLOCKS_MADE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

const KIB: u64 = 1 << 10;
const MIB: u64 = 1 << 20;

/// A pool of `blocks` blocks full but for `holes` (block, start, len).
fn holed(blocks: usize, holes: &[(usize, u64, u64)]) -> Pool<u32> {
    let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
    for i in 0..blocks {
        pool.add(i as u32, 0);
        assert!(pool.blocks[i].as_mut().unwrap().free.take(BLOCK, 1).is_some());
    }
    for &(i, start, len) in holes {
        pool.blocks[i].as_mut().unwrap().free.give(start, len);
    }
    pool
}

/// The reserve, as one wide hole, in a block of its own past `n`.
fn kept(n: usize) -> (usize, u64, u64) {
    (n, 0, BLOCK - MIB)
}

#[test]
fn the_smallest_range_that_fits_is_taken() {
    let mut pool =
        holed(3, &[(0, 0, 8 * MIB), (0, 16 * MIB, 128 * KIB), (1, 0, 256 * KIB), (1, 8 * MIB, 64 * KIB), kept(2), (0, 32 * MIB, 8 * MIB)]);
    let ripe = Ripe::ALL;
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 0, ripe), Some((1, 8 * MIB)));
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 0, ripe), Some((0, 16 * MIB)));
    assert_eq!(pool.cut_placed(200 * KIB, 64 * KIB, 0, ripe), Some((1, 0)));
    assert_eq!(pool.cut_placed(2 * MIB, 64 * KIB, 0, ripe), Some((0, 0)));
    assert_eq!(pool.blocks(), 3);
}

/// A range has to hold the piece at its alignment: 64 KiB free at a multiple
/// of 4 KiB that is none of 64 KiB is no place for a piece aligned to that.
#[test]
fn alignment_is_part_of_the_fit() {
    let mut pool = holed(3, &[(0, 4 * KIB, 64 * KIB), kept(1), (2, 0, 16 * MIB)]);
    assert_eq!(pool.cut_placed(64 * KIB, 4 * KIB, 0, Ripe::ALL), Some((0, 4 * KIB)));
    let mut pool = holed(2, &[(0, 4 * KIB, 64 * KIB), kept(1)]);
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 0, Ripe::ALL), None);
}

/// Blocks with nothing in them (made ahead), unripe blocks and resting
/// pieces are no places.
#[test]
fn empty_unripe_and_resting_memory_is_left() {
    let holes = [(0, 0, 8 * MIB), kept(1), (2, 0, 16 * MIB)];
    let ripe = Ripe { started: 9, finished: 5, ahead: 2 };
    // An empty block holds far more, and is not touched.
    let mut pool = holed(1, &[(0, 0, 8 * MIB)]);
    pool.add(7, 0);
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 0, ripe), None);
    assert!(pool.blocks[1].as_ref().unwrap().free.whole(BLOCK));
    // Unripe: made at a submission that has not finished.
    let mut pool = holed(3, &holes);
    for block in pool.blocks.iter_mut().flatten() {
        block.made = 6;
    }
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 0, ripe), None);
    // Once it has finished, they are.
    assert!(pool.cut_placed(64 * KIB, 64 * KIB, 0, Ripe { finished: 6, ..ripe }).is_some());
    // Resting: not before its time, then it is.
    let mut pool = holed(2, &[kept(0), (1, 0, 2 * MIB)]);
    pool.give(Piece { block: 1, start: 8 * MIB, len: 4 * MIB }, 10);
    assert_eq!(pool.cut_placed(64 * KIB, 64 * KIB, 10 + REST - 1, Ripe::ALL), None);
    assert!(pool.cut_placed(64 * KIB, 64 * KIB, 10 + REST, Ripe::ALL).is_some());
}

/// What found no place is not looked for again until something came free; it
/// is then, and a smaller piece is at once.
#[test]
fn what_found_no_place_is_looked_for_once_something_came_free() {
    let mut pool = holed(3, &[kept(0), (1, 0, 32 * KIB), (2, 0, 16 * MIB)]);
    assert_eq!(pool.cut_placed(64 * KIB, 4 * KIB, 0, Ripe::ALL), None);
    assert_eq!(pool.cut_placed(128 * KIB, 4 * KIB, 0, Ripe::ALL), None);
    assert_eq!(pool.no_place[0].unwrap().1, 64 * KIB);
    assert_eq!(pool.cut_placed(16 * KIB, 4 * KIB, 0, Ripe::ALL), Some((1, 0)));
    pool.give(Piece { block: 1, start: 8 * MIB, len: 64 * KIB }, 0);
    assert_eq!(pool.cut_placed(64 * KIB, 4 * KIB, REST - 1, Ripe::ALL), None);
    assert_eq!(pool.cut_placed(64 * KIB, 4 * KIB, REST, Ripe::ALL), Some((1, 8 * MIB)));
}

/// Small textures leave `KEEP` in wide ranges, large ones half of it, and a
/// wide range is not eaten by small ones once the reserve is all there is.
#[test]
fn small_textures_do_not_eat_the_wide_ranges() {
    let holes: Vec<_> = (0..24).map(|i| (i / 8, (i as u64 % 8) * 8 * MIB, 4 * MIB)).collect();
    let mut pool = holed(3, &holes);
    let wide = |pool: &Pool<u32>| -> u64 {
        pool.blocks.iter().flatten().flat_map(|b| b.free.0.values()).filter(|&&len| len >= WIDE).sum()
    };
    let mut n = 0;
    while pool.cut_placed(64 * KIB, 64 * KIB, 0, Ripe::ALL).is_some() {
        n += 1;
    }
    assert!(n > 200 && wide(&pool) >= KEEP, "{n} small ones, {} MB wide left", wide(&pool) / MIB);
    // Large ones still go in, down to half the reserve.
    let mut large = 0;
    while pool.cut_placed(4 * MIB, 64 * KIB, 0, Ripe::ALL).is_some() {
        large += 1;
    }
    assert!(large >= 4 && wide(&pool) >= KEEP / 2, "{large} large ones, {} MB wide left", wide(&pool) / MIB);
}

/// Random sizes, alignments and returns: no block is made, no two pieces
/// overlap, and the reserve stands.
#[test]
fn placing_never_makes_a_block_and_never_overlaps() {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut random = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut holes = Vec::new();
    for block in 0..12 {
        for k in 0..16 {
            holes.push((block, k * 4 * MIB, (random(40) + 1) * 64 * KIB));
        }
    }
    let mut pool = holed(12, &holes);
    let mut held: Vec<Piece> = Vec::new();
    let (mut now, mut cut) = (0, 0);
    for _ in 0..20_000 {
        now += 5;
        if random(3) > 0 {
            let align = if random(2) == 0 { 4 * KIB } else { 64 * KIB };
            let len = (random(20) + 1).pow(2) * align;
            if let Some((i, start)) = pool.cut_placed(len, align, now, Ripe::ALL) {
                let (piece, ..) = pool.taken(i, start, len, Ripe::ALL).unwrap();
                assert!(start.is_multiple_of(align) && start + len <= BLOCK);
                assert!(
                    held.iter().all(|q| q.block != i || start + len <= q.start || q.start + q.len <= start),
                    "two pieces overlap"
                );
                assert!(
                    pool.resting.iter().all(|(.., q)| q.block != i || start + len <= q.start || q.start + q.len <= start),
                    "a resting piece was cut again"
                );
                held.push(piece);
                cut += 1;
            }
        } else if !held.is_empty() {
            pool.give(held.swap_remove(random(held.len() as u64) as usize), now);
        }
        assert_eq!(pool.blocks(), 12);
    }
    assert!(cut > 2_000, "{cut}");
}

/// What keeps it off by default: a place taken is one less for a texture
/// that asks no room, which then makes a block.
#[test]
fn a_place_taken_may_cost_a_block_to_one_that_cannot_wait() {
    let holes = [(0, 0, 8 * MIB), (1, 0, 40 * MIB), (2, 0, 40 * MIB)];
    let made = |placed: bool| {
        let mut pool = holed(3, &holes);
        let mut made = 0;
        if placed {
            while pool.cut_placed(4 * MIB, 64 * KIB, 0, Ripe::ALL).is_some() {}
        }
        for _ in 0..2 {
            let _ = pool.take(32 * MIB, 64 * KIB, 0, || {
                made += 1;
                Some(9)
            });
        }
        made
    };
    assert_eq!(made(false), 0);
    assert!(made(true) > 0);
}

fn square(side: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: side,
        Height: side as u32,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    }
}

/// Textures of 4 MiB, every second one let go and rested: wide places in
/// blocks that stay.
fn holes_on_the_card(host: &crate::host::Host, n: usize) -> Vec<ID3D12Resource> {
    // SAFETY: a valid description.
    let all: Vec<_> =
        (0..n).map(|_| unsafe { texture(&host.device, &square(1024), D3D12_RESOURCE_STATE_COPY_DEST) }.expect("a texture")).collect();
    let kept = all.into_iter().step_by(2).collect();
    std::thread::sleep(std::time::Duration::from_millis(REST + 300));
    kept
}

/// On the card: in a scope a texture comes from a block there is, the
/// process' use of the card does not grow, and what fits nowhere is not made
/// (no block, no allocation of its own).
#[test]
fn on_the_card_a_scope_never_grows_the_cards_use() {
    if !crate::testmem::alone!(on_the_card_a_scope_never_grows_the_cards_use) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let _kept = holes_on_the_card(host, 96);
    let used = || host.video_memory().map(|[_, used, ..]| used);
    let (before, made_before) = (used(), BLOCKS_MADE.get());
    let scope = Scope::enter();
    let mut placed = Vec::new();
    for side in [128u64, 128, 256, 64, 512, 256, 1024, 128].into_iter().cycle().take(64) {
        // SAFETY: a valid description.
        placed.extend(unsafe { texture(&host.device, &square(side), D3D12_RESOURCE_STATE_COPY_DEST) });
    }
    // 100 MiB, and 40 MiB: no block has that.
    for side in [5120, 3328] {
        // SAFETY: a valid description.
        assert!(unsafe { texture(&host.device, &square(side), D3D12_RESOURCE_STATE_COPY_DEST) }.is_none());
    }
    drop(scope);
    assert!(placed.len() >= 48, "{} placed, the free part: {:?}", placed.len(), census());
    assert!(placed.iter().all(is_pooled));
    assert_eq!(BLOCKS_MADE.get(), made_before, "a block was made");
    let after = used();
    eprintln!("the card's use before {before:?}, after {} textures placed {after:?}", placed.len());
    if let (Some(before), Some(after)) = (before, after) {
        assert!(after <= before + (1 << 20), "the card's use grew from {before} to {after}");
    }
    // Outside of the scope everything is as before.
    // SAFETY: a valid description.
    assert!(unsafe { texture(&host.device, &square(3328), D3D12_RESOURCE_STATE_COPY_DEST) }.is_some());
    assert_eq!(host.log_messages(), None, "the debug layer found an error");
}

/// Fills `textures` (256x256 or 512x512 RGBA8, in COPY_DEST) each with a byte
/// of its own (`values`), or reads the texels of their first level back.
fn copy_all(host: &crate::host::Host, textures: &[(&ID3D12Resource, u64)], values: Option<&[u8]>, state: D3D12_RESOURCE_STATES) -> Vec<Vec<u8>> {
    let device = &host.device;
    let rows = |side: u64| side * 4;
    let bytes: u64 = textures.iter().map(|t| rows(t.1) * t.1).sum();
    let (buffer, data) = match values {
        Some(_) => host.upload_buffer_own(bytes).expect("an upload buffer"),
        None => host.shared_buffer_own(bytes).expect("a shared buffer"),
    };
    let mut at = 0u64;
    // SAFETY: plain creation and copies between live resources, waited for
    // before they go; the mapping is written and read inside the buffer.
    unsafe {
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        for (i, &(t, side)) in textures.iter().enumerate() {
            let len = rows(side) * side;
            if let Some(values) = values {
                std::ptr::write_bytes(data.add(at as usize), values[i], len as usize);
            }
            let whole = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(t.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let linear = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: at,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            Width: side as u32,
                            Height: side as u32,
                            Depth: 1,
                            RowPitch: rows(side) as u32,
                        },
                    },
                },
            };
            let (to, from) = if values.is_some() { (&whole, &linear) } else { (&linear, &whole) };
            if values.is_none() && state != D3D12_RESOURCE_STATE_COPY_SOURCE {
                list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                    Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                    Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                    Anonymous: D3D12_RESOURCE_BARRIER_0 {
                        Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                            pResource: std::mem::ManuallyDrop::new(Some(t.clone())),
                            Subresource: 0,
                            StateBefore: state,
                            StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                        }),
                    },
                }]);
            }
            list.CopyTextureRegion(to, 0, 0, 0, from, None);
            at += len;
        }
        list.Close().expect("the list closed");
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        let started = std::time::Instant::now();
        while fence.GetCompletedValue() < 1 {
            assert!(started.elapsed() < std::time::Duration::from_secs(20), "the copies never ran");
            std::thread::yield_now();
        }
        let mut out = Vec::new();
        if values.is_none() {
            let mut at = 0;
            for &(_, side) in textures {
                let len = (rows(side) * side) as usize;
                out.push(std::slice::from_raw_parts(data.add(at), len).to_vec());
                at += len;
            }
        }
        out
    }
}

/// On the card: what is filled into textures placed in holes is what is read
/// back, and the textures that were beside the holes hold what they held.
#[test]
fn on_the_card_placed_textures_hold_their_own_texels() {
    if !crate::testmem::alone!(on_the_card_placed_textures_hold_their_own_texels) {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let kept = holes_on_the_card(host, 64);
    let kept: Vec<_> = kept.iter().map(|t| (t, 1024u64)).collect();
    let marks: Vec<u8> = (0..kept.len()).map(|i| 0x80 | i as u8).collect();
    copy_all(host, &kept, Some(&marks), D3D12_RESOURCE_STATE_COPY_DEST);
    let scope = Scope::enter();
    let mut placed = Vec::new();
    for i in 0..48 {
        let side = if i % 3 == 0 { 512 } else { 256 };
        // SAFETY: a valid description.
        if let Some(t) = unsafe { texture(&host.device, &square(side), D3D12_RESOURCE_STATE_COPY_DEST) } {
            placed.push((t, side));
        }
    }
    drop(scope);
    assert!(placed.len() >= 40, "{} placed, the free part: {:?}", placed.len(), census());
    let placed: Vec<_> = placed.iter().map(|(t, side)| (t, *side)).collect();
    let values: Vec<u8> = (0..placed.len()).map(|i| 1 + i as u8).collect();
    copy_all(host, &placed, Some(&values), D3D12_RESOURCE_STATE_COPY_DEST);
    let read = copy_all(host, &placed, None, D3D12_RESOURCE_STATE_COPY_DEST);
    for (i, texels) in read.iter().enumerate() {
        assert!(texels.iter().all(|&b| b == values[i]), "placed texture {i} holds another's bytes");
    }
    let read = copy_all(host, &kept, None, D3D12_RESOURCE_STATE_COPY_DEST);
    for (i, texels) in read.iter().enumerate() {
        assert!(texels.iter().all(|&b| b == marks[i]), "the texture beside hole {i} was written over");
    }
    assert_eq!(host.log_messages(), None, "the debug layer found an error");
}

/// On the card: a title texture that found no place is not refused for good;
/// it is made in a place once there is one, and its copy is there afterwards.
#[test]
fn on_the_card_a_texture_short_of_a_place_is_made_later() {
    if !crate::testmem::alone!(on_the_card_a_texture_short_of_a_place_is_made_later) {
        return;
    }
    use crate::resource::{PlaceCopy, place_copy, texture_at};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    let Some(host) = crate::host::host() else { return };
    // 4096x4096 BC7, one level: 16 MiB.
    let desc = [3u32, 0, 0, 0, 4096, 0, 4096, 0x1_0001, 98, 1, 0, 0x105, 0, 0];
    // SAFETY: memory of our own that stays.
    let at = unsafe { VirtualAlloc(std::ptr::null(), 32 << 20, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
    let this = texture_at(at as u64, &desc).expect("a title texture");
    let scope = Scope::enter();
    // Every place of 16 MiB is taken first.
    let mut fill = Vec::new();
    // SAFETY: a valid description.
    while let Some(t) = unsafe { texture(&host.device, &square(2048), D3D12_RESOURCE_STATE_COPY_DEST) } {
        fill.push(t);
    }
    assert_eq!(place_copy(this, 0, &scope), PlaceCopy::Short);
    drop(scope);
    assert!(crate::resource::made_copy(this).is_none());
    assert!(crate::resource::host_waits(this), "refused for good");
    // Wide places come free: every second of 12 textures of 16 MiB.
    let kept: Vec<_> = {
        // SAFETY: a valid description.
        let all: Vec<_> =
            (0..12).filter_map(|_| unsafe { texture(&host.device, &square(2048), D3D12_RESOURCE_STATE_COPY_DEST) }).collect();
        all.into_iter().step_by(2).collect()
    };
    std::thread::sleep(std::time::Duration::from_millis(REST + 300));
    let made_before = BLOCKS_MADE.get();
    let scope = Scope::enter();
    assert_eq!(place_copy(this, 0, &scope), PlaceCopy::Made, "the free part: {:?}", census());
    assert_eq!(place_copy(this, 0, &scope), PlaceCopy::There);
    drop(scope);
    assert_eq!(BLOCKS_MADE.get(), made_before);
    assert!(is_pooled(&crate::resource::made_copy(this).expect("a copy").texture));
    drop((fill, kept));
}

/// Threads placing at once get pieces of their own, and no block is made.
#[test]
fn threads_place_at_once() {
    static POOL: Mutex<Pool<u32>> = Mutex::new(Pool::new(SPARE_KEPT));
    {
        let mut pool = lock(&POOL);
        *pool = holed(4, &(0..64).map(|i| (i / 16, (i as u64 % 16) * 4 * MIB, 3 * MIB)).collect::<Vec<_>>());
    }
    let pieces: Vec<Piece> = std::thread::scope(|s| {
        let threads: Vec<_> = (0..8)
            .map(|_| s.spawn(|| (0..200).filter_map(|_| take_there(&POOL, 64 * KIB, 64 * KIB, Ripe::ALL).map(|t| t.0)).collect::<Vec<_>>()))
            .collect();
        threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
    });
    assert!(pieces.len() > 1_000, "{}", pieces.len());
    let mut spans: Vec<_> = pieces.iter().map(|p| (p.block, p.start, p.start + p.len)).collect();
    spans.sort_unstable();
    assert!(spans.windows(2).all(|w| w[0].0 != w[1].0 || w[0].2 <= w[1].1), "two threads got one place");
    assert_eq!(lock(&POOL).blocks(), 4);
}

/// A MODEL, not a measurement (`--ignored --nocapture`): a pool holed at
/// random with the free bytes two logs of 2026-11-29 gave, 60 seconds of
/// textures going (110 a second, about what those logs' host copies made in
/// 5 seconds come to) and as many coming, some of them asking no room, and a
/// queue of 5,000 waiting. Sizes are the census's of [`super::stats_on`]
/// brought to the logs' mean of 78 KB. Not known, and guessed: how many
/// blocks there are, which textures go, and the share that asks no room.
#[test]
#[ignore]
fn model_of_places() {
    struct Out {
        served: u64,
        waiting: usize,
        wide_waiting: usize,
        free: u64,
        blocks: usize,
        most: usize,
        queue_blocks: u64,
        other_blocks: u64,
    }
    fn run(target_free: u64, ungated: u64, places: bool) -> Out {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut random = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let size = |random: &mut dyn FnMut(u64) -> u64| -> u64 {
            if random(100) < 84 {
                return (1 + random(8)) * 4 * KIB;
            }
            match random(100) {
                0..55 => 128 * KIB,
                55..75 => 256 * KIB,
                75..87 => 512 * KIB,
                87..95 => MIB,
                95..98 => 2 * MIB,
                _ => 4 * MIB,
            }
        };
        let align = |len: u64| if len <= 64 * KIB { 4 * KIB } else { 64 * KIB };
        let ripe = Ripe { started: 1, finished: 1, ahead: 2 };
        let mut pool: Pool<u32> = Pool::new(SPARE_KEPT);
        let mut held: Vec<Piece> = Vec::new();
        while pool.blocks() < 62 {
            let len = size(&mut random);
            held.push(pool.take_ripe(len, align(len), 0, ripe, || Some(0)).unwrap().0);
        }
        let free = |pool: &Pool<u32>, held: &[Piece]| pool.blocks() as u64 * BLOCK - held.iter().map(|p| p.len).sum::<u64>();
        while free(&pool, &held) < target_free {
            let piece = held.swap_remove(random(held.len() as u64) as usize);
            pool.give(piece, 0);
        }
        let mut now = REST + 1;
        pool.reclaim(now, SPARE, true);
        // The card's use but for these blocks, so that the queue's rule
        // stands at its line when the model begins.
        let line = pool.blocks() as u64 * BLOCK - free(&pool, &held);
        let mut waiting: std::collections::VecDeque<u64> = (0..5_000).map(|_| size(&mut random)).collect();
        let (mut served, mut queue_blocks, mut other_blocks, mut most) = (0, 0u64, 0u64, pool.blocks());
        for _ in 0..60 {
            now += 1000;
            for _ in 0..110.min(held.len()) {
                let piece = held.swap_remove(random(held.len() as u64) as usize);
                pool.give(piece, now);
            }
            for _ in 0..ungated {
                let len = size(&mut random);
                let took = pool.take_ripe(len, align(len), now, ripe, || {
                    other_blocks += 1;
                    Some(0)
                });
                held.push(took.unwrap().0);
            }
            for _ in 0..110 - ungated {
                waiting.push_back(size(&mut random));
            }
            let mut bytes: u64 = held.iter().map(|p| p.len).sum();
            let (mut none, mut newest) = (0, false);
            let mut again = Vec::new();
            for _ in 0..waiting.len() {
                newest = !newest;
                let Some(len) = (if newest { waiting.pop_back() } else { waiting.pop_front() }) else { break };
                // As `crate::resource::room`: what textures hold, against
                // the line.
                let took = if bytes < line {
                    pool.take_ripe(len, align(len), now, ripe, || {
                        queue_blocks += 1;
                        Some(0)
                    })
                    .map(|t| t.0)
                } else if places && none < 256 && bytes < line + 400 * MIB {
                    let cut = pool.cut_placed(len, align(len), now, ripe);
                    cut.and_then(|(i, at)| pool.taken(i, at, len, ripe)).map(|t| t.0)
                } else {
                    None
                };
                match took {
                    Some(piece) => {
                        bytes += piece.len;
                        held.push(piece);
                        served += 1;
                    }
                    None => {
                        none += 1;
                        again.push(len);
                        if none >= 256 {
                            break;
                        }
                    }
                }
            }
            waiting.extend(again);
            pool.reclaim(now, SPARE, true);
            most = most.max(pool.blocks());
        }
        Out {
            served,
            waiting: waiting.len(),
            wide_waiting: waiting.iter().filter(|&&len| len >= WIDE).count(),
            free: free(&pool, &held),
            blocks: pool.blocks(),
            most,
            queue_blocks,
            other_blocks,
        }
    }
    eprintln!("MODEL: 62 blocks at first, 60 s; free MB at first, a second asking no room, places:");
    for free in [220 * MIB, 760 * MIB] {
        for ungated in [5, 20, 50] {
            for places in [false, true] {
                let o = run(free, ungated, places);
                eprintln!(
                    "MODEL free {:>3} MB, {ungated:>2}/s, places {}: {:>5} served, {:>5} waiting ({:>3} of 1 MiB and more), {:>3} MB free \
                     at the end, blocks {} at the end, {} at most, made by the queue {}, by those that ask no room {}",
                    free / MIB,
                    u8::from(places),
                    o.served,
                    o.waiting,
                    o.wide_waiting,
                    o.free / MIB,
                    o.blocks,
                    o.most,
                    o.queue_blocks,
                    o.other_blocks,
                );
            }
        }
    }
}

#[test]
fn places_are_looked_for_by_the_switch_else_once_the_holes_hold_enough() {
    const MIB: u64 = 1 << 20;
    assert_eq!(from_asked(Some("0"), 192), None);
    assert_eq!(from_asked(Some("1"), 192), Some(0));
    assert_eq!(from_asked(Some("600"), 192), Some(600 * MIB));
    assert_eq!(from_asked(Some("auto"), 192), Some(192 * MIB));
    assert_eq!(from_asked(None, 384), Some(384 * MIB));
    assert_eq!(from_asked(None, 0), None);
    // The logs' holes, MB, on a card of 11 GB (384): open from 384, shut under
    // 192, so that it does not come and go around one line.
    let mut open = false;
    let seen: Vec<bool> = [15, 350, 384, 545, 200, 191, 300, 1465]
        .into_iter()
        .map(|mb| {
            open = opens(open, mb * MIB, 384 * MIB);
            open
        })
        .collect();
    assert_eq!(seen, [false, false, true, true, true, false, false, true]);
}

/// `n` BC7 textures of 256x256 with seven levels, the shape the RX 7900 XTX
/// faulted in at multiples of 4 KiB, with smaller ones between them.
fn small_bc7(host: &crate::host::Host, n: usize) -> Vec<(ID3D12Resource, u64, u16)> {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_BC7_UNORM;
    (0..n)
        .map(|i| {
            let (side, levels) = [(256, 7), (64, 5), (128, 6), (256, 1), (32, 1)][i % 5];
            let mut d = square(side);
            (d.Format, d.MipLevels) = (DXGI_FORMAT_BC7_UNORM, levels);
            // SAFETY: a valid description.
            (unsafe { texture(&host.device, &d, D3D12_RESOURCE_STATE_COPY_DEST) }.expect("a texture"), side, levels)
        })
        .collect()
}

/// On the card: small textures at multiples of 4 KiB hold their own texels in
/// every level, beside their neighbours, before and after pieces come back and
/// are used again; and they take less than at multiples of 64 KiB.
#[test]
fn on_the_card_small_textures_lie_close_and_hold_their_own_texels() {
    let Some(host) = crate::host::host() else { return };
    if !small_placement() {
        return;
    }
    const N: usize = 1500;
    let mut all = small_bc7(host, N);
    let held: u64 = all.iter().map(|(t, ..)| piece_of(t).expect("a piece").len).sum();
    let close = all.iter().filter(|(t, ..)| !piece_of(t).unwrap().start.is_multiple_of(64 * KIB)).count();
    eprintln!("{N} small textures hold {} KiB ({} at multiples of 64 KiB), {close} not at such a multiple", held >> 10, N * 64);
    assert!(held < N as u64 * 64 * KIB * 3 / 4 && close > N / 3, "{held} {close}");
    let value = |i: usize, round: u8| (1 + i % 120) as u8 | round << 7;
    for round in 0..2u8 {
        let t: Vec<_> = all.iter().enumerate().map(|(i, (t, side, levels))| (t, *side, *levels, value(i, round))).collect();
        levels_copied(host, &t, true);
        levels_copied(host, &t, false);
        if round == 0 {
            // Half of them go, and others come where they lay.
            let mut i = 0;
            all.retain(|_| {
                i += 1;
                i % 2 == 0
            });
            std::thread::sleep(std::time::Duration::from_millis(REST + 300));
            all.extend(small_bc7(host, N / 2));
        }
    }
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    assert_eq!(host.log_messages(), None, "the debug layer found an error");
}

fn piece_of(texture: &ID3D12Resource) -> Option<Piece> {
    let mut object: Option<IUnknown> = None;
    let mut size = size_of::<Option<IUnknown>>() as u32;
    // SAFETY: as in [`block_of`].
    unsafe {
        texture.GetPrivateData(&KEY, &mut size, Some((&raw mut object).cast())).ok()?;
        Some((*object?.as_raw().cast::<Reclaim>()).piece)
    }
}

/// Fills every level of each BC7 texture (side, levels) with its byte, or
/// looks that every level holds nothing else.
fn levels_copied(host: &crate::host::Host, textures: &[(&ID3D12Resource, u64, u16, u8)], fill: bool) {
    let device = &host.device;
    // SAFETY: plain creation and copies between live resources, waited for
    // before they go; the mapping is written and read inside the buffer.
    unsafe {
        let mut prints = Vec::new();
        let mut total = 0u64;
        for &(t, _, levels, _) in textures {
            let desc = t.GetDesc();
            let mut f = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); usize::from(levels)];
            let (mut rows, mut row) = (vec![0u32; f.len()], vec![0u64; f.len()]);
            let mut bytes = 0u64;
            device.GetCopyableFootprints(
                &desc,
                0,
                u32::from(levels),
                total,
                Some(f.as_mut_ptr()),
                Some(rows.as_mut_ptr()),
                Some(row.as_mut_ptr()),
                Some(&raw mut bytes),
            );
            total = (total + bytes).next_multiple_of(512);
            prints.push((f, rows, row));
        }
        let (buffer, data) = if fill { host.upload_buffer_own(total) } else { host.shared_buffer_own(total) }.expect("a buffer");
        if fill {
            for (&(.., value), (f, rows, row)) in textures.iter().zip(&prints) {
                for ((f, &rows), &row) in f.iter().zip(rows).zip(row) {
                    for r in 0..u64::from(rows) {
                        std::ptr::write_bytes(data.add((f.Offset + r * u64::from(f.Footprint.RowPitch)) as usize), value, row as usize);
                    }
                }
            }
        }
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        let move_to = |t: &ID3D12Resource, before, after| {
            list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::transmute_copy(t),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: before,
                        StateAfter: after,
                    }),
                },
            }])
        };
        for (&(t, ..), (f, ..)) in textures.iter().zip(&prints) {
            if !fill {
                move_to(t, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE);
            }
            for (level, f) in f.iter().enumerate() {
                let texture = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(t),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: level as u32 },
                };
                let linear = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *f },
                };
                let (to, from) = if fill { (&texture, &linear) } else { (&linear, &texture) };
                list.CopyTextureRegion(to, 0, 0, 0, from, None);
            }
            if !fill {
                move_to(t, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COPY_DEST);
            }
        }
        list.Close().expect("the list closed");
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        let started = std::time::Instant::now();
        while fence.GetCompletedValue() < 1 {
            assert!(started.elapsed() < std::time::Duration::from_secs(20), "the copies never ran");
            std::thread::yield_now();
        }
        if !fill {
            for (i, (&(t, .., value), (f, rows, row))) in textures.iter().zip(&prints).enumerate() {
                for (level, ((f, &rows), &row)) in f.iter().zip(rows).zip(row).enumerate() {
                    for r in 0..u64::from(rows) {
                        let held = std::slice::from_raw_parts(data.add((f.Offset + r * u64::from(f.Footprint.RowPitch)) as usize), row as usize);
                        assert!(held.iter().all(|&b| b == value), "texture {i} ({:?}) level {level} holds another's bytes", piece_of(t));
                    }
                }
            }
        }
    }
}
