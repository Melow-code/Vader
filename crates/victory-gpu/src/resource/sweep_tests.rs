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
