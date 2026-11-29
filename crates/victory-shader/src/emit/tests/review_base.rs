//! Review of work/vader-base: a masked translation that panics.
use super::review_geom::{asks, white};
use super::*;

/// Inside a masked translation a panic of a nested one leaves the outer one
/// masked; after it, no later program of the thread is.
#[test]
fn a_panic_undoes_the_mask_it_set_and_no_other() {
    let plain = white().unwrap().dxil;
    let masked = with_pixel_mask(|| {
        let nested = std::panic::catch_unwind(|| with_pixel_mask(|| -> () { panic!("a shader") }));
        assert!(nested.is_err());
        white().unwrap()
    });
    assert!(asks(&masked), "the outer one is masked still");
    for _ in 0..3 {
        let caught = std::panic::catch_unwind(|| with_pixel_mask(|| -> () { panic!("a shader") }));
        assert!(caught.is_err());
        assert_eq!(white().unwrap().dxil, plain, "the thread is as it was");
    }
}
