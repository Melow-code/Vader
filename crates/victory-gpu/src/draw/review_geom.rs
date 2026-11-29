//! Review of 35dda373: the state behind `OMSetSampleMaskX`.
use super::*;

/// Sample 0 of each pixel of the quad decides; a full mask, or one that
/// leaves only other samples out, is no mask; what a list resets is gone.
#[test]
fn the_mask_is_sample_zero_of_each_pixel() {
    let mut s = State::default();
    assert_eq!(s.pixel_mask(), None);
    for pixels in 0..16u32 {
        let spread = |one: u64| (0..4).map(|i| if pixels >> i & 1 == 1 { one << (16 * i) } else { 0 }).sum::<u64>();
        for mask in [spread(0xffff), spread(1), spread(0x8001)] {
            s.set_sample_mask(mask);
            assert_eq!(s.pixel_mask(), (pixels != 0xf).then_some(pixels), "{mask:#x}");
        }
    }
    s.set_sample_mask(0xfffe_fffe_fffe_fffe);
    assert_eq!(s.pixel_mask(), Some(0));
    s.set_sample_mask(0x0001_0001_0001_0001);
    assert_eq!(s.pixel_mask(), None);
    s.set_sample_mask(0);
    s.reset(std::ptr::null());
    assert_eq!(s.pixel_mask(), None);
}

/// Another mask is another binding (no indirect execution joins one under
/// the mask before), and the same mask again is not.
#[test]
fn another_mask_is_another_binding() {
    let mut s = State::default();
    let start = s.rebinds();
    s.set_sample_mask(u64::MAX);
    assert_eq!(s.rebinds(), start);
    s.set_sample_mask(1);
    let one = s.rebinds();
    assert_ne!(one, start);
    s.set_sample_mask(1);
    assert_eq!(s.rebinds(), one);
    s.set_sample_mask(3);
    assert_ne!(s.rebinds(), one);
}

/// A graphics pipeline set ends the mask, which is another binding; without
/// a mask it is none. The mask set again behind it holds again.
#[test]
fn a_graphics_pipeline_set_ends_the_mask() {
    let mut s = State::default();
    s.graphics_pipeline_set();
    assert_eq!((s.pixel_mask(), s.rebinds()), (None, [0, 0]), "no mask, nothing changed");
    s.set_sample_mask(1);
    assert!(s.pixel_mask().is_some());
    s.graphics_pipeline_set();
    assert_eq!((s.pixel_mask(), s.rebinds()), (None, [0, 2]));
    s.set_sample_mask(1);
    assert_eq!(s.pixel_mask(), Some(1));
}

/// 256495af: what is sent is within D3D12's limits, never more than asked in
/// any dimension, and what was sent before (x alone) is sent the same.
#[test]
fn a_direct_mesh_grid_is_legal_or_not_sent() {
    let sizes = [0u32, 1, 2, 63, 64, 65, 2047, 2048, 65_534, 65_535, 65_536, u32::MAX];
    for x in sizes {
        assert_eq!(direct_mesh_grid([x, 1, 1]), Some(([x.min(65_535), 1, 1], x.min(65_535))));
        for y in sizes {
            for z in sizes {
                let total = |d: [u32; 3]| d.into_iter().map(u128::from).product::<u128>();
                // (The first alone, as the console has it: that many groups.)
                let asked = if x > 0 && y == 0 && z == 0 { [x, 1, 1] } else { [x, y, z] };
                let cut = asked.map(|n| n.min(65_535));
                match direct_mesh_grid([x, y, z]) {
                    Some((d, n)) => {
                        assert_eq!(d, cut);
                        assert!(u128::from(n) == total(d) && n < 1 << 22);
                    }
                    None => assert!(total(cut) >= 1 << 22),
                }
            }
        }
    }
}

/// A list reset under a mask is a new list: the first mask set on it counts
/// as a change again, and no mask at all is none.
#[test]
fn a_reset_list_begins_without_a_mask() {
    let mut s = State::default();
    for mask in [1u64, 0x0001_0000_0000_0000, 0xfffe] {
        s.set_sample_mask(mask);
        assert!(s.pixel_mask().is_some());
        s.reset(std::ptr::null());
        assert_eq!((s.pixel_mask(), s.rebinds()), (None, [0, 0]));
        s.set_sample_mask(u64::MAX);
        assert_eq!(s.rebinds(), [0, 0], "nothing changed");
        s.set_sample_mask(mask);
        assert_eq!(s.rebinds(), [0, 1], "the title's mask again");
        s.reset(std::ptr::null());
    }
}
