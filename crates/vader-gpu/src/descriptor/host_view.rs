//! The title's views as the host's, as plain data.
//!
//! Forced by the title: it describes views with PC's structures, for a
//! machine that does not check them. It leaves the component mapping
//! empty, counts more levels than a texture has, views a texture in
//! another format of its family, and views buffers past their end. The
//! host loses the device over some of these. So each view is checked
//! against what it shows and put right where the console's answer is
//! known, or refused by name.

use crate::abi::layout::ResourceDesc;
use crate::format;
use crate::pipeline::state::pc_format;

const BUFFER: u32 = 1;
/// Every channel as it is, with the bit that says a mapping is there.
const PLAIN_MAPPING: u32 = 0x1688;
const MAPPING_SET: u32 = 0x1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ViewError {
    #[error("a view of format {view} of a texture of format {texture}: not one family")]
    Family { texture: u32, view: u32 },
    #[error("a view of dimension {view} of a resource of dimension {resource}")]
    Dimension { view: u32, resource: u32 },
    #[error("a view from level {0} of a texture with {1}")]
    Level(u32, u32),
    #[error("a buffer view without an element size (format {0})")]
    Element(u32),
    #[error("a view without a description of a resource that needs one (format {0})")]
    Undescribed(u32),
}

/// The views of textures that PC numbers differently for reading and for
/// writing, by what they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    One,
    OneArray,
    Two,
    TwoArray,
    Three,
    Cube,
    CubeArray,
}

impl Shape {
    fn read(dimension: u32) -> Option<Shape> {
        Some(match dimension {
            2 => Shape::One,
            3 => Shape::OneArray,
            4 => Shape::Two,
            5 => Shape::TwoArray,
            8 => Shape::Three,
            9 => Shape::Cube,
            10 => Shape::CubeArray,
            _ => return None,
        })
    }
    fn written(dimension: u32) -> Option<Shape> {
        Some(match dimension {
            2 => Shape::One,
            3 => Shape::OneArray,
            4 => Shape::Two,
            5 => Shape::TwoArray,
            8 => Shape::Three,
            _ => return None,
        })
    }
    /// The resource dimension it is a view of.
    fn of(self) -> u32 {
        match self {
            Shape::One | Shape::OneArray => 2,
            Shape::Three => 4,
            _ => 3,
        }
    }
}

fn view_format(asked: u32, texture: u32) -> Result<u32, ViewError> {
    let texture = pc_format(texture);
    let view = match pc_format(asked) {
        0 if format::is_typeless(texture) => return Err(ViewError::Undescribed(texture)),
        0 => texture,
        view => view,
    };
    if format::views(texture, view) { Ok(view) } else { Err(ViewError::Family { texture, view }) }
}

/// The host's description (`D3D12_SHADER_RESOURCE_VIEW_DESC` in words) of
/// the title's read view of a texture.
pub fn texture_read(desc: Option<[u32; 10]>, texture: &ResourceDesc) -> Result<[u32; 10], ViewError> {
    let array = texture.dimension != 4 && texture.depth_or_array_size > 1;
    let mut view = match desc {
        Some(view) => view,
        None => {
            let mut whole = [0u32; 10];
            whole[5] = u32::MAX;
            whole[1] = match (texture.dimension, array) {
                (2, false) => 2,
                (2, true) => 3,
                (3, false) => 4,
                (3, true) => 5,
                _ => 8,
            };
            if array {
                whole[7] = u32::from(texture.depth_or_array_size);
            }
            whole
        }
    };
    view[0] = match view_format(view[0], texture.format)? {
        // Depth is read through the format of its one readable plane.
        20 => 21,
        40 => 41,
        45 => 46,
        55 => 56,
        other => other,
    };
    let bad = ViewError::Dimension { view: view[1], resource: texture.dimension };
    let shape = Shape::read(view[1]).ok_or(bad)?;
    if shape.of() != texture.dimension {
        return Err(bad);
    }
    if view[2] & MAPPING_SET == 0 {
        view[2] = PLAIN_MAPPING;
    }
    view[3] = 0;
    let depth = if texture.dimension == 4 { u32::from(texture.depth_or_array_size) } else { 1 };
    let levels = format::levels(texture.mip_levels, texture.width, texture.height, depth);
    if view[4] >= levels {
        return Err(ViewError::Level(view[4], levels));
    }
    view[5] = view[5].min(levels - view[4]).max(1);
    let slices = u32::from(texture.depth_or_array_size.max(1));
    if (shape == Shape::Cube && slices < 6) || (shape == Shape::CubeArray && u64::from(view[6]) + 6 * u64::from(view[7]) > u64::from(slices)) {
        return Err(bad);
    }
    // Array views: the slices the texture has.
    if matches!(shape, Shape::OneArray | Shape::TwoArray) {
        if view[6] >= slices {
            return Err(bad);
        }
        view[7] = view[7].min(slices - view[6]).max(1);
    }
    Ok(view)
}

