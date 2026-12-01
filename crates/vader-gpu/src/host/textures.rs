//! The host's textures for the title's, and bringing them up to date.
//!
//! Forced by the title: it fills a texture in its own memory and names it
//! in a draw; the card's copy is made and filled at the submission that
//! names it ([`Resource::release`] says what of it changed). A target has
//! no bytes in title memory and is only made.

use std::sync::OnceLock;

use super::{Work, d3d, uploads::Uploads};
use crate::abi::object::Ref;
use crate::command::TargetView;
use crate::format;
use crate::graph::barrier::Need;
use crate::memory::class::Owner;
use crate::memory::title;
use crate::pipeline::state::pc_format;
use crate::resource::{Resource, upload};

/// The card's side of a resource: its texture, made on first use, with the
/// reason kept when it cannot be made.
#[derive(Default)]
pub struct ResourceSlot {
    texture: OnceLock<Result<d3d::Texture, String>>,
}

fn shape(resource: &Resource) -> Result<d3d::Shape, String> {
    const TARGET: u32 = 1;
    const DEPTH: u32 = 2;
    const UNORDERED: u32 = 4;
    let desc = resource.desc();
    let text = || format!("{}x{}x{} format {} dimension {}", desc.width, desc.height, desc.depth_or_array_size, desc.format, desc.dimension);
    resource.usable().map_err(str::to_owned)?;
    if !(2..=4).contains(&desc.dimension) {
        return Err(format!("{} is used as a texture", text()));
    }
    if desc.sample_count > 1 {
        return Err(format!("{}: {} samples a texel", text(), desc.sample_count));
    }
    if !(1..=115).contains(&desc.format) {
        return Err(format!("{}: the host has no such format", text()));
    }
    let width = u32::try_from(desc.width).map_err(|_| text())?;
    let depth_levels = if desc.dimension == 4 { u32::from(desc.depth_or_array_size) } else { 1 };
    let depth = desc.flags & DEPTH != 0;
    Ok(d3d::Shape {
        dimension: desc.dimension,
        width,
        height: desc.height,
        layers: desc.depth_or_array_size,
        mips: format::levels(desc.mip_levels, desc.width, desc.height, depth_levels) as u16,
        format: desc.format,
        target: desc.flags & TARGET != 0 && !depth,
        depth,
        // The host gives a depth texture no unordered access; a write view
        // of one is refused where it is bound.
        unordered: desc.flags & UNORDERED != 0 && !depth,
    })
}

/// The host texture of `resource`, made now if it is not yet.
pub fn of<'a>(gpu: &d3d::Gpu, resource: &'a Resource) -> Result<&'a d3d::Texture, String> {
    resource
        .host
        .texture
        .get_or_init(|| {
            let shape = shape(resource)?;
            let rests = match resource.owner() {
                Owner::Title => Need::CopyDest,
                _ if shape.depth => Need::Depth,
                _ => Need::Read,
            };
            gpu.texture(&shape, rests).map_err(|why| format!("{shape:?}: {why}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The host texture of a target view and the format it is drawn in: one
/// the card owns, and a level, a layer and a format it has.
pub fn target<'a>(gpu: &d3d::Gpu, view: &'a TargetView, depth: bool) -> Result<(&'a d3d::Texture, u32), String> {
    let desc = view.resource.desc();
    let text = || format!("a target of {}x{}x{} format {}", desc.width, desc.height, desc.depth_or_array_size, desc.format);
    if view.resource.owner() != Owner::Card {
        return Err(format!("{}, which the title fills", text()));
    }
    let shape = shape(&view.resource)?;
    if desc.dimension != 3 || shape.depth != depth || !(shape.target || shape.depth) {
        return Err(format!("{} made with flags {:#x}, used as {}", text(), desc.flags, if depth { "depth" } else { "colour" }));
    }
    if view.mip >= u32::from(shape.mips) || view.slice >= u32::from(shape.layers.max(1)) {
        return Err(format!("{}: level {} and layer {} of {} levels", text(), view.mip, view.slice, shape.mips));
    }
    let own = pc_format(desc.format);
    let format = match pc_format(view.format) {
        0 => own,
        asked => asked,
    };
    let fits = if depth { format::is_depth(format) } else { !format::is_typeless(format) };
    if !fits || format::made_in(own) != format::made_in(format) {
        return Err(format!("{} viewed as format {format}", text()));
    }
    Ok((of(gpu, &view.resource)?, format))
}

/// Brings the card's copy of a texture the title fills up to date, once a
/// submission: the copy is recorded in front of the command that reads it.
pub fn refresh(gpu: &d3d::Gpu, uploads: &mut Uploads, work: &mut Work<'_>, resource: &Ref<Resource>) -> Result<(), String> {
    let texture = of(gpu, resource)?;
    if resource.owner() != Owner::Title || !work.released.insert(resource.serial()) {
        return Ok(());
    }
    if resource.release().is_empty() {
        return Ok(());
    }
    let copied = copy(gpu, uploads, work, resource, texture);
    if copied.is_err() {
        // The card has not got it: the next release asks for all of it.
        resource.release_failed();
    }
    copied
}

fn copy(
    gpu: &d3d::Gpu,
    uploads: &mut Uploads,
    work: &mut Work<'_>,
    resource: &Resource,
    texture: &d3d::Texture,
) -> Result<(), String> {
    let desc = resource.desc();
    let named = |why: String| format!("a texture of {}x{} format {} layout {:#x}: {why}", desc.width, desc.height, desc.format, desc.layout);
    let start = resource.span().start;
    let plan = upload::plan(desc, start).map_err(|e| named(e.to_string()))?;
    let tiled = title::read_vec(crate::memory::Span::new(start, plan.tiled))
        .map_err(|_| named(format!("its {} bytes of title memory are not all mapped", plan.tiled)))?;
    let (place, ()) = uploads
        .put(gpu, plan.bytes, 512, work.serial, work.completed, |out| {
            plan.subs.iter().try_for_each(|sub| plan.fill(sub, &tiled, out)).map_err(|e| format!("detiling: {e:?}"))
        })
        .map_err(&named)?;
    work.recorder.needs(&[(texture, Need::CopyDest)]);
    for sub in &plan.subs {
        work.recorder.copy_rows(&place.buffer, place.offset, sub, texture);
    }
    work.counts.texture_bytes += plan.tiled;
    work.counts.textures += 1;
    Ok(())
}
