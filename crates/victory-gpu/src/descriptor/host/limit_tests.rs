//! Where the dynamic slots lie on a host that caps its view heaps, and that no
//! index a title's shader computes reaches them.
use super::*;

/// The title's view heap.
const TITLE: u32 = 1_245_184;

#[test]
fn the_title_limit_lies_right_ahead_of_the_dynamic_slots() {
    let null = PORTABLE_VIEWS - 1;
    for dynamic in [DYNAMIC, 300_000, 458_752, null / 2] {
        let limit = title_limit(null, dynamic);
        // Title slots, a null slot, the dynamic ones, the last null slot.
        assert_eq!(limit + 1 + dynamic, null);
    }
    assert_eq!(title_limit(null, DYNAMIC), 737_854);
    // Not capped: no second limit, as before.
    assert_eq!(title_limit((1 << 21) - 1, DYNAMIC), 0);
    assert_eq!(title_limit(0, DYNAMIC), 0);
    // A small heap's spare room is not given to its dynamic slots: the limit
    // is one, that of a heap as large as the title's.
    assert_eq!(dynamic_slots_for(4, null, None).0, PORTABLE_DYNAMIC_CAP);
    assert_eq!(title_limit_of(null, None), 737_854);
    assert_eq!(title_limit_of(null, Some(PORTABLE_DYNAMIC_CAP)), null - PORTABLE_DYNAMIC_CAP - 1);
    assert_eq!(title_limit_of(0, None), 0);
    // Nonsense stays inside.
    assert_eq!(title_limit(5, 100), 0);
}

/// Of heaps of any size on this card: every slot an index past the title's
/// slots is turned to is null, and no dynamic table ever takes it.
#[test]
fn dynamic_tables_lie_past_every_index_a_title_shader_reaches() {
    if host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    for count in [4, 1 << 16, TITLE] {
        let heap = HostHeap::new(false, count).expect("a heap");
        let (null, limit) = (victory_shader::emit::view_heap_limit(), victory_shader::emit::title_view_limit());
        eprintln!("title {count}: {} slots, limit {limit}, dynamic {}+{}, null {null}", heap.count, heap.first_dynamic, heap.dynamic);
        assert_eq!(limit, title_limit(null, heap.dynamic));
        assert!(limit != 0 || null >= PORTABLE_VIEWS, "a capped heap has a limit of its own");
        let taken: Vec<u32> = std::iter::from_fn(|| heap.dynamic(1024)).collect();
        assert_eq!(taken.len() as u32, heap.dynamic / 1024);
        for &first in &taken {
            assert!(first >= heap.first_dynamic && first + 1024 <= heap.first_dynamic + heap.dynamic);
            if limit != 0 {
                assert!(first > limit && first + 1024 <= null, "{first}");
            }
        }
        if limit != 0 {
            assert!(heap.count <= limit);
            // What shaders read past the title's: min(index, limit).
            for index in [limit, limit + 1, 800_000, 999_999, TITLE - 1, u32::MAX] {
                let read = index.min(limit);
                assert!(!taken.iter().any(|first| (*first..*first + 1024).contains(&read)), "index {index}");
                assert!(read >= heap.count, "index {index} reads title slot {read}");
            }
        }
        // All given back, and the same ones to be had again.
        for &first in &taken {
            heap.release(heap.id(), first, 1024);
        }
        assert_eq!(std::iter::from_fn(|| heap.dynamic(1024)).count(), taken.len());
    }
}

/// What is kept of a slot is kept of that slot alone, title's or dynamic.
#[test]
fn title_and_dynamic_slots_are_kept_apart() {
    let Some(card) = host() else {
        eprintln!("no host GPU; skipped");
        return;
    };
    let heap = HostHeap::new(false, 100).expect("a heap");
    let places: std::collections::HashSet<usize> =
        (0..heap.count).chain(heap.first_dynamic..heap.first_dynamic + heap.dynamic).map(|i| heap.place(i)).collect();
    assert_eq!(places.len() as u32, heap.count + heap.dynamic);
    assert_eq!(places.iter().max().map(|m| m + 1), Some(heap.kept.len()));
    let buffer = card.shared_buffer(1 << 16).expect("a buffer").0;
    let slot = heap.dynamic(1).expect("a slot");
    heap.keep(slot, Some(buffer.clone()));
    assert!(heap.kept_in(slot).is_some());
    for index in 0..heap.count {
        assert!(heap.kept_in(index).is_none(), "title slot {index}");
    }
    use windows::core::Interface;
    let raws = std::collections::HashSet::from([buffer.as_raw() as usize]);
    let shown: Vec<u32> = heap.slots_showing(&raws, 0, 0).into_iter().map(|s| s.index).collect();
    assert_eq!(shown, vec![slot]);
    heap.keep(slot, None);
}

/// `VICTORY_TITLE_LIMIT=0`: the heaps and what shaders are told are as they
/// were, the dynamic slots right behind the title's.
#[test]
fn without_the_limit_the_dynamic_slots_follow_the_titles() {
    const CHILD: &str = "VICTORY_TEST_TITLE_LIMIT_CHILD";
    if std::env::var_os(CHILD).is_some() {
        for count in [4, TITLE] {
            if let Some(heap) = HostHeap::new(false, count) {
                let null = victory_shader::emit::view_heap_limit();
                assert_eq!(victory_shader::emit::title_view_limit(), 0);
                assert_eq!(heap.dynamic, dynamic_slots_for(count, null, None).0);
                assert_eq!(heap.count, count.min(null - heap.dynamic));
                assert_eq!(heap.dynamic(1), Some(heap.count));
            }
        }
        println!("as before");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["without_the_limit_the_dynamic_slots_follow_the_titles", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .env("VICTORY_TITLE_LIMIT", "0")
        .env_remove("VICTORY_DYNAMIC_SLOTS")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("as before"), "{text}{}", String::from_utf8_lossy(&out.stderr));
}
