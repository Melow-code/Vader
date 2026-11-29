//! The idle sweep looks at textures with a host copy alone (`WITH_COPY`).
use super::*;
use std::sync::atomic::Ordering::Relaxed;

/// 64x64 BC7, one level.
const SMALL: [u32; 14] = [3, 0, 0, 0, 64, 0, 64, 0x1_0001, 98, 1, 0, 0x105, 0, 0];

/// `n` placed textures in memory of our own that stays.
fn made(n: usize) -> Vec<usize> {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    let bytes = (placed_bytes(&SMALL).unwrap() as usize).next_multiple_of(64 << 10);
    // SAFETY: as above.
    let at = unsafe { VirtualAlloc(std::ptr::null(), bytes * n, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
    assert_ne!(at, 0);
    (0..n).map(|i| texture_at((at + i * bytes) as u64, &SMALL).unwrap() as usize).collect()
}

/// Every texture of the table whose `used` is not zero, and no other.
fn consistent() {
    let table = textures();
    let with = with_copy().clone();
    assert!(with.is_subset(&table), "a texture that is gone");
    for &at in table.iter() {
        // SAFETY: the table is held.
        let used = unsafe { &*(at as *const Resource) }.host.used.load(Relaxed);
        // (Other tests run beside this one: theirs may be between the two.)
        let held = unsafe { &*(at as *const Resource) }.host.made.try_lock().is_ok();
        assert!(!held || (used != 0) == with.contains(&at) || with_copy().contains(&at) == (used != 0), "{at:#x}: used {used:#x}");
    }
}

#[test]
fn the_sweep_looks_at_textures_with_a_copy() {
    if crate::host::host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    crate::frame::test_advance();
    let all = made(64);
    let ours = |set: &std::collections::BTreeSet<usize>| all.iter().filter(|at| set.contains(at)).count();
    assert_eq!(ours(&swept(&textures())), 0, "none has a copy yet");
    for &at in &all[..8] {
        assert!(host_copy(at as This).is_some());
    }
    let table = textures();
    let set = swept(&table);
    assert_eq!((ours(&table), ours(&set)), (64, 8));
    assert!(all[..8].iter().all(|at| set.contains(at)));
    drop(table);
    consistent();
    // A copy let go of, and made again.
    crate::frame::test_advance();
    for _ in 0..8 {
        crate::frame::test_advance();
    }
    std::thread::sleep(std::time::Duration::from_millis(1300));
    ask_flush(FLUSH_HARD);
    let_go_idle();
    assert_eq!(ours(&swept(&textures())), 0, "the flush took them");
    consistent();
    assert!(host_copy(all[3] as This).is_some());
    assert_eq!(ours(&swept(&textures())), 1);
    consistent();
}

/// What a look reads, with 100,000 textures of which 8,000 have a copy
/// (in memory from many places, as a session leaves them).
#[test]
#[ignore = "a measurement"]
fn how_long_a_look_takes() {
    crate::frame::test_advance();
    let all = made(100_000);
    for at in all.iter().step_by(12) {
        let r = resource(*at as This);
        let _held = r.host.made.lock().unwrap();
        r.host.used.store(crate::host::moment().max(1), Relaxed);
        with_copy().insert(*at);
    }
    let look = |set: &std::collections::BTreeSet<usize>| {
        let mut by_age: Vec<(u64, usize)> = Vec::new();
        for &at in set {
            // SAFETY: textures of ours that stay.
            let r = unsafe { &*(at as *const Resource) };
            let used = r.host.used.load(Relaxed);
            if used != 0 && fills(&r.desc) && crate::host::long_ago(used, 0, 0) {
                by_age.push((used & 0xffff_ffff, at));
            }
        }
        by_age.sort_unstable();
        by_age.len()
    };
    let spoil = || {
        // The caches hold something else, as between two looks of a second.
        let v = vec![1u8; 96 << 20];
        std::hint::black_box(v.iter().step_by(64).map(|&b| u64::from(b)).sum::<u64>());
    };
    let table = textures();
    for (what, whole) in [("the whole table", true), ("those with a copy", false), ("the whole table", true), ("those with a copy", false)] {
        spoil();
        let began = std::time::Instant::now();
        let found = if whole { look(&table) } else { look(&with_copy().clone()) };
        println!("{what}: {} looked at, {found} found, {:.2} ms", if whole { table.len() } else { with_copy().len() }, began.elapsed().as_secs_f64() * 1e3);
    }
}

/// Review: a copy asked for through a descriptor's view (its texture's plain
/// address) while the title lets its last reference go: `hosted` may run
/// behind the table's removal (`Drop for Resource` takes the views out last).
/// The address must not stay for the sweep to look at when the texture is gone.
#[test]
fn a_texture_that_is_gone_is_not_looked_at() {
    if crate::host::host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    crate::frame::test_advance();
    // (An address no texture has: one of a texture that was freed.)
    let gone = Box::into_raw(Box::new([0u64; 512])) as usize;
    with_copy().insert(gone);
    let table = textures();
    let set = swept(&table);
    let there = set.contains(&gone);
    with_copy().remove(&gone);
    drop(table);
    // SAFETY: made above.
    drop(unsafe { Box::from_raw(gone as *mut [u64; 512]) });
    assert!(!there, "the sweep would read memory that was freed");
}

/// Review: uses on several threads, sweeps and releases at once: the index
/// is what the textures' stamps say when all is done.
#[test]
fn uses_sweeps_and_releases_at_once_keep_the_index() {
    if crate::host::host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    crate::frame::test_advance();
    let all = made(96);
    let stop = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        for t in 0..3usize {
            let (all, stop) = (&all, &stop);
            s.spawn(move || {
                let mut k = t * 31;
                while !stop.load(Relaxed) {
                    k = k.wrapping_mul(1103515245).wrapping_add(12345);
                    let _ = host_copy(all[(k >> 8) % all.len()] as This);
                    std::thread::yield_now();
                }
            });
        }
        s.spawn(|| {
            // Textures made and released meanwhile.
            for _ in 0..200 {
                let mut image = std::ptr::null();
                let desc = ResourceDesc { width: 4, height: 4, ..resource(all[0] as This).desc };
                let null = std::ptr::null();
                if create_committed(null, &REVIEW_HEAP, 0, &desc, 0, null.cast(), &RESOURCE_IIDS[0], &mut image) == S_OK {
                    let _ = host_copy(image);
                    crate::object::release_boxed::<Resource>(image);
                }
            }
        });
        for _ in 0..4 {
            for _ in 0..6 {
                crate::frame::test_advance();
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            ask_flush(FLUSH_HARD);
            let_go_idle();
        }
        stop.store(true, Relaxed);
    });
    consistent();
    let table = textures();
    for &at in &all {
        assert!(table.contains(&at));
        // SAFETY: the table is held, and nothing uses ours any more.
        let r = unsafe { &*(at as *const Resource) };
        let copy = r.host.made.lock().unwrap().is_some();
        assert!(!copy || with_copy().contains(&at), "a copy the sweep does not know");
    }
}

/// A default heap's properties.
const REVIEW_HEAP: HeapProperties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };
