//! How a texture the title fills goes to the card: which linear rows, where
//! in an upload buffer, and their bytes out of the console's tiled layout.
//!
//! Forced by the title: it writes its textures in the console's layouts
//! (`victory-formats`), and the host copies only from linear rows 256
//! bytes apart, each subresource on 512 bytes. Interface art is tiled and
//! block-compressed; a movie's planes are linear R8 (3840x2160 and two
//! 1920x1080, 8,294,400 and 2,211,840 bytes: `t011-a.log` at 20:51:28).
//!
//! The XOR layouts place blocks by the console's number of pipes, which
//! differs between the two consoles; the runtime says which one it is
//! ([`use_pipes`]).

use std::sync::OnceLock;

use victory_formats::texture::{Layout, PipeConfig};

use super::footprint;
use crate::abi::layout::ResourceDesc;
use crate::format;

/// Bytes between the rows of a host copy, and between subresources.
const ROW_PITCH: u64 = 256;
const PLACEMENT: u64 = 512;

static PIPES: OnceLock<PipeConfig> = OnceLock::new();

/// Which console's pipes the XOR layouts follow. Named by the runtime
/// before the device exists; Series X if it is not.
pub fn use_pipes(pipes: PipeConfig) {
    let _ = PIPES.set(pipes);
}

