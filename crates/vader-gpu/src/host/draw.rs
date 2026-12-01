//! One of the title's draws, recorded on a host list.
//!
//! Forced by the title: a draw uses whatever state stands when it is made,
//! described for the console. [`crate::graph::replay`] has folded that into
//! one [`Draw`]; here each part becomes the host's: the pipeline, the
//! targets, the tables and user data, the vertices and indices. Everything
//! that can fail is done before the first command of the draw itself, so a
//! refused draw leaves nothing half set. A refusal is a reason with names
//! and shapes ([`crate::census::reasons`]), and the draw is dropped.

use super::bind::{self, Heaps, Work};
use super::pipeline::{self, Variant};
use super::uploads::Uploads;
use super::{d3d, textures};
use crate::abi::layout::Rect;
use crate::census::reasons;
use crate::command::RootView;
use crate::graph::barrier::{self, Need};
use crate::graph::geometry::{self, Form};
use crate::graph::{Draw, DrawCall, RootArg, RootArgs};
use crate::memory::{Span, title};
use crate::pipeline::layout::{self, Param};
use crate::pipeline::{Translated, state};

/// The longest range copied for a root view: it has an address and no end.
const ROOT_CONSTANTS: u64 = 64 << 10;
const ROOT_BUFFER: u64 = 1 << 20;

/// The parts of the host a draw needs.
pub struct Parts<'a> {
    pub gpu: &'static d3d::Gpu,
    pub heaps: &'a mut Heaps,
    pub uploads: &'a mut Uploads,
    pub colors: &'a d3d::TargetViews,
    pub depths: &'a d3d::TargetViews,
    /// Textures a refused dispatch was to write, by serial.
    pub stale: &'a mut Stale,
}

/// Textures whose bytes are missing, because the dispatch that was to write
/// them was refused: a draw that reads one is refused too, and others are
/// not.
pub type Stale = std::collections::HashSet<u64>;

/// What the draw's vertices come to on the host.
struct Vertices {
    buffers: Vec<(u32, u64, u32, u32)>,
    /// Address, bytes, index size and count.
    indices: Option<(u64, u32, u32, u32)>,
}

