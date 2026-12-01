//! How many bytes of title memory a resource takes, and how a texture lies
//! in them.
//!
//! Forced by the title: it keeps the console's sizes in its own texture
//! tables and checks them against what we answer, and it fills textures
//! in the console's tiled layout. The layout is `victory-formats`' (after
//! AMD's public address library). The rules that pick a swizzle mode from
//! a description (`layout` is `0x100 | mode`, 1 linear, 0 the console's
//! pick: depth, target or 4 KiB) and the sizes of buffers (64 KiB
//! multiples) are `victory-gpu/src/resource.rs`'s `texture_layout` and
//! `footprint`, restated.

use victory_formats::texture::{Dimension, Swizzle, Texture, TextureDesc};

use crate::abi::layout::{AllocationInfo, ResourceDesc};

pub const BUFFER: u32 = 1;
const TEXTURE_1D: u32 = 2;
const TEXTURE_2D: u32 = 3;
const TEXTURE_3D: u32 = 4;
const RENDER_TARGET: u32 = 1;
const DEPTH: u32 = 2;
const KIB_64: u64 = 64 << 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoFootprint {
    #[error("dimension {0} is not a buffer or a texture")]
    Dimension(u32),
    #[error("format {0} has no console layout in victory-formats")]
    Format(u32),
    #[error("layout word {0:#x} is not a swizzle mode")]
    Layout(u32),
    #[error("the size or alignment is zero, too large or not a power of two")]
    Size,
}

/// The swizzle mode a texture description asks for.
pub fn swizzle(desc: &ResourceDesc) -> Result<Swizzle, NoFootprint> {
    Ok(match desc.layout {
        0 if desc.dimension == TEXTURE_1D => Swizzle::LINEAR,
        0 if desc.flags & DEPTH != 0 => Swizzle::SW_64KB_Z_X,
        0 if desc.flags & RENDER_TARGET != 0 => Swizzle::SW_64KB_R_X,
        0 => Swizzle::SW_4KB_S,
        1 => Swizzle::LINEAR,
        l if l & !0xff == 0x100 => Swizzle(l & 0xff),
        other => return Err(NoFootprint::Layout(other)),
    })
}

/// A texture's console layout.
pub fn texture(desc: &ResourceDesc) -> Result<Texture, NoFootprint> {
    let dimension = match desc.dimension {
        TEXTURE_1D => Dimension::Tex1d,
        TEXTURE_2D => Dimension::Tex2d,
        TEXTURE_3D => Dimension::Tex3d,
        other => return Err(NoFootprint::Dimension(other)),
    };
    Texture::new(&TextureDesc {
        dimension,
        width: u32::try_from(desc.width).map_err(|_| NoFootprint::Size)?,
        height: desc.height,
        depth_or_array: u32::from(desc.depth_or_array_size),
        mips: u32::from(desc.mip_levels),
        format: desc.format,
        samples: desc.sample_count.max(1),
        swizzle: swizzle(desc)?,
    })
    .map_err(|_| NoFootprint::Format(desc.format))
}

/// Bytes and alignment of a resource in title memory.
pub fn of(desc: &ResourceDesc) -> Result<AllocationInfo, NoFootprint> {
    let (size, natural) = if desc.dimension == BUFFER {
        (desc.width, KIB_64)
    } else {
        let layout = texture(desc)?;
        (layout.size, layout.alignment)
    };
    // As the console: the layout's own alignment unless more is asked.
    let alignment = desc.alignment.max(natural);
    if size == 0 || !alignment.is_power_of_two() {
        return Err(NoFootprint::Size);
    }
    let unit = if desc.dimension == BUFFER { KIB_64 } else { alignment };
    Ok(AllocationInfo { size: size.checked_next_multiple_of(unit).ok_or(NoFootprint::Size)?, alignment })
}

/// The attributes the title's allocator is asked with for a resource's
/// memory: its graphics allocator id, the page size, the alignment and
/// the memory type. `victory-gpu`'s choice (`resource_attributes`), which
/// it marks as plausible, not known: the title's back buffers come out
/// where it checks them with it.
pub fn allocator_attributes(info: AllocationInfo, heap_kind: u32) -> u64 {
    const GRAPHICS_ALLOCATOR: u64 = 128 << 16;
    const DEFAULT_HEAP: u32 = 1;
    let pages: u64 = if info.size >= 2 << 20 { 2 } else { 1 };
    let memory: u64 = if heap_kind == DEFAULT_HEAP { 1 } else { 3 };
    let alignment = u64::from(info.alignment.max(1).trailing_zeros());
    GRAPHICS_ALLOCATOR | pages << 14 | alignment << 24 | memory << 29
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture_desc(width: u64, height: u32, mips: u16, format: u32, flags: u32, layout: u32) -> ResourceDesc {
        ResourceDesc {
            dimension: TEXTURE_2D,
            width,
            height,
            depth_or_array_size: 1,
            mip_levels: mips,
            format,
            sample_count: 1,
            layout,
            flags,
            ..ResourceDesc::default()
        }
    }

    #[test]
    fn a_buffer_takes_its_width_in_64_kib_steps() {
        let desc = ResourceDesc { dimension: BUFFER, width: 100, height: 1, ..ResourceDesc::default() };
        assert_eq!(of(&desc), Ok(AllocationInfo { size: KIB_64, alignment: KIB_64 }));
        let big = ResourceDesc { width: KIB_64 + 1, alignment: 1 << 20, ..desc };
        assert_eq!(of(&big), Ok(AllocationInfo { size: 2 * KIB_64, alignment: 1 << 20 }));
        assert_eq!(of(&ResourceDesc { width: 0, ..desc }), Err(NoFootprint::Size));
    }

    #[test]
    fn the_description_picks_the_swizzle_mode() {
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 28, 0, 0)), Ok(Swizzle::SW_4KB_S));
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 28, RENDER_TARGET, 0)), Ok(Swizzle::SW_64KB_R_X));
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 20, DEPTH, 0)), Ok(Swizzle::SW_64KB_Z_X));
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 28, 0, 1)), Ok(Swizzle::LINEAR));
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 28, 0, 0x100 | 9)), Ok(Swizzle::SW_64KB_S));
        assert_eq!(swizzle(&texture_desc(64, 64, 1, 28, 0, 0x300)), Err(NoFootprint::Layout(0x300)));
    }

    #[test]
    fn a_texture_takes_its_console_layout_rounded_to_its_alignment() {
        let desc = texture_desc(256, 256, 0, 77, 0, 0);
        let layout = texture(&desc).unwrap();
        let info = of(&desc).unwrap();
        assert_eq!(info.alignment, layout.alignment);
        assert!(info.size >= layout.size && info.size.is_multiple_of(info.alignment));
        // A block-compressed 256x256 chain is at least its top level.
        assert!(layout.size >= 64 * 64 * 16);
        assert_eq!(of(&texture_desc(16, 16, 1, 200, 0, 0)), Err(NoFootprint::Format(200)));
        assert_eq!(of(&ResourceDesc { dimension: 9, ..desc }), Err(NoFootprint::Dimension(9)));
    }

    #[test]
    fn allocator_attributes_carry_alignment_pages_and_memory_type() {
        let small = allocator_attributes(AllocationInfo { size: KIB_64, alignment: KIB_64 }, 1);
        assert_eq!(small, 128 << 16 | 1 << 14 | 16 << 24 | 1 << 29);
        let large = allocator_attributes(AllocationInfo { size: 4 << 20, alignment: 1 << 21 }, 2);
        assert_eq!(large, 128 << 16 | 2 << 14 | 21 << 24 | 3 << 29);
    }
}
