//! Texture formats, by DXGI number, for the first screens.
//!
//! Forced by the title: its textures lie in console memory in the
//! console's tiled layouts, block-compressed for most of the interface
//! art. Whether the host can show one is a property of the format (its
//! element size, whether the host samples it as it is) and of its layout
//! (`victory-formats` detiles). A format not listed here is refused by
//! name when a texture of it is created, not drawn as something else.
//!
//! The list is what the boot screens are expected to use (8-bit colour,
//! the block-compressed families, single-channel masks, the plane's
//! format). It is a starting list, not a measured one: the census of the
//! first run on Windows corrects it.

/// What we know of a format we serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub dxgi: u32,
    /// Bytes per element (a texel, or a 4x4 block).
    pub bytes: u32,
    /// Texels per element side: 4 for block compression.
    pub block: u32,
    pub name: &'static str,
}

const SERVED: [Format; 24] = [
    f(10, 8, 1, "R16G16B16A16_FLOAT"),
    f(24, 4, 1, "R10G10B10A2_UNORM"),
    f(27, 4, 1, "R8G8B8A8_TYPELESS"),
    f(28, 4, 1, "R8G8B8A8_UNORM"),
    f(29, 4, 1, "R8G8B8A8_UNORM_SRGB"),
    f(49, 2, 1, "R8G8_UNORM"),
    f(56, 2, 1, "R16_UNORM"),
    f(61, 1, 1, "R8_UNORM"),
    f(65, 1, 1, "A8_UNORM"),
    f(70, 8, 4, "BC1_TYPELESS"),
    f(71, 8, 4, "BC1_UNORM"),
    f(72, 8, 4, "BC1_UNORM_SRGB"),
    f(73, 16, 4, "BC2_TYPELESS"),
    f(74, 16, 4, "BC2_UNORM"),
    f(75, 16, 4, "BC2_UNORM_SRGB"),
    f(76, 16, 4, "BC3_TYPELESS"),
    f(77, 16, 4, "BC3_UNORM"),
    f(78, 16, 4, "BC3_UNORM_SRGB"),
    f(80, 8, 4, "BC4_UNORM"),
    f(83, 16, 4, "BC5_UNORM"),
    f(87, 4, 1, "B8G8R8A8_UNORM"),
    f(91, 4, 1, "B8G8R8A8_UNORM_SRGB"),
    f(98, 16, 4, "BC7_UNORM"),
    f(99, 16, 4, "BC7_UNORM_SRGB"),
];

const fn f(dxgi: u32, bytes: u32, block: u32, name: &'static str) -> Format {
    Format { dxgi, bytes, block, name }
}

/// The format, if textures of it are served.
pub fn served(dxgi: u32) -> Option<Format> {
    SERVED.iter().copied().find(|f| f.dxgi == dxgi)
}

/// The size of mip `mip` of a texture, in elements of the format.
pub fn mip_elements(format: Format, width: u32, height: u32, mip: u32) -> (u32, u32) {
    let side = |texels: u32| (texels >> mip).max(1).div_ceil(format.block);
    (side(width), side(height))
}

/// Bytes of one linear row of mip `mip`, and the number of rows.
pub fn mip_rows(format: Format, width: u32, height: u32, mip: u32) -> (u32, u32) {
    let (w, h) = mip_elements(format, width, height, mip);
    (w * format.bytes, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn served_formats_agree_with_the_layout_library() {
        for format in SERVED {
            let known = victory_formats::texture::format(format.dxgi).unwrap_or_else(|| panic!("{}", format.name));
            assert_eq!((known.bytes, known.block), (format.bytes, format.block), "{}", format.name);
            assert!(!known.stencil, "{}", format.name);
        }
        assert_eq!(served(20), None, "depth with stencil is not a texture the CPU fills");
    }

    #[test]
    fn small_mips_of_block_formats_keep_one_block() {
        let bc3 = served(77).unwrap();
        assert_eq!(mip_rows(bc3, 256, 64, 0), (64 * 16, 16));
        assert_eq!(mip_rows(bc3, 256, 64, 7), (16, 1));
        let rgba = served(28).unwrap();
        assert_eq!(mip_rows(rgba, 1920, 1080, 1), (960 * 4, 540));
    }
}
