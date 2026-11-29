//! Review tests of the pools: random models against a plain list of who holds
//! what, and the card itself behind a stalled queue.

use super::*;

/// xorshift: the runs are the same each time.
fn dice(seed: u64) -> impl FnMut(u64) -> u64 {
    let mut s = seed | 1;
    move |n| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) % n
    }
}

/// A day without a landing: no clock lets a piece go that a submission on the
/// card may still name.
#[test]
fn time_alone_frees_nothing_the_card_may_still_use() {
    let mut pool: Pool<u32> = Pool::new(SPARE);
    let (piece, ..) = pool.take(BLOCK / 2, 1, 0, || Some(1)).unwrap();
    pool.give_behind(piece, 0, 8);
    pool.reclaim_finished(24 * 3600 * 1000, 7, 0, true);
    assert_eq!((pool.blocks(), pool.resting.len()), (1, 1), "submission 8 has not finished");
    // Nor does the card alone: its rest is kept as well.
    pool.reclaim_finished(REST - 1, 8, 0, true);
    assert_eq!((pool.blocks(), pool.resting.len()), (1, 1), "not rested");
    pool.reclaim_finished(REST, 8, 0, true);
    assert_eq!((pool.blocks(), pool.resting.len()), (0, 0));
}

/// Random takes, returns, submissions, landings and stalls of the card, against
/// the plain rule: no byte is handed out that someone holds, or that came back
/// less than the rest ago, or behind a submission that has not finished; `again` is said
/// of every byte ever handed out of the same block; and once all landed and rested, all is free.
#[test]
fn pieces_come_back_only_behind_their_submissions() {
    // (Numbers the process's own submissions never reach: the pool's own look
    // at them, inside `cut`, frees nothing here.)
    const FAR: u64 = 1 << 40;
    struct Back {
        piece: Piece,
        at: u64,
        begun: u64,
    }
    let over = |a: &Piece, b: &Piece| a.block == b.block && a.start < b.start + b.len && b.start < a.start + a.len;
    let (mut reused, mut stalled) = (0u64, 0u64);
    for seed in 1..=40u64 {
        let mut next = dice(seed * 0x9e37_79b9);
        let mut pool: Pool<u64> = Pool::new(SPARE);
        let mut ids = 0u64;
        let (mut now, mut started, mut finished) = (0u64, FAR, FAR);
        let mut held: Vec<Piece> = Vec::new();
        let mut back: Vec<Back> = Vec::new();
        // Which block (by its number) had which bytes handed out.
        let mut used: std::collections::HashMap<u64, Vec<(u64, u64)>> = std::collections::HashMap::new();
        for _ in 0..1500 {
            match next(10) {
                0..4 => {
                    let len = (1 + next(64)) * 65536;
                    pool.reclaim_finished(now, finished, SPARE, false);
                    let (piece, id, again) = pool
                        .take(len, 65536, now, || {
                            ids += 1;
                            Some(ids)
                        })
                        .unwrap();
                    assert!(held.iter().all(|h| !over(h, &piece)), "seed {seed}: {piece:?} is held");
                    for b in &back {
                        if over(&b.piece, &piece) {
                            assert!(b.at + REST <= now, "seed {seed}: {piece:?} has not rested");
                            assert!(b.begun <= finished, "seed {seed}: {piece:?} is named by submission {}", b.begun - FAR);
                            reused += 1;
                        }
                    }
                    back.retain(|b| !(over(&b.piece, &piece) && b.piece.start >= piece.start && b.piece.start + b.piece.len <= piece.start + piece.len));
                    let of = used.entry(id).or_default();
                    let was = of.iter().any(|&(a, e)| a < piece.start + piece.len && piece.start < e);
                    assert!(again || !was, "seed {seed}: {piece:?} was used before and is not zeroed");
                    of.push((piece.start, piece.start + piece.len));
                    held.push(piece);
                }
                4..7 => {
                    if !held.is_empty() {
                        let i = next(held.len() as u64) as usize;
                        let piece = held.swap_remove(i);
                        pool.give_behind(piece, now, started);
                        back.push(Back { piece, at: now, begun: started });
                    }
                }
                7 => started += 1 + next(3),
                8 => finished = (finished + next(8)).min(started),
                // Time passes, now and then much of it with the card standing.
                _ if next(6) == 0 => {
                    stalled += 1;
                    now += 4 * REST;
                }
                _ => now += next(400),
            }
        }
        for piece in held.drain(..) {
            pool.give_behind(piece, now, started);
        }
        pool.reclaim_finished(now + REST, finished.min(started - 1), 0, true);
        assert!(!pool.resting.is_empty(), "seed {seed}: the last ones wait for the card");
        pool.reclaim_finished(now + REST, started, 0, true);
        assert_eq!((pool.blocks(), pool.resting.len()), (0, 0), "seed {seed}: something is lost");
    }
    assert!(reused > 500 && stalled > 100, "{reused} {stalled}");
}

