//! A draw's vertices in the host's terms: its topology, indices the host
//! lacks a topology for, and which bytes of title memory the draw reads.
//!
//! Forced by the title: the console has primitive types PC lacks
//! (`victory-gpu/src/draw.rs`: fans 6, rectangles 17, line loops 18, quads
//! 19, quad strips 20), and its vertex and index buffers are addresses of
//! memory that is often a ring far longer than what one draw reads. Types
//! the host lacks become lists of indices into the same vertices, so that
//! the vertex shader runs on the title's own vertices with the title's own
//! numbers. Rectangles are completed by a geometry stage instead
//! (`victory_shader::emit::rect_list_gs`), from the shader's outputs.

use super::replay::DrawCall;
use crate::abi::layout::{IndexView, VertexView};
use crate::memory::Span;
use crate::pipeline::{InputElement, state::pc_format};

/// What the title's topology is on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// PC's own, by number.
    Same(u32),
    /// Three corners a rectangle: triangles with a geometry stage.
    Rectangles,
    Fan,
    LineLoop,
    Quads,
    QuadStrip,
}

/// The form of a title topology; `None` for one nothing is known of.
pub fn form(topology: u32) -> Option<Form> {
    Some(match topology {
        1..=5 | 10..=13 => Form::Same(topology),
        6 => Form::Fan,
        17 => Form::Rectangles,
        18 => Form::LineLoop,
        19 => Form::Quads,
        20 => Form::QuadStrip,
        _ => return None,
    })
}

impl Form {
    /// The host topology it draws with.
    pub fn topology(self) -> u32 {
        match self {
            Form::Same(topology) => topology,
            Form::LineLoop => 2,
            _ => 4,
        }
    }

    /// The host's topology type (1 points, 2 lines, 3 triangles).
    pub fn kind(self) -> u32 {
        match self.topology() {
            1 => 1,
            2 | 3 | 10 | 11 => 2,
            _ => 3,
        }
    }

    /// For a form the host lacks: the order its `count` vertices are drawn
    /// in as a list.
    pub fn order(self, count: u32) -> Option<Vec<u32>> {
        let order = match self {
            Form::Same(_) | Form::Rectangles => return None,
            Form::Fan => (1..count.saturating_sub(1)).flat_map(|i| [0, i, i + 1]).collect(),
            Form::LineLoop if count < 2 => Vec::new(),
            Form::LineLoop => (0..count).flat_map(|i| [i, (i + 1) % count]).collect(),
            Form::Quads => (0..count / 4).flat_map(|q| [0, 1, 2, 0, 2, 3].map(|i| 4 * q + i)).collect(),
            Form::QuadStrip => {
                (0..(count / 2).saturating_sub(1)).flat_map(|q| [0, 1, 3, 0, 3, 2].map(|i| 2 * q + i)).collect()
            }
        };
        Some(order)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NoGeometry {
    #[error("an indexed draw without an index buffer")]
    NoIndices,
    #[error("index format {0} is neither 16 nor 32 bits")]
    IndexFormat(u32),
    #[error("indices {0} to {1} run past the index buffer's {2} bytes")]
    PastIndices(u32, u32, u32),
    #[error("vertex buffer slot {0}, which the pipeline reads, is not set")]
    NoBuffer(u32),
}

/// The bytes of the index buffer a draw reads, and the size of an index.
pub fn index_bytes(view: Option<&IndexView>, first: u32, count: u32) -> Result<(Span, u32), NoGeometry> {
    let view = view.ok_or(NoGeometry::NoIndices)?;
    let size = match view.format {
        57 => 2,
        42 => 4,
        other => return Err(NoGeometry::IndexFormat(other)),
    };
    let end = (u64::from(first) + u64::from(count)) * u64::from(size);
    if end > u64::from(view.size) {
        return Err(NoGeometry::PastIndices(first, count, view.size));
    }
    let at = view.address + u64::from(first) * u64::from(size);
    Ok((Span::new(at, u64::from(count) * u64::from(size)), size))
}

/// The indices in `bytes`, `size` bytes each.
pub fn indices(bytes: &[u8], size: u32) -> Vec<u32> {
    match size {
        2 => bytes.chunks_exact(2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))).collect(),
        _ => bytes.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect(),
    }
}

/// One past the last vertex the draw reads: for an indexed one, past the
/// largest index (strip cuts, which name no vertex, left out) and its base.
pub fn vertex_end(call: DrawCall, indices: &[u32], cut: Option<u32>) -> u64 {
    match call {
        DrawCall::Plain { vertices, first_vertex, .. } => u64::from(first_vertex) + u64::from(vertices),
        DrawCall::Indexed { base_vertex, .. } => {
            let largest = indices.iter().copied().filter(|&i| Some(i) != cut).max();
            largest.map_or(0, |i| (i64::from(i) + i64::from(base_vertex) + 1).max(0) as u64)
        }
    }
}

/// Where an element ends in its vertex, with the host's rule for elements
/// placed behind the one before (on the next multiple of their size, at
/// most four).
fn reaches(input: &[InputElement]) -> Vec<(u32, u64, bool, u32)> {
    let mut next = [0u64; 32];
    let mut out: Vec<(u32, u64, bool, u32)> = Vec::new();
    for e in input {
        let bytes = u64::from(crate::format::buffer_element(pc_format(e.format)).unwrap_or(16));
        let at = &mut next[(e.slot as usize).min(31)];
        let offset = if e.offset == u32::MAX { at.next_multiple_of(bytes.clamp(1, 4)) } else { u64::from(e.offset) };
        *at = offset + bytes;
        match out.iter_mut().find(|r| r.0 == e.slot) {
            Some(reach) => reach.1 = reach.1.max(*at),
            None => out.push((e.slot, *at, e.per_instance, e.step_rate.max(1))),
        }
    }
    out
}

