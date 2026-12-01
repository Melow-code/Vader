//! A pipeline described as a stream of subobjects.
//!
//! Forced by the title: it makes its graphics pipelines through the
//! stream form (`CreatePipelineState`), each subobject a type word and
//! its data, padded to pointer size. The types and sizes are PC's, except
//! that the console numbers amplification and mesh shaders 23 and 24
//! (`victory-gpu/src/pipeline.rs`, `subobject`). The stream is copied out
//! of title memory first and parsed here from bytes, so the parser can be
//! tested without a title.

use crate::abi::layout::Bytecode;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Vertex,
    Pixel,
    Domain,
    Hull,
    Geometry,
    Compute,
    Amplification,
    Mesh,
}

impl Stage {
    pub const fn name(self) -> &'static str {
        match self {
            Stage::Vertex => "vertex",
            Stage::Pixel => "pixel",
            Stage::Domain => "domain",
            Stage::Hull => "hull",
            Stage::Geometry => "geometry",
            Stage::Compute => "compute",
            Stage::Amplification => "amplification",
            Stage::Mesh => "mesh",
        }
    }
}

/// The fixed state of a graphics pipeline. The blend, rasterizer and
/// depth descriptions are kept as PC's structures in words: the host
/// reads them as its own.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphicsState {
    pub blend: Option<Vec<u32>>,
    pub sample_mask: Option<u32>,
    pub rasterizer: Option<Vec<u32>>,
    /// `D3D12_DEPTH_STENCIL_DESC` (13 words) or `...DESC1` (14).
    pub depth_stencil: Option<Vec<u32>>,
    /// The strip cut value (0 none, 1 and 2: 16 and 32 bits of ones).
    pub strip_cut: u32,
    /// Where the input elements are in title memory, and how many.
    pub input_layout: Option<(u64, u32)>,
    pub topology_type: u32,
    pub target_formats: Vec<u32>,
    pub depth_format: u32,
    pub sample_count: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    pub shaders: Vec<(Stage, Bytecode)>,
    pub state: GraphicsState,
    /// Subobject types that were skipped (known size, nothing we use).
    pub skipped: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StreamError {
    #[error("subobject type {kind} at byte {at} has no known size")]
    UnknownType { kind: u32, at: usize },
    #[error("subobject type {kind} at byte {at} runs past the end of the stream")]
    Truncated { kind: u32, at: usize },
}

/// A subobject's whole size, type word included.
fn size(kind: u32) -> Option<usize> {
    Some(match kind {
        0 => 16,
        1..=6 | 23 | 24 => 24,
        7 | 15 => 40,
        8 => 336,
        10 => 48,
        11 => 56,
        12 | 19 => 24,
        17 => 16,
        21 => 64,
        22 => 32,
        9 | 13 | 14 | 16 | 18 | 20 => 8,
        _ => return None,
    })
}

fn stage(kind: u32) -> Option<Stage> {
    Some(match kind {
        1 => Stage::Vertex,
        2 => Stage::Pixel,
        3 => Stage::Domain,
        4 => Stage::Hull,
        5 => Stage::Geometry,
        6 => Stage::Compute,
        23 => Stage::Amplification,
        24 => Stage::Mesh,
        _ => return None,
    })
}

fn word(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

fn long(bytes: &[u8], at: usize) -> u64 {
    u64::from(word(bytes, at)) | u64::from(word(bytes, at + 4)) << 32
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|c| word(c, 0)).collect()
}

