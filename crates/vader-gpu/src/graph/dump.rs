//! The first frames' steps, in words, a bounded number of lines.
//!
//! Forced by the title: which calls its first screens make is not known by
//! name, so the first run on Windows has to say. A step is said in full
//! while the frame is one of the first, and after that the first time its
//! shape is met (the pipeline, the topology, the targets, how it is drawn);
//! [`MOST`] lines end it.

use std::collections::BTreeSet;

use super::replay::{Draw, DrawCall, RootArg, RootArgs, Step};
use crate::command::TargetView;

/// Lines in all.
const MOST: usize = 600;
/// Frames of which every step is said.
const WHOLE_FRAMES: u64 = 12;

#[derive(Default)]
pub struct Dump {
    lines: usize,
    shapes: BTreeSet<String>,
}

fn target(view: &TargetView) -> String {
    let d = view.resource.desc();
    format!("{}x{} f{} as {} mip {} slice {} flags {:#x}", d.width, d.height, d.format, view.format, view.mip, view.slice, d.flags)
}

fn draw_shape(draw: &Draw) -> String {
    let colors: Vec<String> = draw.colors.iter().map(|c| c.as_ref().map_or("none".to_owned(), target)).collect();
    let call = match draw.call {
        DrawCall::Plain { .. } => "plain",
        DrawCall::Indexed { .. } => "indexed",
    };
    format!(
        "draw {call}, topology {}, [{}], colour [{}], depth {}",
        draw.topology,
        draw.pipeline.name(),
        colors.join("; "),
        draw.depth.as_ref().map_or("none".to_owned(), target)
    )
}

fn roots(root: &RootArgs) -> String {
    let each = root.0.iter().map(|(slot, arg)| match arg {
        RootArg::Table(handle) => format!("{slot}: table {handle:#x}"),
        RootArg::Constants(words) => format!("{slot}: {} constants {:x?}", words.len(), &words[..words.len().min(4)]),
        RootArg::View(kind, address) => format!("{slot}: {kind:?} view {address:#x}"),
    });
    each.collect::<Vec<_>>().join(", ")
}

/// What a step is, apart from its numbers.
pub fn shape(step: &Step) -> String {
    match step {
        Step::Draw(draw) => draw_shape(draw),
        Step::Dispatch(d) => format!("dispatch [{}], counted in {}", d.pipeline.name(), if d.threads { "threads" } else { "groups" }),
        Step::ClearColor { target: view, .. } => format!("clear colour {}", target(view)),
        Step::ClearDepth { target: view, flags, .. } => format!("clear depth {} flags {flags}", target(view)),
        Step::CopyMemory { .. } => "copy of memory".to_owned(),
        Step::Wait { wide, comparison, .. } => format!("wait wide {wide} comparison {comparison}"),
        Step::Write { wide, what, .. } => format!("write wide {wide} {:?}", std::mem::discriminant(what)),
    }
}

/// A step with its numbers.
pub fn text(step: &Step) -> String {
    match step {
        Step::Draw(draw) => {
            let vertex: Vec<String> = draw
                .vertex
                .iter()
                .enumerate()
                .filter_map(|(i, v)| v.map(|v| format!("{i}: {:#x}+{} stride {}", v.address, v.size, v.stride)))
                .collect();
            format!(
                "{}; {:?}; viewports {:?}; scissors {:?}; blend {:?}; stencil {}; sample mask {:#x}; depth bounds {:?}; \
                 roots [{}]; vertex [{}]; index {:?}; heaps {} {}",
                draw_shape(draw),
                draw.call,
                draw.viewports,
                draw.scissors,
                draw.blend_factor,
                draw.stencil_ref,
                draw.sample_mask,
                draw.depth_bounds,
                roots(&draw.root),
                vertex.join(", "),
                draw.index,
                draw.views.as_ref().map_or("no views".to_owned(), |h| format!("views {:#x} ({})", h.start(), h.count())),
                draw.samplers.as_ref().map_or("no samplers".to_owned(), |h| format!("samplers {:#x} ({})", h.start(), h.count())),
            )
        }
        Step::Dispatch(d) => format!("{} {:?}; roots [{}]", shape(step), d.count, roots(&d.root)),
        Step::ClearColor { color, rects, .. } => format!("{} to {color:?}, {} rects", shape(step), rects.len()),
        Step::ClearDepth { depth, stencil, rects, .. } => {
            format!("{} to {depth} and {stencil}, {} rects", shape(step), rects.len())
        }
        Step::CopyMemory { to, from, len } => format!("{} {len} bytes from {from:#x} to {to:#x}", shape(step)),
        Step::Wait { address, reference, .. } => format!("{} at {address:#x} for {reference}", shape(step)),
        Step::Write { address, what, .. } => format!("{} at {address:#x}: {what:?}", shape(step)),
    }
}

impl Dump {
    /// The line to say of `step` in frame `frame`, if any.
    pub fn line(&mut self, frame: u64, step: &Step) -> Option<String> {
        if self.lines >= MOST {
            return None;
        }
        let new = self.shapes.insert(shape(step));
        if frame >= WHOLE_FRAMES && !new {
            return None;
        }
        self.lines += 1;
        Some(text(step))
    }

    /// Whether the lines have run out.
    pub fn ended(&self) -> bool {
        self.lines >= MOST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(address: u64) -> Step {
        Step::Wait { address, comparison: 7, reference: 1, wide: true }
    }

    #[test]
    fn first_frames_are_said_whole_and_later_ones_by_their_new_shapes() {
        let mut dump = Dump::default();
        assert!(dump.line(0, &wait(0x1000)).unwrap().contains("0x1000"));
        assert!(dump.line(WHOLE_FRAMES - 1, &wait(0x2000)).is_some());
        assert_eq!(dump.line(WHOLE_FRAMES, &wait(0x3000)), None, "a known shape");
        let other = Step::Wait { address: 0, comparison: 3, reference: 1, wide: true };
        assert!(dump.line(5000, &other).is_some(), "a new shape");
    }

    #[test]
    fn the_lines_end() {
        let mut dump = Dump::default();
        for i in 0..MOST as u64 {
            assert!(dump.line(0, &wait(i)).is_some());
        }
        assert!(dump.ended());
        assert_eq!(dump.line(0, &wait(1)), None);
    }
}
