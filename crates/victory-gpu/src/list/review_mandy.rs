//! Review of 7bfc94354: [`clip_to_destination`] on what the author's model
//! leaves out.
use super::*;

/// Format, width, height, depth or array size, levels, 3D.
type Of = (u32, u64, u32, u32, u32, bool);

fn clip(to: Of, sub: u32, at: [u32; 3], from: Of, from_sub: u32, given: Option<[u32; 6]>) -> Option<Option<[u32; 6]>> {
    let shape = |(format, width, height, depth_or_array, levels, volume): Of| Shape { format, width, height, depth_or_array, levels, volume };
    clip_to_destination(shape(to), sub, at, shape(from), from_sub, given)
}

/// Volumes, array slices, boxes and corners: the region handed on fits the
/// destination's own level.
#[test]
fn slices_and_volumes_are_cut_by_their_own_level() {
    // A 3D destination's depth shrinks with the level; a 3D source is cut in
    // depth too.
    assert_eq!(clip((28, 16, 8, 4, 3, true), 2, [0; 3], (28, 4, 2, 4, 1, true), 0, None), Some(Some([0, 0, 0, 4, 2, 1])));
    // The second slice's level 1 of a 2D array is level 1, not level 4.
    assert_eq!(clip((71, 16, 16, 2, 3, false), 4, [0; 3], (17, 4, 4, 1, 1, false), 0, None), Some(Some([0, 0, 0, 2, 2, 1])));
    // An array's slices are no depth.
    assert_eq!(clip((28, 8, 8, 6, 1, false), 3, [0; 3], (28, 8, 8, 6, 1, false), 2, None), Some(None));
    // A box that begins inside the source keeps its beginning.
    assert_eq!(
        clip((28, 8, 8, 1, 1, false), 0, [6, 0, 0], (28, 64, 64, 1, 1, false), 0, Some([10, 20, 0, 18, 28, 1])),
        Some(Some([10, 20, 0, 12, 28, 1]))
    );
    // A z past a 2D destination: nothing fits.
    assert_eq!(clip((28, 8, 8, 1, 1, false), 0, [0, 0, 1], (28, 8, 8, 1, 1, false), 0, None), None);
    // A destination uncompressed, the source compressed: a texel a block.
    assert_eq!(clip((17, 2, 2, 1, 1, false), 0, [0; 3], (71, 16, 16, 1, 1, false), 0, None), Some(Some([0, 0, 0, 8, 8, 1])));
    // Depth formats (whole subresources alone may be copied) are not cut.
    for depth in [19, 20, 40, 44, 45, 55] {
        let same = (depth, 64, 64, 1, 1, false);
        assert_eq!(clip(same, 0, [0; 3], same, 0, None), Some(None), "f{depth}");
    }
}
