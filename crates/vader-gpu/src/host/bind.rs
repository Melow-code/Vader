//! A draw's descriptors: the tables it names, copied into the host's heaps.
//!
//! Forced by the title and the host together (`pipeline::tables`): for each
//! table a program reads, the slots up to the last it names are copied into
//! a row of the host's own heap, once for a submission and table content,
//! and the program's user data gets the row's offset in place of the
//! title's. A buffer a view shows is copied with it: the card's view is of
//! that copy.

use std::collections::HashMap;

use victory_shader::ResourceType;

use super::uploads::{Place, Uploads};
use super::{Counts, textures};
use super::d3d::{self, Empty};
use crate::abi::object::Ref;
use crate::blocks::Blocks;
use crate::census::reasons;
use crate::descriptor::host_view::{self, BufferView};
use crate::descriptor::{self, Record, View, sampler};
use crate::fence::Serial;
use crate::graph::barrier::Need;
use crate::memory::class::Owner;
use crate::memory::{Span, title};
use crate::pipeline::tables::{Entry, Table};
use crate::resource::{self, Resource, placed};

/// Slots of the host's view heap, in blocks; the slot behind them stays
/// null, for indices a program takes from nowhere.
const VIEW_BLOCKS: u32 = 64;
const VIEW_BLOCK: u32 = 1024;
/// The host's sampler heaps hold 2,048.
const SAMPLER_BLOCKS: u32 = 16;
const SAMPLER_BLOCK: u32 = 128;
/// The longest range a buffer view is copied for.
const MOST_BYTES: u64 = 16 << 20;

/// The host's two heaps and who holds which slots.
pub struct Heaps {
    pub views: d3d::ShaderHeap,
    pub samplers: d3d::ShaderHeap,
    view_blocks: Blocks,
    sampler_blocks: Blocks,
}

/// What a submission being recorded has so far.
pub struct Work<'a> {
    pub serial: Serial,
    pub completed: Serial,
    pub recorder: &'a d3d::Recorder,
    /// Resources its commands name, kept until its fence.
    pub held: Vec<Ref<Resource>>,
    /// Textures brought up to date already.
    pub released: std::collections::HashSet<u64>,
    pub counts: Counts,
    /// A dispatch was refused and what it writes is not known: the draws
    /// behind it in this submission are dropped.
    pub outputs_unknown: bool,
    /// Table content to the first slot of its copy.
    rows: HashMap<(bool, Vec<Option<Record>>, Vec<Entry>), (u32, Vec<(u64, Need)>)>,
    /// Bytes copied already: address, length and alignment.
    copies: HashMap<(u64, u64, u64), Place>,
}

impl<'a> Work<'a> {
    pub fn new(serial: Serial, completed: Serial, recorder: &'a d3d::Recorder) -> Work<'a> {
        Work {
            serial,
            completed,
            recorder,
            held: Vec::new(),
            released: std::collections::HashSet::new(),
            counts: Counts::default(),
            outputs_unknown: false,
            rows: HashMap::new(),
            copies: HashMap::new(),
        }
    }

    /// Title memory changes in the middle of the submission: what is read
    /// behind this is copied anew.
    pub fn forget_copies(&mut self) {
        self.copies.clear();
        self.rows.clear();
        self.released.clear();
    }

    /// Keeps `resource` until the submission is done; how it is found again
    /// among the kept ones.
    pub fn hold(&mut self, resource: &Ref<Resource>) -> u64 {
        if !self.held.iter().any(|held| held.same(resource)) {
            self.held.push(resource.clone());
        }
        resource.serial()
    }

    pub fn kept(&self, serial: u64) -> Option<&Ref<Resource>> {
        self.held.iter().find(|held| held.serial() == serial)
    }
}

/// Copies `span` of title memory for this submission, once.
pub fn bytes(gpu: &d3d::Gpu, uploads: &mut Uploads, work: &mut Work<'_>, span: Span, alignment: u64) -> Result<Place, String> {
    if let Some(place) = work.copies.get(&(span.start, span.len, alignment)) {
        return Ok(place.clone());
    }
    if let Some(Owner::Card) = crate::memory::with(|shared| shared.ledger.owner_of(span.start)) {
        return Err(format!("{} bytes a target holds are read as a buffer", span.len));
    }
    let (place, ()) = uploads.put(gpu, span.len, alignment, work.serial, work.completed, |out| {
        title::read(span, out).map_err(|_| format!("{} bytes of title memory are not all mapped", span.len))
    })?;
    work.counts.buffer_bytes += span.len;
    work.copies.insert((span.start, span.len, alignment), place.clone());
    Ok(place)
}

impl Heaps {
    pub fn new(gpu: &d3d::Gpu) -> Result<Heaps, String> {
        let views = VIEW_BLOCKS * VIEW_BLOCK;
        let heaps = Heaps {
            views: gpu.shader_heap(false, views + 1)?,
            samplers: gpu.shader_heap(true, SAMPLER_BLOCKS * SAMPLER_BLOCK)?,
            view_blocks: Blocks::new(VIEW_BLOCKS, VIEW_BLOCK),
            sampler_blocks: Blocks::new(SAMPLER_BLOCKS, SAMPLER_BLOCK),
        };
        gpu.empty(&heaps.views, views, Empty::Read);
        // Programs translated from now on clamp what they index to it.
        victory_shader::emit::set_view_heap_limit(views);
        Ok(heaps)
    }