/// The host's description (`D3D12_UNORDERED_ACCESS_VIEW_DESC` in words) of
/// the title's write view of a texture.
pub fn texture_write(desc: Option<[u32; 10]>, texture: &ResourceDesc) -> Result<[u32; 10], ViewError> {
    let mut view = desc.unwrap_or_else(|| {
        let mut whole = [0u32; 10];
        whole[1] = match (texture.dimension, texture.depth_or_array_size > 1) {
            (2, false) => 2,
            (2, true) => 3,
            (3, false) => 4,
            (3, true) => 5,
            _ => 8,
        };
        match whole[1] {
            3 | 5 => whole[4] = u32::from(texture.depth_or_array_size),
            8 => whole[4] = u32::MAX,
            _ => {}
        }
        whole
    });
    // The host writes sRGB textures through their plain format.
    let format = view_format(view[0], texture.format)?;
    view[0] = match format {
        29 => 28,
        91 => 87,
        93 => 88,
        other => other,
    };
    let bad = ViewError::Dimension { view: view[1], resource: texture.dimension };
    if Shape::written(view[1]).is_none_or(|s| s.of() != texture.dimension) {
        return Err(bad);
    }
    let levels = format::levels(texture.mip_levels, texture.width, texture.height, 1);
    if view[2] >= levels {
        return Err(ViewError::Level(view[2], levels));
    }
    Ok(view)
}

/// A view of a range of a buffer, in the host's terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BufferView {
    /// From the start of the buffer.
    pub offset: u64,
    pub elements: u32,
    /// Bytes of one element.
    pub element: u32,
    /// 0 for structured and raw views.
    pub format: u32,
    /// 0 for typed and raw views.
    pub stride: u32,
    pub raw: bool,
}

impl BufferView {
    pub fn bytes(&self) -> u64 {
        u64::from(self.elements) * u64::from(self.element)
    }
    /// What the start of the bytes must be a multiple of, in the buffer the
    /// host shows them from: an element, and 16 for a raw view.
    pub fn alignment(&self) -> u64 {
        if self.raw { 16 } else { u64::from(self.element) }
    }
}

