//! Review of the dynamic slots (d1f46fe2), f8cb1f58, f3adf691 and 18cfb64b.
use super::*;

/// The title's view heap, and the highest slot of it a run has shown a shader
/// to pick by an index of its own (upstream's count; the slots above, seen up
/// to 737,843, are draws' tables: [`PORTABLE_DYNAMIC_DEFAULT`]).
const TITLE: u32 = 1_245_184;
const HIGHEST: u32 = 475_711;

fn dynamic_slots_as(count: u32, null: u32, asked: Option<u32>) -> u32 {
    dynamic_slots_for(count, null, asked).0
}

/// On a card that caps view heaps, every slot the title is known to use is
/// its own host slot. One past [`HostHeap::count`] is another draw's
/// dynamic table: a shader that picks it by index reads that draw's views,
/// with no null slot and no word in the log.
#[test]
fn title_slots_seen_in_runs_are_not_dynamic_ones() {
    let capped = PORTABLE_VIEWS - 1;
    let left = capped - dynamic_slots_as(TITLE, capped, None);
    assert!(
        left > HIGHEST,
        "{left} of the title's slots are its own; the highest seen is about {HIGHEST}"
    );
}

/// The same with the heap itself, on this card: what an index the title
/// uses finds there once draws have taken dynamic tables.
#[test]
fn a_title_index_never_lands_in_a_dynamic_table() {
    if host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    let heap = HostHeap::new(false, TITLE).expect("the title's heap");
    let null = victory_shader::emit::view_heap_limit();
    eprintln!("count {}, dynamic {}, null slot {null}", heap.count, heap.dynamic);
    let taken: Vec<u32> = std::iter::from_fn(|| heap.dynamic(1024)).collect();
    let hit = taken.iter().any(|first| (*first..*first + 1024).contains(&HIGHEST));
    assert!(!hit, "slot {HIGHEST} of the title's is a slot of a dynamic table");
}

/// The setting reaches the old size exactly, stays inside the heap whatever
/// it is, and leaves hosts that are not capped as they were.
#[test]
fn the_dynamic_setting_is_safe_at_every_value() {
    let capped = PORTABLE_VIEWS - 1;
    assert_eq!(dynamic_slots_as(TITLE, capped, Some(DYNAMIC)), DYNAMIC);
    for asked in [0, 1, DYNAMIC - 1, DYNAMIC + 1, 458_752, 600_000, 999_999, u32::MAX] {
        let n = dynamic_slots_as(TITLE, capped, Some(asked));
        assert!((DYNAMIC..=PORTABLE_DYNAMIC_CAP).contains(&n) && n < capped);
    }
    // Old formula, hosts of 2^21 and more.
    for null in [(1u32 << 21) - 1, (1 << 22) - 1] {
        for count in [4, TITLE, 2_000_000] {
            for asked in [None, Some(1), Some(DYNAMIC), Some(1 << 20)] {
                let old = null.saturating_sub(count).min(asked.unwrap_or(DYNAMIC << 2)).max(DYNAMIC);
                assert_eq!(dynamic_slots_as(count, null, asked), old);
            }
        }
    }
}

/// [`heads_meet`] against the rule said plainly, byte by byte.
#[test]
fn heads_meet_is_the_rule_byte_by_byte() {
    let head = |a: u64, end: u64| a..end.min(a + HEAD);
    let mut seed = 7u64;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    for _ in 0..200_000 {
        let (a, b) = (1 + next(9000), 1 + next(9000));
        let (la, lb) = (1 + next(6000), 1 + next(6000));
        let plain = head(a, a + la).contains(&b) || head(b, b + lb).contains(&a);
        assert_eq!(heads_meet(a, a + la, b, b + lb), plain, "{a}+{la} {b}+{lb}");
        assert_eq!(heads_meet(a, a + la, b, b + lb), heads_meet(b, b + lb, a, a + la));
    }
    assert!(heads_meet(u64::MAX - 10, u64::MAX, u64::MAX - 5, u64::MAX));
}

/// Thousands of small neighbours written over and over: none ever makes
/// another stale; the same one at its own place always replaces itself.
#[test]
fn a_page_of_small_tables_stays_whole() {
    let mut spans = Spans::default();
    let base = 0xc_0000_0000u64;
    for round in 0..3 {
        for i in 0..512u32 {
            let at = base + u64::from(i) * 0x100;
            assert!(spans.note(i, at, at + 0x100, true).is_empty(), "round {round} table {i}");
        }
    }
    // One placed over 3 of them takes exactly the ones it covers.
    let mut gone = spans.note(9999, base + 0x1000, base + 0x1300, true);
    gone.sort_unstable();
    assert_eq!(gone, vec![16, 17, 18]);
}

/// Every format the title's typed buffers may name: what passes the check
/// is what the host says it takes, and making the view leaves the device.
#[test]
fn typed_views_that_pass_are_ones_the_card_makes() {
    let Some(host) = host() else {
        eprintln!("no host GPU; skipped");
        return;
    };
    let buffer = host.shared_buffer(1 << 16).expect("a buffer").0;
    let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        ..Default::default()
    };
    // SAFETY: plain creation and views of a live buffer in our own slot.
    unsafe {
        let heap: ID3D12DescriptorHeap = host.device.CreateDescriptorHeap(&heap_desc).unwrap();
        let at = heap.GetCPUDescriptorHandleForHeapStart();
        let (mut srv, mut uav) = (0, 0);
        for f in 1..=115 {
            let format = DXGI_FORMAT(f);
            if buffer_view_ok(format, 0, 4, 0, false, 1 << 16, false) {
                srv += 1;
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV { NumElements: 4, ..Default::default() },
                    },
                };
                host.device.CreateShaderResourceView(&buffer, Some(&desc), at);
            }
            if buffer_view_ok(format, 0, 4, 0, false, 1 << 16, true) {
                uav += 1;
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV { NumElements: 4, ..Default::default() },
                    },
                };
                host.device.CreateUnorderedAccessView(&buffer, None, Some(&desc), at);
            }
            assert!(host.device.GetDeviceRemovedReason().is_ok(), "format {f}");
        }
        eprintln!("typed formats that pass: {srv} read, {uav} written");
        assert!(srv > 30 && uav > 20, "the everyday formats must pass");
    }
    for f in [2, 6, 10, 16, 24, 28, 34, 35, 41, 42, 54, 56, 57, 61] {
        assert!(buffer_view_ok(DXGI_FORMAT(f), 0, 4, 0, false, 1 << 16, false), "read {f}");
    }
    for f in [2, 10, 24, 28, 41, 42, 54, 57, 61] {
        assert!(buffer_view_ok(DXGI_FORMAT(f), 0, 4, 0, false, 1 << 16, true), "written {f}");
    }
}

/// Only the write the look was for forgets the fingerprint: a late answer
/// about an older write of the slot changes nothing.
#[test]
fn an_answer_for_an_older_write_leaves_the_fingerprint() {
    let mut q = TextureQueue::default();
    q.written(3, 1, 0, false);
    let write = |q: &TextureQueue| q.entries[q.by_slot[&3] as usize].write;
    let old = write(&q);
    q.written(3, 2, 1, false);
    let now = write(&q);
    assert_ne!(old, now);
    q.recheck(3, now, 9, (0x4000, 64), 5, 1, 2);
    let kept = q.checked(3);
    assert!(kept.is_some());
    q.later(3, old, 10, 4);
    q.partly(3, old, 10, 32);
    assert_eq!(q.checked(3), kept);
    q.partly(3, now, 10, 32);
    assert_eq!(q.checked(3), None);
}