/// The bytes of each vertex buffer a draw reads: slot, span, stride. The
/// span starts where the title's view does, so that the host's vertex
/// numbers are the title's.
pub fn vertex_bytes(
    input: &[InputElement],
    buffers: &[Option<VertexView>],
    vertices: u64,
    instances: u64,
) -> Result<Vec<(u32, Span, u32)>, NoGeometry> {
    let mut out = Vec::new();
    for (slot, reach, per_instance, step) in reaches(input) {
        let view = buffers.get(slot as usize).copied().flatten().ok_or(NoGeometry::NoBuffer(slot))?;
        let count = if per_instance { instances.div_ceil(u64::from(step)) } else { vertices };
        let stride = u64::from(view.stride);
        let end = if count == 0 { 0 } else { (count - 1) * stride + reach.max(stride) };
        out.push((slot, Span::new(view.address, end.min(u64::from(view.size))), view.stride));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_consoles_types_become_lists_of_the_same_vertices() {
        assert_eq!(form(5), Some(Form::Same(5)));
        assert_eq!(form(5).unwrap().order(9), None, "PC has strips");
        assert_eq!(Form::Fan.order(5), Some(vec![0, 1, 2, 0, 2, 3, 0, 3, 4]));
        assert_eq!(Form::Fan.order(2), Some(vec![]));
        assert_eq!(Form::Quads.order(8), Some(vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]));
        assert_eq!(Form::Quads.order(7).unwrap().len(), 6, "a quad cut short is not drawn");
        assert_eq!(Form::QuadStrip.order(6), Some(vec![0, 1, 3, 0, 3, 2, 2, 3, 5, 2, 5, 4]));
        assert_eq!(Form::LineLoop.order(3), Some(vec![0, 1, 1, 2, 2, 0]));
        assert_eq!((Form::LineLoop.topology(), Form::LineLoop.kind()), (2, 2));
        assert_eq!(form(17), Some(Form::Rectangles));
        assert_eq!((Form::Rectangles.topology(), Form::Rectangles.kind(), Form::Rectangles.order(3)), (4, 3, None));
        assert_eq!(form(7), None);
        assert_eq!((form(1).unwrap().kind(), form(3).unwrap().kind(), form(13).unwrap().kind()), (1, 2, 3));
    }

    #[test]
    fn an_indexed_draw_reads_its_indices_and_the_vertices_they_name() {
        let view = IndexView { address: 0x1000, size: 24, format: 57 };
        assert_eq!(index_bytes(Some(&view), 3, 6), Ok((Span::new(0x1006, 12), 2)));
        assert_eq!(index_bytes(Some(&view), 6, 7), Err(NoGeometry::PastIndices(6, 7, 24)));
        assert_eq!(index_bytes(None, 0, 1), Err(NoGeometry::NoIndices));
        let odd = IndexView { format: 62, ..view };
        assert_eq!(index_bytes(Some(&odd), 0, 1), Err(NoGeometry::IndexFormat(62)));
        assert_eq!(indices(&[1, 0, 0xff, 0xff], 2), vec![1, 0xffff]);
        assert_eq!(indices(&[1, 0, 2, 0], 4), vec![0x2_0001]);
        let call = DrawCall::Indexed { indices: 4, instances: 1, first_index: 0, base_vertex: -2, first_instance: 0 };
        assert_eq!(vertex_end(call, &[5, 9, 0xffff], Some(0xffff)), 8);
        assert_eq!(vertex_end(call, &[5, 9, 0xffff], None), 0xffff - 1);
        let plain = DrawCall::Plain { vertices: 6, instances: 1, first_vertex: 10, first_instance: 0 };
        assert_eq!(vertex_end(plain, &[], None), 16);
    }

    fn element(format: u32, slot: u32, offset: u32, per_instance: bool) -> InputElement {
        InputElement { semantic: "A".to_owned(), index: 0, format, slot, offset, per_instance, step_rate: 1 }
    }

    #[test]
    fn a_draw_reads_its_buffers_up_to_its_last_vertex() {
        let input = [
            element(16, 0, 0, false),
            element(28, 0, u32::MAX, false),
            element(2, 1, 0, true),
        ];
        let buffers = [
            Some(VertexView { address: 0x1_0000, size: 1 << 20, stride: 12 }),
            Some(VertexView { address: 0x9_0000, size: 40, stride: 16 }),
        ];
        let read = vertex_bytes(&input, &buffers, 6, 100).unwrap();
        assert_eq!(read[0], (0, Span::new(0x1_0000, 72), 12));
        assert_eq!(read[1], (1, Span::new(0x9_0000, 40), 16), "clipped to the view");
        assert_eq!(vertex_bytes(&input, &buffers[..1], 6, 1), Err(NoGeometry::NoBuffer(1)));
        // One vertex for all: no stride, the element's own bytes.
        let same = [Some(VertexView { address: 0x100, size: 64, stride: 0 })];
        assert_eq!(vertex_bytes(&input[..2], &same, 6, 1).unwrap()[0].1.len, 12);
    }
}