fn pipes() -> PipeConfig {
    PIPES.get().copied().unwrap_or(PipeConfig::Pipes32Packers8)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NoUpload {
    #[error("{0}")]
    Layout(#[from] footprint::NoFootprint),
    #[error("format {0} has no single plane the CPU fills")]
    Format(u32),
    #[error("{0} samples a texel")]
    Samples(u32),
    #[error("the layout (word {0:#x}) is not addressed by victory-formats")]
    Unaddressed(u32),
}

/// One subresource of the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sub {
    pub mip: u32,
    pub slice: u32,
    /// The host's number of it: mips of slice 0, then of slice 1.
    pub index: u32,
    /// From the start of the upload.
    pub offset: u64,
    pub row_pitch: u32,
    /// Rows of elements of one depth slice, and how many bytes one has.
    pub rows: u32,
    pub row_bytes: u32,
    /// In texels, whole blocks: what the host's footprint names.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

impl Sub {
    fn bytes(&self) -> u64 {
        u64::from(self.row_pitch) * u64::from(self.rows) * u64::from(self.depth)
    }
}

/// The copy of a whole texture.
#[derive(Debug, Clone)]
pub struct Plan {
    layout: Layout,
    pub subs: Vec<Sub>,
    /// Bytes of the upload.
    pub bytes: u64,
    /// Bytes of title memory it reads.
    pub tiled: u64,
}

/// Plans the copy of the texture `desc` that starts at `address`.
pub fn plan(desc: &ResourceDesc, address: u64) -> Result<Plan, NoUpload> {
    if desc.sample_count > 1 {
        return Err(NoUpload::Samples(desc.sample_count));
    }
    let elements = format::elements(desc.format).ok_or(NoUpload::Format(desc.format))?;
    let mut texture = footprint::texture(desc)?;
    let mut plane = texture.planes.remove(0);
    // The XOR modes' addresses assume a start on the layout's alignment
    // (as `victory-gpu`'s `title_texture`).
    if address.is_multiple_of(plane.layout.alignment.max(1)) {
        plane.layout.configure_xor(pipes());
    }
    let layout = plane.layout;
    if !layout.addressable() {
        return Err(NoUpload::Unaddressed(desc.layout));
    }
    let levels = layout.mips.len() as u32;
    let slices = if desc.dimension == 4 { 1 } else { u32::from(desc.depth_or_array_size.max(1)) };
    let (mut subs, mut offset) = (Vec::new(), 0u64);
    for slice in 0..slices {
        for (mip, m) in layout.mips.iter().enumerate() {
            let row_bytes = m.width * elements.bytes;
            let sub = Sub {
                mip: mip as u32,
                slice,
                index: mip as u32 + slice * levels,
                offset,
                row_pitch: u64::from(row_bytes).next_multiple_of(ROW_PITCH) as u32,
                rows: m.height,
                row_bytes,
                width: m.width * elements.block,
                height: m.height * elements.block,
                depth: m.depth.max(1),
            };
            offset = (offset + sub.bytes()).next_multiple_of(PLACEMENT);
            subs.push(sub);
        }
    }
    Ok(Plan { tiled: layout.size, layout, subs, bytes: offset })
}

impl Plan {
    /// Fills one subresource's rows in the upload (the whole of it, in
    /// `out`) from the texture's bytes as title memory holds them.
    pub fn fill(&self, sub: &Sub, tiled: &[u8], out: &mut [u8]) -> Result<(), victory_formats::texture::Error> {
        let from = sub.offset as usize;
        let rows = out.get_mut(from..from + sub.bytes() as usize).ok_or(victory_formats::texture::Error::TooSmall)?;
        let pitch = sub.row_pitch as usize;
        self.layout.detile(tiled, sub.mip, sub.slice, rows, pitch, pitch * sub.rows as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(width: u64, height: u32, array: u16, mips: u16, format: u32, layout: u32) -> ResourceDesc {
        ResourceDesc {
            dimension: 3,
            width,
            height,
            depth_or_array_size: array,
            mip_levels: mips,
            format,
            sample_count: 1,
            layout,
            ..ResourceDesc::default()
        }
    }

    /// Every element says which one it is.
    fn pattern(sub: &Sub, element: usize, x: usize, y: usize, z: usize) -> Vec<u8> {
        let id = (u64::from(sub.index) << 48 | (z as u64) << 40 | (y as u64) << 20 | x as u64) + 1;
        let word = id.wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes();
        (0..element).map(|i| word[i % 8] ^ (i as u8 / 8)).collect()
    }

    /// Tiles a texture with the layout library's own tiler, whose addresses
    /// its tests check against AMD's tables, and copies it back with the
    /// plan: every element must be where the host reads it.
    fn round_trip(desc: &ResourceDesc) {
        let plan = plan(desc, 0x10_0000).unwrap();
        let element = format::elements(desc.format).unwrap().bytes as usize;
        let mut tiled = vec![0u8; plan.tiled as usize];
        for sub in &plan.subs {
            let (pitch, rows) = (sub.row_bytes as usize, sub.rows as usize);
            let mut linear = vec![0u8; pitch * rows * sub.depth as usize];
            for z in 0..sub.depth as usize {
                for y in 0..rows {
                    for x in 0..pitch / element {
                        let at = (z * rows + y) * pitch + x * element;
                        linear[at..at + element].copy_from_slice(&pattern(sub, element, x, y, z));
                    }
                }
            }
            plan.layout.tile(&mut tiled, sub.mip, sub.slice, &linear, pitch, pitch * rows).unwrap();
        }
        let mut upload = vec![0u8; plan.bytes as usize];
        for sub in &plan.subs {
            plan.fill(sub, &tiled, &mut upload).unwrap();
        }
        for sub in &plan.subs {
            assert!(sub.offset.is_multiple_of(512) && sub.row_pitch.is_multiple_of(256), "{sub:?}");
            for z in 0..sub.depth as usize {
                for y in 0..sub.rows as usize {
                    for x in 0..sub.row_bytes as usize / element {
                        let row = sub.offset as usize + (z * sub.rows as usize + y) * sub.row_pitch as usize;
                        let found = &upload[row + x * element..row + (x + 1) * element];
                        assert_eq!(found, pattern(sub, element, x, y, z), "{desc:?} {sub:?} {x},{y},{z}");
                    }
                }
            }
        }
    }

    #[test]
    fn tiled_textures_come_out_as_the_rows_the_host_copies() {
        // The console's own pick for a filled texture, with a mip tail.
        round_trip(&desc(256, 256, 1, 0, 98, 0));
        // 64 KiB standard, XOR standard, XOR render: BC1, RGBA8, R8, RG8.
        round_trip(&desc(300, 200, 1, 3, 71, 0x100 | 9));
        round_trip(&desc(129, 65, 3, 1, 28, 0x100 | 25));
        round_trip(&desc(96, 96, 1, 1, 61, 0x100 | 27));
        round_trip(&desc(40, 300, 1, 2, 49, 0x100 | 10));
        // 4 KiB display, sixteen-byte elements.
        round_trip(&desc(70, 50, 2, 0, 2, 0x100 | 6));
    }

    #[test]
    fn a_volume_is_one_subresource_a_level() {
        let volume = ResourceDesc { dimension: 4, ..desc(33, 17, 16, 2, 10, 0x100 | 25) };
        round_trip(&volume);
        let plan = plan(&volume, 0).unwrap();
        assert_eq!(plan.subs.len(), 2);
        assert_eq!((plan.subs[0].depth, plan.subs[1].depth), (16, 8));
    }

    #[test]
    fn a_movies_planes_are_linear_rows_of_the_size_the_old_runtime_saw() {
        let luma = plan(&desc(3840, 2160, 1, 1, 61, 1), 0xb_4b00_0000).unwrap();
        assert_eq!((luma.tiled, luma.bytes), (8_294_400, 8_294_400));
        assert_eq!(luma.subs[0].row_pitch, 3840);
        let chroma = plan(&desc(1920, 1080, 1, 1, 61, 1), 0xb_4ac0_0000).unwrap();
        assert_eq!(chroma.tiled, 2_211_840);
        assert_eq!((chroma.subs[0].row_pitch, chroma.subs[0].rows), (2048, 1080));
        round_trip(&desc(1920, 1080, 1, 1, 61, 1));
    }

    #[test]
    fn small_levels_of_block_textures_keep_whole_blocks() {
        let plan = plan(&desc(64, 16, 1, 0, 77, 0), 0).unwrap();
        let last = plan.subs.last().unwrap();
        assert_eq!((last.mip, last.width, last.height, last.rows, last.row_bytes), (6, 4, 4, 1, 16));
        assert_eq!(plan.subs[2].width, 16);
    }

    #[test]
    fn what_cannot_be_filled_is_refused_by_name() {
        assert_eq!(plan(&desc(64, 64, 1, 1, 20, 0), 0).unwrap_err(), NoUpload::Format(20));
        let multi = ResourceDesc { sample_count: 4, ..desc(64, 64, 1, 1, 28, 0) };
        assert_eq!(plan(&multi, 0).unwrap_err(), NoUpload::Samples(4));
        // An XOR layout off its alignment has no addresses.
        assert_eq!(plan(&desc(64, 64, 1, 1, 28, 0x100 | 25), 0x1000).unwrap_err(), NoUpload::Unaddressed(0x119));
    }
}