impl Parts<'_> {
    /// Records `draw`, or says why it is dropped.
    pub fn draw(&mut self, work: &mut Work<'_>, draw: &Draw) -> Result<(), String> {
        let form = geometry::form(draw.topology).ok_or_else(|| format!("topology {}", draw.topology))?;
        if !whole_quad(draw.sample_mask) {
            return Err(format!("a sample mask that leaves pixels out ({:#018x})", draw.sample_mask));
        }
        let title_state = draw.pipeline.state().ok_or("a compute pipeline is set")?;
        let host_state = state::host_state(title_state).map_err(|e| format!("{}: {e}", draw.pipeline.name()))?;
        let variant = Variant {
            rectangles: form == Form::Rectangles,
            kind: if host_state.topology_type == 0 { form.kind() } else { host_state.topology_type },
        };
        let made = pipeline::graphics(self.gpu, &draw.pipeline, variant).map_err(|why| why.to_string())?;
        let translated = draw.pipeline.translated()?;
        let named = |why: String| format!("{}: {why}", draw.pipeline.name());

        let mut uses: Vec<(u64, Need)> = Vec::new();
        let vertices = self.vertices(work, draw, form).map_err(named)?;
        let words = self.user_data(work, &draw.root, translated, &mut uses).map_err(named)?;
        let views = self.root_views(work, &draw.root, translated).map_err(named)?;
        let mut colors = Vec::with_capacity(draw.colors.len());
        for target in &draw.colors {
            let Some(target) = target else {
                colors.push(None);
                continue;
            };
            colors.push(Some((textures::target(self.gpu, target, false).map_err(named)?, target)));
            uses.push((work.hold(&target.resource), Need::Target));
        }
        // A pipeline that neither tests nor writes depth, or names no format
        // of it, needs none bound.
        let depth = draw.depth.as_ref().filter(|_| host_state.uses_depth() && host_state.depth_format != 0);
        let depth = match depth {
            Some(target) => {
                uses.push((work.hold(&target.resource), Need::Depth));
                Some((textures::target(self.gpu, target, true).map_err(named)?, target))
            }
            None => None,
        };
        let joined = barrier::joined(&uses).map_err(|e| named(e.to_string()))?;
        if joined.iter().any(|(serial, need)| *need == Need::Read && self.stale.contains(serial)) {
            return Err(named("it reads a texture that a refused dispatch was to write".to_owned()));
        }
        for (serial, _) in joined.iter().filter(|(_, need)| *need == Need::Target) {
            self.stale.remove(serial);
        }

        // From here on nothing fails.
        let textures: Vec<(&d3d::Texture, Need)> = joined
            .iter()
            .filter_map(|&(serial, need)| Some((textures::of(self.gpu, work.kept(serial)?).ok()?, need)))
            .collect();
        let list = work.recorder;
        list.needs(&textures);
        let colors: Vec<d3d::TargetHandle> = colors
            .iter()
            .enumerate()
            .map(|(i, color)| match color {
                Some(((texture, format), view)) => {
                    self.gpu.target_view(self.colors, Some(texture), *format, view.mip, view.slice)
                }
                // No target there: the shader's output goes nowhere.
                None => {
                    let format = host_state.targets.get(i).copied().filter(|&f| f != 0).unwrap_or(28);
                    self.gpu.target_view(self.colors, None, format, 0, 0)
                }
            })
            .collect();
        let depth = depth.map(|((texture, format), view)| self.gpu.depth_view(self.depths, texture, format, view.mip, view.slice));
        list.set_targets(&colors, depth);
        list.set_pipeline(&made);
        let scissors = scissors(draw);
        list.set_fixed(&d3d::Fixed {
            viewports: &draw.viewports,
            scissors: &scissors,
            blend_factor: draw.blend_factor,
            stencil_ref: draw.stencil_ref,
            topology: form.topology(),
        });
        for (param, words) in &words {
            list.graphics_constants(*param, words);
        }
        for &(param, kind, address) in &views {
            list.graphics_view(param, kind, address);
        }
        for &(slot, address, bytes, stride) in &vertices.buffers {
            list.set_vertices(slot, address, bytes, stride);
        }
        issue(list, draw.call, vertices.indices);
        work.counts.draws += 1;
        Ok(())
    }

    /// The bytes of the draw's vertices and indices, copied for it.
    fn vertices(&mut self, work: &mut Work<'_>, draw: &Draw, form: Form) -> Result<Vertices, String> {
        let state = draw.pipeline.state().ok_or("no state")?;
        let cut = match state.strip_cut {
            1 => Some(0xffff),
            2 => Some(u32::MAX),
            _ => None,
        };
        let (read, instances) = match draw.call {
            DrawCall::Plain { instances, first_instance, .. } => (None, u64::from(first_instance) + u64::from(instances)),
            DrawCall::Indexed { indices, instances, first_index, first_instance, .. } => {
                let (span, size) =
                    geometry::index_bytes(draw.index.as_ref(), first_index, indices).map_err(|e| e.to_string())?;
                let bytes = title::read_vec(span).map_err(|_| "its indices are not in mapped memory".to_owned())?;
                (Some((bytes, size)), u64::from(first_instance) + u64::from(instances))
            }
        };
        let named: Vec<u32> = read.as_ref().map_or_else(Vec::new, |(bytes, size)| geometry::indices(bytes, *size));
        let end = geometry::vertex_end(draw.call, &named, cut);
        let spans = geometry::vertex_bytes(draw.pipeline.input(), &draw.vertex, end, instances).map_err(|e| e.to_string())?;
        let mut buffers = Vec::with_capacity(spans.len());
        for (slot, span, stride) in spans {
            if span.is_empty() {
                continue;
            }
            let place = bind::bytes(self.gpu, self.uploads, work, span, 16)?;
            buffers.push((slot, place.address(), span.len as u32, stride));
        }
        // Forms the host lacks: the same vertices through indices of ours.
        let count = match draw.call {
            DrawCall::Plain { vertices, .. } => vertices,
            DrawCall::Indexed { indices, .. } => indices,
        };
        let (bytes, size, count) = match (form.order(count), read) {
            (Some(order), read) => {
                let through = |i: &u32| if read.is_some() { named.get(*i as usize).copied().unwrap_or(0) } else { *i };
                let bytes: Vec<u8> = order.iter().map(through).flat_map(u32::to_le_bytes).collect();
                (bytes, 4, order.len() as u32)
            }
            (None, Some((bytes, size))) => (bytes, size, count),
            (None, None) => return Ok(Vertices { buffers, indices: None }),
        };
        if bytes.is_empty() {
            return Ok(Vertices { buffers, indices: Some((0, 0, size, 0)) });
        }
        let (place, ()) = self.uploads.put(self.gpu, bytes.len() as u64, 16, work.serial, work.completed, |out| {
            out.copy_from_slice(&bytes);
            Ok(())
        })?;
        Ok(Vertices { buffers, indices: Some((place.address(), bytes.len() as u32, size, count)) })
    }

    /// The user data of each stage, by root parameter of the host's.
    pub(super) fn user_data(
        &mut self,
        work: &mut Work<'_>,
        root: &RootArgs,
        translated: &Translated,
        uses: &mut Vec<(u64, Need)>,
    ) -> Result<Vec<(u32, Vec<u32>)>, String> {
        let mut out = Vec::new();
        for (shader, tables) in translated.stages.iter().zip(&translated.tables) {
            let mut placed = Vec::with_capacity(tables.len());
            for table in tables {
                let Some(&RootArg::Table(handle)) = root.0.get(&u32::from(table.slot)) else {
                    return Err(format!("root parameter {} is a table the title did not set", table.slot));
                };
                placed.push((table.slot, self.heaps.row(self.gpu, self.uploads, work, table, handle, uses)?));
            }
            let words = layout::user_data(shader, root, &placed).map_err(|e| e.to_string())?;
            let param = translated.layout.params.iter().position(|p| matches!(p, Param::UserData(s, _) if *s == shader.stage));
            if let Some(param) = param {
                out.push((param as u32, words));
            }
        }
        Ok(out)
    }

    /// The root views, each a copy of what it names.
    pub(super) fn root_views(
        &mut self,
        work: &mut Work<'_>,
        root: &RootArgs,
        translated: &Translated,
    ) -> Result<Vec<(u32, RootView, u64)>, String> {
        let mut out = Vec::new();
        for (param, kind, index) in translated.layout.params.iter().enumerate().filter_map(|(i, p)| match *p {
            Param::View(kind, index) => Some((i as u32, kind, index)),
            Param::UserData(..) => None,
        }) {
            let Some(&RootArg::View(_, address)) = root.0.get(&u32::from(index)) else {
                return Err(format!("root parameter {index} is a {kind:?} view the title did not set"));
            };
            let most = match kind {
                RootView::Constants => ROOT_CONSTANTS,
                RootView::Shader => ROOT_BUFFER,
                RootView::Unordered => return Err(root_write(index, address)),
            };
            let bytes = title::read_prefix(Span::new(address, most));
            if bytes.is_empty() {
                return Err(format!("root parameter {index}: the view's memory is not mapped"));
            }
            if kind == RootView::Shader && bytes.len() as u64 == most {
                reasons::noted("a root read view", &format!("only its first {most} bytes are copied (it has no size)"));
            }
            let (place, ()) = self.uploads.put(self.gpu, bytes.len() as u64, 256, work.serial, work.completed, |out| {
                out.copy_from_slice(&bytes);
                Ok(())
            })?;
            work.counts.buffer_bytes += bytes.len() as u64;
            out.push((param, kind, place.address()));
        }
        Ok(out)
    }
}