/// The host's view of a buffer of `len` bytes, from the title's
/// description of a read (`write` false) or write view. `None`: nothing of
/// the buffer is in view.
pub fn buffer(desc: &[u32; 10], len: u64, write: bool) -> Result<Option<BufferView>, ViewError> {
    if desc[1] != BUFFER {
        return Err(ViewError::Dimension { view: desc[1], resource: BUFFER });
    }
    let (at, count, stride, flags) =
        if write { (2, desc[4], desc[5], desc[8]) } else { (4, desc[6], desc[7], desc[8]) };
    let first = u64::from(desc[at]) | u64::from(desc[at + 1]) << 32;
    let raw = flags & 1 != 0;
    let format = pc_format(desc[0]);
    let element = match (raw, stride) {
        (true, _) => 4,
        (false, 0) => format::buffer_element(format).ok_or(ViewError::Element(format))?,
        (false, stride) => stride,
    };
    let offset = first.saturating_mul(u64::from(element));
    let left = len.saturating_sub(offset) / u64::from(element);
    let elements = u64::from(count).min(left) as u32;
    if elements == 0 {
        return Ok(None);
    }
    let structured = !raw && stride > 0;
    Ok(Some(BufferView {
        offset,
        elements,
        element,
        format: if raw || structured { 0 } else { format },
        stride: if structured { stride } else { 0 },
        raw,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(format: u32, mips: u16, array: u16) -> ResourceDesc {
        ResourceDesc {
            dimension: 3,
            width: 256,
            height: 64,
            depth_or_array_size: array,
            mip_levels: mips,
            format,
            ..ResourceDesc::default()
        }
    }

    #[test]
    fn a_read_view_gets_its_mapping_its_levels_and_its_format() {
        // The title's: no mapping, all levels, the resource's own format.
        let view = texture_read(Some([0, 4, 0, 0xdead, 1, u32::MAX, 0, 0, 0, 0]), &texture(98, 0, 1)).unwrap();
        assert_eq!(view[..6], [98, 4, 0x1688, 0, 1, 8]);
        let swizzled = texture_read(Some([28, 4, 0x1688 | 5, 0, 0, 99, 0, 0, 0, 0]), &texture(29, 1, 1)).unwrap();
        assert_eq!(swizzled[..6], [28, 4, 0x1688 | 5, 0, 0, 1]);
        // None: the whole resource.
        assert_eq!(texture_read(None, &texture(61, 2, 1)).unwrap()[..6], [61, 4, 0x1688, 0, 0, 2]);
        assert_eq!(texture_read(None, &texture(61, 1, 6)).unwrap()[..8], [61, 5, 0x1688, 0, 0, 1, 0, 6]);
    }

    #[test]
    fn views_the_host_would_lose_the_device_over_are_refused() {
        let of = |view: [u32; 10]| texture_read(Some(view), &texture(28, 1, 1));
        assert_eq!(of([10, 4, 0, 0, 0, 1, 0, 0, 0, 0]), Err(ViewError::Family { texture: 28, view: 10 }));
        assert_eq!(of([28, 8, 0, 0, 0, 1, 0, 0, 0, 0]), Err(ViewError::Dimension { view: 8, resource: 3 }));
        assert_eq!(of([28, 6, 0, 0, 0, 1, 0, 0, 0, 0]), Err(ViewError::Dimension { view: 6, resource: 3 }));
        assert_eq!(of([28, 4, 0, 0, 3, 1, 0, 0, 0, 0]), Err(ViewError::Level(3, 1)));
        assert_eq!(texture_read(None, &texture(27, 1, 1)), Err(ViewError::Undescribed(27)));
        assert!(of([28, 9, 0, 0, 0, 1, 0, 0, 0, 0]).is_err(), "a cube of one face");
        assert!(texture_read(Some([28, 9, 0, 0, 0, 1, 0, 0, 0, 0]), &texture(28, 1, 6)).is_ok());
        let cubes = |count| texture_read(Some([28, 10, 0, 0, 0, 1, 0, count, 0, 0]), &texture(28, 1, 12));
        assert!(cubes(2).is_ok() && cubes(3).is_err());
        assert_eq!(texture_read(None, &texture(40, 1, 1)).unwrap()[0], 41, "depth is read as its one plane");
        let array = texture_read(Some([28, 5, 0, 0, 0, 1, 4, 9, 0, 0]), &texture(28, 1, 6)).unwrap();
        assert_eq!(array[6..8], [4, 2]);
    }

    #[test]
    fn a_write_view_is_plain_and_inside_the_texture() {
        let view = texture_write(Some([29, 4, 0, 0, 0, 0, 0, 0, 0, 0]), &texture(29, 1, 1)).unwrap();
        assert_eq!(view[0], 28);
        assert_eq!(texture_write(None, &texture(41, 1, 1)).unwrap()[..3], [41, 4, 0]);
        assert!(texture_write(Some([41, 9, 0, 0, 0, 0, 0, 0, 0, 0]), &texture(41, 1, 1)).is_err(), "no cubes");
        assert_eq!(texture_write(Some([41, 4, 2, 0, 0, 0, 0, 0, 0, 0]), &texture(41, 1, 1)), Err(ViewError::Level(2, 1)));
    }

    #[test]
    fn buffer_views_are_clipped_to_their_buffer() {
        // Structured: 100 elements of 24 bytes from the second on.
        let view = buffer(&[0, 1, 0, 0, 2, 0, 100, 24, 0, 0], 24 * 50, false).unwrap().unwrap();
        assert_eq!((view.offset, view.elements, view.stride, view.format), (48, 48, 24, 0));
        assert_eq!((view.bytes(), view.alignment()), (48 * 24, 24));
        let raw = buffer(&[39, 1, 0, 0, 4, 0, 8, 0, 1, 0], 4096, false).unwrap().unwrap();
        assert_eq!((raw.offset, raw.element, raw.raw, raw.alignment()), (16, 4, true, 16));
        let typed = buffer(&[28, 1, 0, 0, 0, 0, 10, 0, 0, 0], 4096, false).unwrap().unwrap();
        assert_eq!((typed.format, typed.element, typed.stride), (28, 4, 0));
        assert_eq!(buffer(&[28, 1, 0, 0, 5000, 0, 10, 0, 0, 0], 4096, false), Ok(None));
        assert_eq!(buffer(&[0, 1, 0, 0, 0, 0, 10, 0, 0, 0], 4096, false), Err(ViewError::Element(0)));
        // A write view has its fields elsewhere.
        let write = buffer(&[0, 1, 3, 0, 5, 16, 0, 0, 0, 0], 4096, true).unwrap().unwrap();
        assert_eq!((write.offset, write.elements, write.stride), (48, 5, 16));
    }
}