    /// Two view slots in a row, for the composition of two planes.
    pub fn pair(&mut self, serial: Serial, completed: Serial) -> Option<u32> {
        self.view_blocks.take(2, serial, completed)
    }

    /// Copies the part of `table` at `handle` that a program reads. The
    /// byte offset of the copy's first slot in the host's heap; the
    /// textures it shows, and as what, are added to `uses`.
    pub fn row(
        &mut self,
        gpu: &d3d::Gpu,
        uploads: &mut Uploads,
        work: &mut Work<'_>,
        table: &Table,
        handle: u64,
        uses: &mut Vec<(u64, Need)>,
    ) -> Result<u32, String> {
        let step = if table.samplers { 16 } else { 32 };
        let records = descriptor::records(handle, table.count, step)
            .map_err(|_| format!("the table in root parameter {} is not in mapped memory", table.slot))?;
        let key = (table.samplers, records, table.entries.clone());
        if let Some((first, shown)) = work.rows.get(&key) {
            uses.extend_from_slice(shown);
            return Ok(first * step);
        }
        let blocks = if table.samplers { &mut self.sampler_blocks } else { &mut self.view_blocks };
        let first = blocks
            .take(table.count, work.serial, work.completed)
            .ok_or("every block of the host's descriptor heap is in flight")?;
        let heap = if table.samplers { &self.samplers } else { &self.views };
        let views = descriptor::views(&key.1);
        let mut shown = Vec::new();
        for index in 0..table.count {
            let slot = first + index;
            let Some(entry) = table.entries.iter().find(|e| e.index == index) else {
                // No program reads it; what is left there of another row
                // must not be found either.
                gpu.empty(heap, slot, if table.samplers { Empty::Sampler } else { Empty::Read });
                continue;
            };
            let view = views.get(index as usize).copied().flatten();
            let made = match view {
                Some(view) => one(gpu, heap, uploads, work, slot, &view, entry, &mut shown),
                None => {
                    reasons::noted("an empty slot of a table", &format!("{:?} at {index} of root parameter {}", entry.kind, table.slot));
                    Ok(false)
                }
            };
            match made {
                Ok(true) => {}
                Ok(false) => gpu.empty(heap, slot, empty(entry.kind)),
                Err(why) => {
                    return Err(format!("{:?} at {index} of the table in root parameter {}: {why}", entry.kind, table.slot));
                }
            }
        }
        uses.extend_from_slice(&shown);
        work.rows.insert(key, (first, shown));
        work.counts.rows += 1;
        Ok(first * step)
    }
}

fn empty(kind: ResourceType) -> Empty {
    match kind {
        ResourceType::Cbv => Empty::Constants,
        ResourceType::Uav => Empty::Write,
        ResourceType::Sampler => Empty::Sampler,
        _ => Empty::Read,
    }
}

/// Makes one descriptor. `false`: there is nothing to show.
#[allow(clippy::too_many_arguments)] // the parts of the host it uses
fn one(
    gpu: &d3d::Gpu,
    heap: &d3d::ShaderHeap,
    uploads: &mut Uploads,
    work: &mut Work<'_>,
    slot: u32,
    view: &View,
    entry: &Entry,
    shown: &mut Vec<(u64, Need)>,
) -> Result<bool, String> {
    match (entry.kind, view) {
        (ResourceType::Cbv, &View::Constants { address, size }) => {
            let size = size.min(64 << 10);
            if size == 0 || address == 0 {
                return Ok(false);
            }
            let place = bytes(gpu, uploads, work, Span::new(address, u64::from(size)), 256)?;
            gpu.constants(heap, slot, place.address(), size);
            Ok(true)
        }
        (ResourceType::Sampler, View::Sampler(words)) => {
            gpu.sampler(heap, slot, *words);
            Ok(true)
        }
        (ResourceType::Sampler, View::ConsoleSampler(words)) => {
            gpu.sampler(heap, slot, sampler::console(words, gpu.aniso_point_mip()));
            Ok(true)
        }
        (ResourceType::Srv, &View::Shader { resource, desc }) => {
            let Some(of) = resource::find(resource) else {
                reasons::noted("a read view", "of a resource the title released: it shows nothing");
                return Ok(false);
            };
            of.usable()?;
            if of.is_buffer() {
                let Some(desc) = desc else {
                    return Err("a buffer view without a description".to_owned());
                };
                let view = host_view::buffer(&desc, of.desc().width, false).map_err(|e| e.to_string())?;
                return read_buffer(gpu, heap, uploads, work, slot, of.span().start, view, entry);
            }
            read_texture(gpu, heap, uploads, work, slot, &of, desc, shown)
        }
        (ResourceType::Srv, View::Placed(p)) if !p.write => {
            if p.resource[0] == 1 {
                let len = u64::from(p.resource[4]) | u64::from(p.resource[5]) << 32;
                let view = host_view::buffer(&p.view, len, false).map_err(|e| e.to_string())?;
                return read_buffer(gpu, heap, uploads, work, slot, p.address, view, entry);
            }
            if p.address == 0 {
                return Ok(false);
            }
            let of = placed::texture(p.address, &p.resource, work.serial)?;
            read_texture(gpu, heap, uploads, work, slot, &of, Some(p.view), shown)
        }
        (ResourceType::Uav, &View::Unordered { resource, counter, desc }) => {
            let Some(of) = resource::find(resource) else {
                reasons::noted("a write view", "of a resource the title released: it shows nothing");
                return Ok(false);
            };
            of.usable()?;
            if of.is_buffer() || counter != 0 {
                return Err("a write view of a buffer: buffers both processors write are not written".to_owned());
            }
            if of.owner() != Owner::Card {
                return Err("a write view of a texture the title fills".to_owned());
            }
            let view = host_view::texture_write(desc, of.desc()).map_err(|e| e.to_string())?;
            let texture = textures::of(gpu, &of)?;
            if !texture.unordered {
                return Err(format!("a write view of a texture made without one (flags {:#x})", of.desc().flags));
            }
            gpu.texture_write(heap, slot, texture, view);
            shown.push((work.hold(&of), Need::Unordered));
            Ok(true)
        }
        (kind, view) => Err(format!("the program reads a {kind:?} and the slot holds {}", what(view))),
    }
}

fn what(view: &View) -> &'static str {
    match view {
        View::Constants { .. } => "constants",
        View::Shader { .. } => "a read view",
        View::Unordered { .. } => "a write view",
        View::Target { .. } => "a target view",
        View::Sampler(_) | View::ConsoleSampler(_) => "a sampler",
        View::Placed(p) if p.write => "a write view of placed memory",
        View::Placed(_) => "a read view of placed memory",
    }
}