/// Why a root write view is refused: its pages, or that nothing writes
/// buffers yet.
fn root_write(index: u8, address: u64) -> String {
    match crate::memory::card_write_refused(Span::new(address, 4)) {
        Some(_) => format!("root parameter {index}: a card write to pages the title asked for as read-only for the card"),
        None => format!("root parameter {index} is a write view of a buffer: buffers both processors write are not written"),
    }
}

/// Whether a console sample mask keeps every pixel of a quad: sample 0 of
/// each, sixteen bits a pixel.
fn whole_quad(mask: u64) -> bool {
    (0..4).all(|pixel| mask >> (16 * pixel) & 1 != 0)
}

/// The draw's scissors; without any, each viewport's own rectangle (said
/// once: PC draws nothing then).
fn scissors(draw: &Draw) -> Vec<Rect> {
    if !draw.scissors.is_empty() {
        return draw.scissors.clone();
    }
    reasons::noted("a draw without a scissor", "its viewports are taken");
    let edge = |v: f32| v.clamp(-32768.0, 32767.0) as i32;
    draw.viewports
        .iter()
        .map(|v| Rect { left: edge(v.x), top: edge(v.y), right: edge(v.x + v.width), bottom: edge(v.y + v.height) })
        .collect()
}

fn issue(list: &d3d::Recorder, call: DrawCall, indices: Option<(u64, u32, u32, u32)>) {
    match (call, indices) {
        (DrawCall::Plain { vertices, instances, first_vertex, first_instance }, None) => {
            list.draw(vertices, instances, first_vertex, first_instance);
        }
        (call, Some((address, bytes, size, count))) if count > 0 => {
            let (instances, base, first) = match call {
                DrawCall::Plain { instances, first_vertex, first_instance, .. } => {
                    (instances, first_vertex as i32, first_instance)
                }
                DrawCall::Indexed { instances, base_vertex, first_instance, .. } => (instances, base_vertex, first_instance),
            };
            list.set_indices(address, bytes, size);
            list.draw_indexed(count, instances, base, first);
        }
        // Nothing to draw (a fan of two vertices).
        _ => {}
    }
}