/// Eight threads take and give at random, blocks made slowly outside the lock:
/// no two pieces held at once overlap, and what is held is what the pool counts. Prints how many
/// blocks were made for how many were needed at once.
#[test]
fn threads_that_grow_a_pool_at_once_keep_apart() {
    static POOL: Mutex<Pool<u64>> = Mutex::new(Pool::new(SPARE_KEPT));
    static MADE: AtomicU64 = AtomicU64::new(0);
    static HELD_NOW: Mutex<Vec<Piece>> = Mutex::new(Vec::new());
    let make = || {
        let id = MADE.fetch_add(1, Ordering::Relaxed) + 1;
        std::thread::sleep(std::time::Duration::from_millis(20));
        // Now and then refused, as near the budget.
        (!id.is_multiple_of(7)).then_some(id)
    };
    let barrier = std::sync::Barrier::new(8);
    // All at an empty pool at once: how far the growth overshoots.
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                barrier.wait();
                if let Some((piece, ..)) = take_from(&POOL, 65536, 65536, || Ripe::ALL, make) {
                    HELD_NOW.lock().unwrap().push(piece);
                }
            });
        }
    });
    let herd = MADE.load(Ordering::Relaxed);
    eprintln!("eight threads at an empty pool made {herd} blocks for eight pieces of 64 KiB ({} MB for one needed)", herd * 64);
    std::thread::scope(|s| {
        for t in 0..8u64 {
            s.spawn(move || {
                let mut next = dice(t * 7919 + 3);
                let mut mine: Vec<Piece> = Vec::new();
                for _ in 0..300 {
                    if next(3) != 0 || mine.is_empty() {
                        let len = (1 + next(128)) * 65536;
                        let Some((piece, ..)) = take_from(&POOL, len, 65536, || Ripe::ALL, make) else { continue };
                        let mut held = HELD_NOW.lock().unwrap();
                        let free = held
                            .iter()
                            .all(|h| h.block != piece.block || h.start + h.len <= piece.start || piece.start + piece.len <= h.start);
                        assert!(free, "{piece:?} is held by another thread");
                        held.push(piece);
                        mine.push(piece);
                    } else {
                        let piece = mine.swap_remove(next(mine.len() as u64) as usize);
                        HELD_NOW.lock().unwrap().retain(|h| *h != piece);
                        // (Rested at once: time is not what this is about.)
                        let mut pool = lock(&POOL);
                        pool.give_behind(piece, 0, 0);
                        pool.reclaim_finished(u64::MAX, u64::MAX, SPARE_KEPT, false);
                    }
                }
            });
        }
    });
    let held = HELD_NOW.lock().unwrap();
    let mut pool = lock(&POOL);
    pool.reclaim_finished(u64::MAX, u64::MAX, SPARE_KEPT, false);
    let c = pool.census();
    assert_eq!(c.blocks * BLOCK - c.free, held.iter().map(|p| p.len).sum::<u64>(), "pieces held are the bytes not free");
    assert_eq!((pool.making_ahead, pool.resting.len()), (0, 0));
}

/// The card itself, in a process of its own (`--ignored --test-threads=1`
/// with its name): a list that reads an upload buffer waits behind a fence for four
/// seconds, as behind a long frame or memory being paged in; the buffer's last
/// reference goes meanwhile (no list holds it). Three and a half seconds later, past the
/// rest, buffers of its size are asked for and written. The card then reads what was there.
#[test]
#[ignore = "wants a process of its own"]
fn a_buffer_the_stalled_card_still_reads_is_not_handed_out() {
    // SAFETY: the first thing of a process of one test.
    unsafe {
        std::env::set_var("VICTORY_RELAY", "2");
        std::env::set_var("VICTORY_RELAY_COPY", "1");
    }
    let host = crate::host::host().expect("a card");
    const LEN: u64 = 64 << 10;
    for kind in [CpuBuffer::Upload, CpuBuffer::Shared] {
        let (from, data) = cpu_buffer(&host.device, kind, LEN).expect("a buffer");
        assert!(in_block(&from));
        // SAFETY: the mapping, a live buffer.
        let at = unsafe {
            std::ptr::write_bytes(data, 0x5a, LEN as usize);
            from.GetGPUVirtualAddress()
        };
        let (out, seen) = host.shared_buffer_own(LEN).expect("a buffer");
        let list = host.new_list().expect("a list");
        // (Not kept by the list: the piece's own rule is what is tried.)
        // SAFETY: an open list, live buffers.
        unsafe { list.list.CopyBufferRegion(&out, 0, &from, 0, LEN) };
        list.close();
        // SAFETY: a fence of ours.
        let gate: ID3D12Fence = unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::host::test_stall(host, &gate, 1);
        assert_ne!(crate::host::test_send(host, &list), 0, "not in the air");
        let (begun, finished) = crate::host::submissions();
        assert!(begun > finished, "{kind:?}: the card is not standing");
        drop(from);
        std::thread::sleep(std::time::Duration::from_millis(REST + 1000));
        let mut others = Vec::new();
        let mut same = false;
        for _ in 0..8 {
            let (other, data) = cpu_buffer(&host.device, kind, LEN).expect("a buffer");
            // SAFETY: the mapping, a live buffer.
            unsafe {
                same |= other.GetGPUVirtualAddress() == at;
                std::ptr::write_bytes(data, 0xee, LEN as usize);
            }
            others.push(other);
        }
        // SAFETY: the fence the queue waits for.
        unsafe { gate.Signal(1) }.unwrap();
        crate::host::settle_for_fence();
        // SAFETY: the mapping; the copy has run.
        let read = unsafe { std::slice::from_raw_parts(seen, LEN as usize) };
        assert!(!same, "{kind:?}: the piece was handed out under the card");
        assert!(read.iter().all(|&b| b == 0x5a), "{kind:?}: the card read {:#x}", read[0]);
        drop(others);
        // Once it has run, the piece does come back.
        std::thread::sleep(std::time::Duration::from_millis(REST + 100));
        let again: Vec<_> = (0..16).filter_map(|_| cpu_buffer(&host.device, kind, LEN)).collect();
        // SAFETY: plain queries.
        assert!(again.iter().any(|(b, _)| unsafe { b.GetGPUVirtualAddress() } == at), "{kind:?}: the piece never came back");
        // SAFETY: a plain query.
        assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
    }
}