#[allow(clippy::too_many_arguments)] // the parts of the host it uses
fn read_buffer(
    gpu: &d3d::Gpu,
    heap: &d3d::ShaderHeap,
    uploads: &mut Uploads,
    work: &mut Work<'_>,
    slot: u32,
    start: u64,
    view: Option<BufferView>,
    entry: &Entry,
) -> Result<bool, String> {
    let Some(view) = view else {
        return Ok(false);
    };
    if view.bytes() > MOST_BYTES {
        return Err(format!("a buffer view of {} bytes: only the first {MOST_BYTES} would be copied", view.bytes()));
    }
    if entry.stride != 0 && view.stride != 0 && entry.stride != view.stride {
        reasons::noted("a structured buffer view", &format!("stride {} read with stride {}", view.stride, entry.stride));
    }
    // The host counts elements from the buffer's start, so the copy starts
    // on a whole element.
    let place = bytes(gpu, uploads, work, Span::new(start + view.offset, view.bytes()), view.alignment())?;
    gpu.buffer_read(heap, slot, &place.buffer, place.offset, &view);
    Ok(true)
}

#[allow(clippy::too_many_arguments)] // the parts of the host it uses
fn read_texture(
    gpu: &d3d::Gpu,
    heap: &d3d::ShaderHeap,
    uploads: &mut Uploads,
    work: &mut Work<'_>,
    slot: u32,
    of: &Ref<Resource>,
    desc: Option<[u32; 10]>,
    shown: &mut Vec<(u64, Need)>,
) -> Result<bool, String> {
    let view = host_view::texture_read(desc, of.desc()).map_err(|e| e.to_string())?;
    textures::refresh(gpu, uploads, work, of)?;
    let texture = textures::of(gpu, of)?;
    gpu.texture_read(heap, slot, texture, view);
    shown.push((work.hold(of), Need::Read));
    Ok(true)
}