/// Parses a stream. An unknown type stops with an error: its size is not
/// known, so nothing after it can be trusted.
pub fn parse(stream: &[u8]) -> Result<Parsed, StreamError> {
    let mut parsed = Parsed::default();
    let mut at = 0;
    while at + 8 <= stream.len() {
        let kind = word(stream, at);
        let len = size(kind).ok_or(StreamError::UnknownType { kind, at })?;
        let Some(body) = stream.get(at..at + len) else {
            return Err(StreamError::Truncated { kind, at });
        };
        let state = &mut parsed.state;
        match kind {
            // Data aligned to four bytes follows the type word; data that
            // holds a pointer starts at the next eight.
            8 => state.blend = Some(words(&body[4..332])),
            9 => state.sample_mask = Some(word(body, 4)),
            10 => state.rasterizer = Some(words(&body[4..48])),
            11 => state.depth_stencil = Some(words(&body[4..56])),
            21 => state.depth_stencil = Some(words(&body[4..60])),
            12 => state.input_layout = Some((long(body, 8), word(body, 16))),
            13 => state.strip_cut = word(body, 4),
            14 => state.topology_type = word(body, 4),
            15 => {
                let count = (word(body, 36) as usize).min(8);
                state.target_formats = (0..count).map(|i| word(body, 4 + 4 * i)).collect();
            }
            16 => state.depth_format = word(body, 4),
            17 => state.sample_count = word(body, 4),
            _ => match stage(kind) {
                Some(stage) => parsed.shaders.push((stage, Bytecode { code: long(body, 8), size: long(body, 16) })),
                None => parsed.skipped.push(kind),
            },
        }
        at += len;
    }
    Ok(parsed)
}

/// The plain description (`D3D12_GRAPHICS_PIPELINE_STATE_DESC`), up to its
/// sample description.
pub const PLAIN_BYTES: usize = 0x270;

