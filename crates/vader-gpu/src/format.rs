//! Texture formats, by DXGI number.
//!
//! Forced by the title: its textures lie in console memory in the
//! console's tiled layouts, block-compressed for most of the interface
//! art, and it views one texture in several formats of a family (its
//! display planes are made sRGB and drawn as UNORM: `a view in another
//! format than its typed host texture`, texture 29, view 28, in
//! `t011-a.log`). The console does not mind; the host does, unless the
//! texture is made in the family's typeless format. So a host texture is
//! always typeless where its family has such a format, and every view of
//! it names its own.
//!
//! The families are DXGI's own (public). Which formats a texture can be
//! filled in is the layout library's answer
//! (`victory_formats::texture::format`).

/// The typeless format of each family, with the formats of it: first and
/// last DXGI number.
const FAMILIES: [(u32, u32, u32); 21] = [
    (1, 1, 4),
    (5, 5, 8),
    (9, 9, 14),
    (15, 15, 18),
    (19, 19, 22),
    (23, 23, 25),
    (27, 27, 32),
    (33, 33, 38),
    (39, 39, 43),
    (44, 44, 47),
    (48, 48, 52),
    (53, 53, 59),
    (60, 60, 64),
    (70, 70, 72),
    (73, 73, 75),
    (76, 76, 78),
    (79, 79, 81),
    (82, 82, 84),
    (90, 90, 91),
    (94, 94, 96),
    (97, 97, 99),
];

/// The format a host texture of `dxgi` is made in: its family's typeless
/// one, or itself when it has none.
pub fn made_in(dxgi: u32) -> u32 {
    // The two B8G8R8 families' typed UNORM formats are numbered apart.
    match dxgi {
        87 => return 90,
        88 | 93 => return 92,
        _ => {}
    }
    FAMILIES.iter().find(|&&(_, first, last)| (first..=last).contains(&dxgi)).map_or(dxgi, |f| f.0)
}

/// Whether a format says what its bits mean (a view must).
pub fn is_typeless(dxgi: u32) -> bool {
    dxgi == 92 || FAMILIES.iter().any(|f| f.0 == dxgi)
}

/// Whether a host texture made for `texture` can be viewed as `view`.
pub fn views(texture: u32, view: u32) -> bool {
    !is_typeless(view) && made_in(texture) == made_in(view)
}

/// Whether the format is one of depth.
pub fn is_depth(dxgi: u32) -> bool {
    matches!(dxgi, 20 | 40 | 45 | 55)
}

/// A format's elements, as memory holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// Bytes per element (a texel, or a 4x4 block).
    pub bytes: u32,
    /// Texels per element side: 4 for block compression.
    pub block: u32,
}

/// The format, if the layout library knows it and it has one plane.
pub fn elements(dxgi: u32) -> Option<Format> {
    let known = victory_formats::texture::format(dxgi)?;
    (!known.stencil).then_some(Format { bytes: known.bytes, block: known.block })
}

/// Bytes of one element of a buffer view in this format.
pub fn buffer_element(dxgi: u32) -> Option<u32> {
    match dxgi {
        // The 96-bit formats: buffers have them, textures do not.
        5..=8 => Some(12),
        _ => elements(dxgi).filter(|f| f.block == 1).map(|f| f.bytes),
    }
}

/// How many levels a texture of these sizes has (`mips` 0: all of them).
pub fn levels(mips: u16, width: u64, height: u32, depth: u32) -> u32 {
    match mips {
        0 => 64 - width.max(u64::from(height)).max(u64::from(depth)).max(1).leading_zeros(),
        n => u32::from(n),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_display_plane_made_srgb_can_be_drawn_as_unorm() {
        assert_eq!(made_in(29), 27);
        assert!(views(29, 28) && views(28, 29) && views(27, 28));
        assert!(!views(29, 27), "a view must say what the bits are");
        assert!(!views(29, 24));
        assert_eq!((made_in(87), made_in(91), made_in(93)), (90, 90, 92));
        assert!(views(87, 91));
    }

    #[test]
    fn formats_without_a_family_are_made_as_they_are() {
        for format in [26, 67, 65, 85, 86] {
            assert_eq!(made_in(format), format);
            assert!(views(format, format), "{format}");
        }
    }

    #[test]
    fn every_family_member_is_of_one_size() {
        for (typeless, first, last) in FAMILIES {
            let of = |f| victory_formats::texture::format(f).map(|f| (f.bytes, f.block));
            for member in first..=last {
                assert_eq!(of(member), of(typeless), "{member}");
                assert_eq!(made_in(member), typeless);
            }
        }
    }

    #[test]
    fn elements_of_textures_and_buffers() {
        assert_eq!(elements(98), Some(Format { bytes: 16, block: 4 }));
        assert_eq!(elements(61), Some(Format { bytes: 1, block: 1 }));
        assert_eq!(elements(20), None, "depth with stencil is not a texture the CPU fills");
        assert_eq!(buffer_element(6), Some(12));
        assert_eq!(buffer_element(98), None);
        assert_eq!(buffer_element(28), Some(4));
        assert_eq!(levels(0, 256, 64, 1), 9);
        assert_eq!(levels(3, 256, 64, 1), 3);
    }
}
