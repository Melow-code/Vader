//! Review of 35dda373's slot, 8e73f8a3 and f9fa9107.
use super::*;
use crate::object::slot;

/// Slot 142 of a newer title's list is the sample mask, written down or not,
/// and older titles' lists do not have it.
#[test]
fn the_sample_mask_is_the_newer_lists_slot_142() {
    let at = |t: [*const (); 160]| t[142] as usize;
    assert_eq!(at(list_table(true)), sample_mask_x as *const () as usize);
    assert_ne!(at(thin::table(true)), at(list_table(true)), "a list written down writes it down");
    assert_eq!(at(thin::table(false)), at(list_table(false)));
    assert_ne!(at(list_table(false)), sample_mask_x as *const () as usize);
}

/// Of two textures read back by one list, the one whose memory is reused is
/// registered again at its next write, as often as that happens, once each
/// time; the other keeps the entry it has.
#[test]
fn only_the_stale_read_back_is_made_anew() {
    use crate::resource::{create_committed, readback_test_descriptions, title_texture};
    if crate::host::host().is_none() {
        eprintln!("no host GPU; skipped");
        return;
    }
    crate::texback::TEST_KINDS.set(Some(&[(256, 256, 41)]));
    let null = std::ptr::null();
    let (heap, desc) = readback_test_descriptions();
    let iid = object::guid(0x696442be, 0xa72e, 0x4059, [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad]);
    let texture = || {
        let mut t = null;
        assert_eq!(create_committed(null, &heap, 0, &desc, 0, null.cast(), &iid, &mut t), S_OK);
        t
    };
    let (a, b) = (texture(), texture());
    let (at_a, at_b) = (title_texture(a).unwrap().1, title_texture(b).unwrap().1);
    assert_ne!(at_a, at_b);
    let (mut allocator, mut list) = (null, null);
    assert_eq!(create_allocator(null, 0, &ALLOCATOR_IIDS[0], &mut allocator), S_OK);
    assert_eq!(create_list(null, 0, 0, allocator, null, &LIST_IIDS[1], &mut list), S_OK);
    let host = host_list(list).unwrap();
    host.texture_written(a);
    host.texture_written(b);
    for _ in 0..5 {
        crate::texback::replaced(at_a);
        assert!(!host.back_wanted_fresh(a) && host.back_wanted_fresh(b));
        host.texture_written(a);
        host.texture_written(a);
        host.texture_written(b);
        assert!(host.back_wanted_fresh(a) && host.back_wanted_fresh(b));
    }
    // Reused and not written again: not read back.
    crate::texback::replaced(at_b);
    host.close();
    assert_eq!(host.texture_back_count(), 1, "a alone, once");
    crate::texback::TEST_KINDS.set(None);
    for object in [list, allocator, a, b] {
        assert_eq!(slot::<extern "system" fn(This) -> u32>(object, 0x10)(object), 0);
    }
}

/// [`named_on_both_sides`] at its edges.
#[test]
fn a_list_on_both_sides_at_the_edges() {
    assert!(!named_on_both_sides::<u8>(&[], 0) && !named_on_both_sides::<u8>(&[], 9));
    assert!(!named_on_both_sides(&[1, 1], 9));
    assert!(named_on_both_sides(&[1, 1], 1));
    assert!(named_on_both_sides(&[1, 2, 3, 4, 1], 4) && !named_on_both_sides(&[1, 2, 3, 4, 5], 4));
}