/// Parses the plain description, which holds the same structures one
/// behind the other (PC's offsets). The bytes are [`PLAIN_BYTES`] long.
pub fn parse_plain(desc: &[u8; PLAIN_BYTES]) -> Parsed {
    const STAGES: [Stage; 5] = [Stage::Vertex, Stage::Pixel, Stage::Domain, Stage::Hull, Stage::Geometry];
    let mut parsed = Parsed::default();
    for (i, stage) in STAGES.into_iter().enumerate() {
        let code = Bytecode { code: long(desc, 8 + 16 * i), size: long(desc, 16 + 16 * i) };
        if code.code != 0 && code.size != 0 {
            parsed.shaders.push((stage, code));
        }
    }
    let count = (word(desc, 0x240) as usize).min(8);
    parsed.state = GraphicsState {
        blend: Some(words(&desc[0x78..0x1c0])),
        sample_mask: Some(word(desc, 0x1c0)),
        rasterizer: Some(words(&desc[0x1c4..0x1f0])),
        depth_stencil: Some(words(&desc[0x1f0..0x224])),
        input_layout: Some((long(desc, 0x228), word(desc, 0x230))),
        strip_cut: word(desc, 0x238),
        topology_type: word(desc, 0x23c),
        target_formats: (0..count).map(|i| word(desc, 0x244 + 4 * i)).collect(),
        depth_format: word(desc, 0x264),
        sample_count: word(desc, 0x268),
    };
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subobject(kind: u32, data: &[u8], pointer_aligned: bool) -> Vec<u8> {
        let mut out = kind.to_le_bytes().to_vec();
        if pointer_aligned {
            out.extend([0; 4]);
        }
        out.extend(data);
        out.resize(size(kind).unwrap(), 0);
        out
    }

    fn longs(values: &[u64]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    fn u32s(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn a_stream_gives_its_shaders_and_its_state() {
        let mut stream = Vec::new();
        stream.extend(subobject(0, &longs(&[0x1234]), true));
        stream.extend(subobject(1, &longs(&[0xd000_1000, 700]), true));
        stream.extend(subobject(2, &longs(&[0xd000_2000, 900]), true));
        stream.extend(subobject(14, &u32s(&[3]), false));
        stream.extend(subobject(15, &u32s(&[28, 10, 0, 0, 0, 0, 0, 0, 2]), false));
        stream.extend(subobject(16, &u32s(&[40]), false));
        stream.extend(subobject(17, &u32s(&[1, 0]), false));
        stream.extend(subobject(9, &u32s(&[0xffff_ffff]), false));
        stream.extend(subobject(12, &longs(&[0xd000_3000, 4]), true));
        let mut blend = vec![0u32; 82];
        (blend[0], blend[2]) = (1, 1);
        stream.extend(subobject(8, &u32s(&blend), false));
        stream.extend(subobject(10, &u32s(&[3, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1]), false));
        stream.extend(subobject(13, &u32s(&[2]), false));
        let parsed = parse(&stream).unwrap();
        assert_eq!(
            parsed.shaders,
            vec![
                (Stage::Vertex, Bytecode { code: 0xd000_1000, size: 700 }),
                (Stage::Pixel, Bytecode { code: 0xd000_2000, size: 900 }),
            ]
        );
        assert_eq!(parsed.state.topology_type, 3);
        assert_eq!(parsed.state.target_formats, vec![28, 10]);
        assert_eq!(parsed.state.depth_format, 40);
        assert_eq!(parsed.state.sample_count, 1);
        assert_eq!(parsed.state.sample_mask, Some(0xffff_ffff));
        assert_eq!(parsed.state.input_layout, Some((0xd000_3000, 4)));
        assert_eq!(parsed.state.blend.as_deref(), Some(&blend[..]));
        assert_eq!(parsed.state.rasterizer, Some(vec![3, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1]), "all eleven words");
        assert_eq!(parsed.state.strip_cut, 2);
        assert_eq!(parsed.skipped, vec![0]);
    }

    #[test]
    fn the_plain_description_holds_the_same_state() {
        let mut desc = [0u8; PLAIN_BYTES];
        let mut put = |at: usize, value: u32| desc[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(0x08, 0xd000_1000);
        put(0x10, 700);
        put(0x18, 0xd000_2000);
        put(0x20, 900);
        put(0x78 + 8, 1);
        put(0x1c0, 0xffff);
        put(0x1c4 + 4, 2);
        put(0x1f0, 1);
        put(0x228, 0xd000_3000);
        put(0x230, 4);
        put(0x238, 1);
        put(0x23c, 3);
        put(0x240, 2);
        put(0x244, 28);
        put(0x248, 10);
        put(0x264, 40);
        put(0x268, 1);
        let parsed = parse_plain(&desc);
        assert_eq!(parsed.shaders.len(), 2);
        assert_eq!(parsed.shaders[1], (Stage::Pixel, Bytecode { code: 0xd000_2000, size: 900 }));
        let state = parsed.state;
        assert_eq!(state.target_formats, vec![28, 10]);
        assert_eq!((state.depth_format, state.sample_count, state.topology_type, state.strip_cut), (40, 1, 3, 1));
        assert_eq!(state.input_layout, Some((0xd000_3000, 4)));
        assert_eq!(state.rasterizer.as_ref().map(|r| (r.len(), r[1])), Some((11, 2)));
        assert_eq!(state.depth_stencil.as_ref().map(|d| (d.len(), d[0])), Some((13, 1)));
        assert_eq!(state.blend.as_ref().map(|b| (b.len(), b[2])), Some((82, 1)));
        assert!(crate::pipeline::state::host_state(&state).is_ok(), "the host takes words of these sizes");
    }

    #[test]
    fn the_console_numbers_mesh_shaders_24() {
        let stream = subobject(24, &longs(&[0xd000_0000, 64]), true);
        assert_eq!(parse(&stream).unwrap().shaders[0].0, Stage::Mesh);
    }

    #[test]
    fn an_unknown_or_cut_subobject_stops_the_parse_by_name() {
        let mut stream = subobject(14, &u32s(&[3]), false);
        stream.extend(u32s(&[77, 0]));
        assert_eq!(parse(&stream), Err(StreamError::UnknownType { kind: 77, at: 8 }));
        let cut = &subobject(8, &[], false)[..100];
        assert_eq!(parse(cut), Err(StreamError::Truncated { kind: 8, at: 0 }));
        assert_eq!(parse(&[]), Ok(Parsed::default()));
    }
}
