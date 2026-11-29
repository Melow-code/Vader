//! Review of ef9cf0c6a: the sample mask and the kind of pipeline set.
use super::*;

/// No pipeline and a compute pipeline leave the mask; a graphics pipeline,
/// the one that is set already too, ends it, and that counts as a binding.
#[test]
fn only_a_graphics_pipeline_ends_the_mask() {
    let (compute, graphics) = crate::pipeline::review_mandy::compute_and_graphics();
    let mut s = State::default();
    s.set_sample_mask(1);
    let set = s.rebinds()[1];
    s.set_pipeline(std::ptr::null());
    assert_eq!((s.pixel_mask(), s.rebinds()[1]), (Some(1), set));
    s.set_pipeline(compute);
    assert_eq!((s.pixel_mask(), s.rebinds()[1]), (Some(1), set + 1));
    s.set_pipeline(graphics);
    assert_eq!((s.pixel_mask(), s.rebinds()[1]), (None, set + 3));
    // Set again, with no mask since: the same binding.
    s.set_pipeline(graphics);
    assert_eq!(s.rebinds()[1], set + 3);
    s.set_sample_mask(1);
    s.set_pipeline(graphics);
    assert_eq!((s.pixel_mask(), s.rebinds()[1]), (None, set + 5), "the same pipeline set again");
}
