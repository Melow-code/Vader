//! What is given back of lists that have landed and of fetch buffers.
use super::*;

#[test]
fn fetch_buffers_shrink_after_a_rest_while_memory_is_short() {
    const MIB: u64 = 1 << 20;
    // Grown at once, in steps.
    assert_eq!(fetch_size(0, 1, 0, false), Some(16 * MIB));
    assert_eq!(fetch_size(16 * MIB, 17 * MIB, 0, false), Some(32 * MIB));
    assert_eq!(fetch_size(16 * MIB, 16 * MIB, 9_000, true), None);
    // Smaller only while memory is short, and not at once.
    assert_eq!(fetch_size(256 * MIB, MIB, 9_000, false), None);
    assert_eq!(fetch_size(256 * MIB, MIB, 1_999, true), None);
    assert_eq!(fetch_size(256 * MIB, MIB, 2_000, true), Some(16 * MIB));
    assert_eq!(fetch_size(16 * MIB, 0, 2_000, true), Some(0));
    // None there is and none needed: nothing to do.
    assert_eq!(fetch_size(0, 0, 9_000, true), None);
}

/// A list that has landed holds no scratch any more, and the next one is
/// given its chunk.
#[test]
fn a_landed_list_gives_its_scratch_to_the_next() {
    let Some(list) = host().and_then(|h| h.new_list().ok()) else {
        return; // no host GPU
    };
    list.scratch_held(64).expect("scratch");
    assert_eq!(list.scratch_kept(), SCRATCH_FIRST);
    list.close();
    list.release_scratch();
    assert_eq!(list.scratch_kept(), 0);
    list.reset();
    // (What it takes from here on starts at a chunk's start.)
    list.scratch_held(64).expect("scratch");
    assert_eq!(list.scratch_kept(), SCRATCH_FIRST);
    list.close();
}

/// A chunk given back at the landing and trimmed at once is not freed before
/// the bury lag, which it waited out with its list until then.
#[test]
fn a_chunk_trimmed_right_after_the_landing_waits_out_the_lag() {
    let Some(list) = host().and_then(|h| h.new_list().ok()) else {
        return; // no host GPU
    };
    if bury_lag() == 0 || !scratch_pool() || !scratch_at_landing() {
        return;
    }
    let (buffer, ..) = list.scratch_held(64).expect("scratch");
    list.close();
    list.release_scratch();
    assert_eq!(list.scratch_kept(), 0);
    trim_spare(0);
    assert!(references(&buffer) > 1, "freed at once");
}

/// Scratch given back at the landing is bound by the memory profile too, not
/// only what is given back at a reset.
#[test]
fn scratch_given_at_the_landing_keeps_the_profiles_bound() {
    const CHILD: &str = "VICTORY_TEST_SCRATCH_BOUND_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["scratch_given_at_the_landing_keeps_the_profiles_bound", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1")
            .env("VICTORY_MEMORY_PROFILE", "16/8")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        return;
    }
    let Some(host) = host() else {
        return; // no host GPU
    };
    if !scratch_pool() || !scratch_at_landing() {
        return;
    }
    let lists: Vec<_> = (0..28).map(|_| host.new_list().unwrap()).collect();
    for list in &lists {
        list.scratch_held(SCRATCH_CHUNK - 256).expect("scratch");
        list.close();
    }
    for list in &lists {
        list.release_scratch();
    }
    let bytes = SPARE.lock().unwrap().bytes;
    assert!((32 << 20..=64 << 20).contains(&bytes), "{} MiB kept", bytes >> 20);
}
