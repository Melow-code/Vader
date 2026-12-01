//! A recording, replayed: the title's state calls folded into what each
//! draw needs.
//!
//! Forced by the title: it sets state piecemeal (a root constant here, a
//! vertex buffer there) and a draw uses whatever is set at that moment.
//! The host needs the whole of it at each draw, in its own terms. So the
//! replay walks the commands once, keeps the state the title set, and
//! gives the card [`Step`]s that stand alone.
//!
//! A draw recorded after a call we do not serve is dropped, by name: what
//! that call would have done (a copy, a dispatch that fills a texture) is
//! missing, and a draw from incomplete state is a wrong picture. Waits
//! and writes are kept either way: they are the title's
//! protocol with its queues, and dropping one would hang it.

use std::collections::BTreeMap;

use crate::abi::layout::{IndexView, Rect, VertexView, Viewport};
use crate::abi::object::Ref;
use crate::census;
use crate::command::{Bind, Command, Recording, RootView, TargetView, Written};
use crate::descriptor::Heap;
use crate::pipeline::Pipeline;

/// One root argument as the title set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootArg {
    Table(u64),
    Constants(Vec<u32>),
    View(RootView, u64),
}

/// The root arguments of one bind point, by root parameter index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootArgs(pub BTreeMap<u32, RootArg>);

impl RootArgs {
    fn set_constants(&mut self, slot: u32, offset: u32, values: &[u32]) {
        let entry = self.0.entry(slot).or_insert_with(|| RootArg::Constants(Vec::new()));
        if !matches!(entry, RootArg::Constants(_)) {
            *entry = RootArg::Constants(Vec::new());
        }
        let RootArg::Constants(words) = entry else { unreachable!("just made constants") };
        let end = offset as usize + values.len();
        if words.len() < end {
            words.resize(end, 0);
        }
        words[offset as usize..end].copy_from_slice(values);
    }
}

/// Everything a draw uses, as it stood when the draw was recorded.
#[derive(Debug, Clone)]
pub struct Draw {
    pub pipeline: Ref<Pipeline>,
    pub views: Option<Ref<Heap>>,
    pub samplers: Option<Ref<Heap>>,
    pub root: RootArgs,
    pub topology: u32,
    pub viewports: Vec<Viewport>,
    pub scissors: Vec<Rect>,
    pub blend_factor: [f32; 4],
    pub stencil_ref: u32,
    pub depth_bounds: [f32; 2],
    pub sample_mask: u64,
    pub index: Option<IndexView>,
    pub vertex: Vec<Option<VertexView>>,
    pub colors: Vec<Option<TargetView>>,
    pub depth: Option<TargetView>,
    pub call: DrawCall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawCall {
    Plain { vertices: u32, instances: u32, first_vertex: u32, first_instance: u32 },
    Indexed { indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32 },
}

/// Everything a dispatch uses, as it stood when it was recorded.
#[derive(Debug, Clone)]
pub struct Dispatch {
    pub pipeline: Ref<Pipeline>,
    pub root: RootArgs,
    pub count: [u32; 3],
    /// The count is of threads, not of groups.
    pub threads: bool,
}

#[derive(Debug, Clone)]
pub enum Step {
    Draw(Box<Draw>),
    Dispatch(Box<Dispatch>),
    ClearColor { target: TargetView, color: [f32; 4], rects: Vec<Rect> },
    ClearDepth { target: TargetView, flags: u32, depth: f32, stencil: u8, rects: Vec<Rect> },
    CopyMemory { to: u64, from: u64, len: u64 },
    Wait { address: u64, comparison: u32, reference: u64, wide: bool },
    Write { address: u64, what: Written, wide: bool },
}

/// Why a draw of a recording was not given to the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Dropped {
    #[error("no pipeline was set")]
    NoPipeline,
    #[error("it follows a call we do not serve ({} slot {slot})", kind.name())]
    AfterUnserved { kind: census::Kind, slot: usize },
}

#[derive(Debug, Default)]
pub struct Replay {
    pub steps: Vec<Step>,
    pub dropped: Vec<Dropped>,
}

#[derive(Default)]
struct State {
    pipeline: Option<Ref<Pipeline>>,
    views: Option<Ref<Heap>>,
    samplers: Option<Ref<Heap>>,
    graphics: RootArgs,
    compute: RootArgs,
    topology: u32,
    viewports: Vec<Viewport>,
    scissors: Vec<Rect>,
    blend_factor: [f32; 4],
    stencil_ref: u32,
    depth_bounds: [f32; 2],
    sample_mask: u64,
    index: Option<IndexView>,
    vertex: Vec<Option<VertexView>>,
    colors: Vec<Option<TargetView>>,
    depth: Option<TargetView>,
    unserved: Option<(census::Kind, usize)>,
}

impl State {
    fn root(&mut self, bind: Bind) -> &mut RootArgs {
        match bind {
            Bind::Graphics => &mut self.graphics,
            Bind::Compute => &mut self.compute,
        }
    }

    fn dispatch(&self, count: [u32; 3], threads: bool) -> Result<Step, Dropped> {
        if let Some((kind, slot)) = self.unserved {
            return Err(Dropped::AfterUnserved { kind, slot });
        }
        let pipeline = self.pipeline.clone().ok_or(Dropped::NoPipeline)?;
        Ok(Step::Dispatch(Box::new(Dispatch { pipeline, root: self.compute.clone(), count, threads })))
    }

    fn draw(&self, call: DrawCall) -> Result<Step, Dropped> {
        if let Some((kind, slot)) = self.unserved {
            return Err(Dropped::AfterUnserved { kind, slot });
        }
        let pipeline = self.pipeline.clone().ok_or(Dropped::NoPipeline)?;
        Ok(Step::Draw(Box::new(Draw {
            pipeline,
            views: self.views.clone(),
            samplers: self.samplers.clone(),
            root: self.graphics.clone(),
            topology: self.topology,
            viewports: self.viewports.clone(),
            scissors: self.scissors.clone(),
            blend_factor: self.blend_factor,
            stencil_ref: self.stencil_ref,
            depth_bounds: self.depth_bounds,
            sample_mask: self.sample_mask,
            index: self.index,
            vertex: self.vertex.clone(),
            colors: self.colors.clone(),
            depth: self.depth.clone(),
            call,
        })))
    }
}

/// Replays `recording` from the state a reset list starts in.
pub fn replay(recording: &Recording) -> Replay {
    let mut state = State {
        blend_factor: [1.0; 4],
        depth_bounds: [0.0, 1.0],
        sample_mask: u64::MAX,
        ..State::default()
    };
    let mut out = Replay::default();
    for command in recording.commands() {
        let drawn = match command {
            Command::SetPipeline(pipeline) => {
                state.pipeline.clone_from(pipeline);
                // A graphics pipeline brings its own sample mask: the one
                // set by call lasts until then (`victory-gpu`'s
                // `graphics_pipeline_set`).
                if pipeline.as_ref().is_some_and(|p| !p.is_compute()) {
                    state.sample_mask = u64::MAX;
                }
                continue;
            }
            Command::SetHeaps { views, samplers } => {
                state.views.clone_from(views);
                state.samplers.clone_from(samplers);
                continue;
            }
            Command::RootTable { bind, slot, handle } => {
                state.root(*bind).0.insert(*slot, RootArg::Table(*handle));
                continue;
            }
            Command::RootConstants { bind, slot, offset, values } => {
                state.root(*bind).set_constants(*slot, *offset, values);
                continue;
            }
            Command::RootView { bind, slot, kind, address } => {
                state.root(*bind).0.insert(*slot, RootArg::View(*kind, *address));
                continue;
            }
            Command::Topology(topology) => {
                state.topology = *topology;
                continue;
            }
            Command::Viewports(viewports) => {
                state.viewports.clone_from(viewports);
                continue;
            }
            Command::Scissors(scissors) => {
                state.scissors.clone_from(scissors);
                continue;
            }
            Command::BlendFactor(factor) => {
                state.blend_factor = *factor;
                continue;
            }
            Command::StencilRef(reference) => {
                state.stencil_ref = *reference;
                continue;
            }
            Command::DepthBounds { min, max } => {
                state.depth_bounds = [*min, *max];
                continue;
            }
            Command::SampleMask(mask) => {
                state.sample_mask = *mask;
                continue;
            }
            Command::IndexBuffer(view) => {
                state.index = *view;
                continue;
            }
            Command::VertexBuffers { start, views } => {
                let end = *start as usize + views.len();
                if state.vertex.len() < end {
                    state.vertex.resize(end, None);
                }
                for (slot, view) in state.vertex[*start as usize..end].iter_mut().zip(views) {
                    *slot = (view.address != 0).then_some(*view);
                }
                continue;
            }
            Command::Targets { colors, depth } => {
                state.colors.clone_from(colors);
                state.depth.clone_from(depth);
                continue;
            }
            Command::Unserved { kind, slot } => {
                state.unserved.get_or_insert((*kind, *slot));
                continue;
            }
            Command::ClearColor { target, color, rects } => {
                Ok(Step::ClearColor { target: target.clone(), color: *color, rects: rects.clone() })
            }
            Command::ClearDepth { target, flags, depth, stencil, rects } => Ok(Step::ClearDepth {
                target: target.clone(),
                flags: *flags,
                depth: *depth,
                stencil: *stencil,
                rects: rects.clone(),
            }),
            Command::CopyMemory { to, from, len } => Ok(Step::CopyMemory { to: *to, from: *from, len: *len }),
            Command::WaitValue { address, comparison, reference, wide } => {
                Ok(Step::Wait { address: *address, comparison: *comparison, reference: *reference, wide: *wide })
            }
            Command::WriteValue { address, what, wide } => {
                Ok(Step::Write { address: *address, what: *what, wide: *wide })
            }
            Command::Dispatch { count, threads } => state.dispatch(*count, *threads),
            Command::Draw { vertices, instances, first_vertex, first_instance } => state.draw(DrawCall::Plain {
                vertices: *vertices,
                instances: *instances,
                first_vertex: *first_vertex,
                first_instance: *first_instance,
            }),
            Command::DrawIndexed { indices, instances, first_index, base_vertex, first_instance } => {
                state.draw(DrawCall::Indexed {
                    indices: *indices,
                    instances: *instances,
                    first_index: *first_index,
                    base_vertex: *base_vertex,
                    first_instance: *first_instance,
                })
            }
        };
        match drawn {
            Ok(step) => out.steps.push(step),
            Err(why) => out.dropped.push(why),
        }
    }
    out
}

#[cfg(test)]
mod tests;
