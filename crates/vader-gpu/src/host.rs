//! The host: the one place that talks to host D3D12.
//!
//! Forced by the PC: the card has its own memory and its own rules
//! (resource states, descriptor heaps of its own, pipelines compiled from
//! DXIL). The front end hands this module steps that stand alone
//! ([`crate::graph::Step`]); it turns each into host commands, and keeps
//! every step of a submission, with the objects it names, until the
//! host's fence says the card has run it.
//!
//! # Map
//!
//! [`pipeline`] makes the host's pipelines, [`bind`] the descriptors,
//! [`textures`] and [`uploads`] the bytes, [`draw`] records one draw,
//! [`present`] shows the planes. [`d3d`] and [`raw`] hold the unsafe calls.
//!
//! # What is refused by name
//!
//! Stages other than vertex, pixel and compute, copies, write views of
//! buffers, whole heaps indexed by a shader. A refusal is said
//! once per reason, and its work is dropped: nothing is drawn in its place.

use std::sync::OnceLock;

use crate::abi::object::Ref;
use crate::census::{self, reasons};
use crate::fence::{Recycler, Serial};
use crate::graph::dump::Dump;
use crate::graph::{Card, Step};
use crate::memory::class::Owner;
use crate::memory::{self, Span, title};
use crate::resource::{Resource, placed};

pub mod bind;
pub mod compute;
pub mod d3d;
pub mod draw;
pub mod pipeline;
pub mod present;
pub mod raw;
pub mod textures;
pub mod uploads;

pub use bind::Work;
pub use pipeline::PipelineSlot;
pub use textures::ResourceSlot;

/// The card's side of a descriptor heap: none, tables are copied from the
/// title's records for each draw ([`bind`]).
pub type HeapSlot = ();

static GPU: OnceLock<Result<d3d::Gpu, String>> = OnceLock::new();

fn gpu() -> Option<&'static d3d::Gpu> {
    GPU.get()?.as_ref().ok()
}

/// What the host did, since the start.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counts {
    pub draws: u64,
    pub dispatches: u64,
    pub dropped: u64,
    pub rows: u64,
    pub textures: u64,
    pub texture_bytes: u64,
    pub buffer_bytes: u64,
}

impl Counts {
    fn add(&mut self, other: Counts) {
        self.draws += other.draws;
        self.dispatches += other.dispatches;
        self.dropped += other.dropped;
        self.rows += other.rows;
        self.textures += other.textures;
        self.texture_bytes += other.texture_bytes;
        self.buffer_bytes += other.buffer_bytes;
    }
}

/// Makes the host device and installs it as the graph's card. Called
/// when the title creates its device.
pub fn start() -> Result<(), String> {
    let gpu = GPU.get_or_init(d3d::Gpu::new).as_ref().map_err(String::clone)?;
    if crate::graph::has_card() {
        return Ok(());
    }
    let host = Host {
        gpu,
        heaps: bind::Heaps::new(gpu)?,
        uploads: uploads::Uploads::default(),
        colors: gpu.target_views(false, 64)?,
        depths: gpu.target_views(true, 16)?,
        composer: None,
        stale: draw::Stale::new(),
        swap: None,
        resting: Recycler::default(),
        in_flight: Vec::new(),
        planes: Vec::new(),
        dump: Dump::default(),
        counts: Counts::default(),
        presents: 0,
        last: Serial(0),
        busy: std::time::Duration::ZERO,
    };
    tracing::info!("vader-gpu: host D3D12 device ready (our renderer; the old runtime makes none)");
    crate::graph::install(Box::new(host));
    Ok(())
}

/// The console's device is removed when the host's is.
pub fn removed_reason() -> i32 {
    gpu().map_or(0, d3d::Gpu::removed_reason)
}

/// What a submission in flight keeps.
struct Flight {
    serial: Serial,
    _steps: Vec<Step>,
    _held: Vec<Ref<Resource>>,
}

struct Host {
    gpu: &'static d3d::Gpu,
    heaps: bind::Heaps,
    uploads: uploads::Uploads,
    colors: d3d::TargetViews,
    depths: d3d::TargetViews,
    composer: Option<Result<d3d::Pipeline, String>>,
    /// Textures a refused dispatch was to write.
    stale: draw::Stale,
    swap: Option<d3d::Swap>,
    /// Recorders, each with the serial that last used it.
    resting: Recycler<d3d::Recorder>,
    /// Submissions the card has not finished: they hold the resources the
    /// recorded commands name.
    in_flight: Vec<Flight>,
    /// Planes shown, until the submission after their present is done.
    planes: Vec<(Serial, Ref<Resource>)>,
    dump: Dump,
    counts: Counts,
    presents: u64,
    /// The last submission.
    last: Serial,
    /// Time spent preparing submissions since the last line about it.
    busy: std::time::Duration,
}

impl Host {
    fn recorder(&mut self) -> Result<d3d::Recorder, String> {
        match self.resting.take(Serial(self.gpu.completed())) {
            Some(recorder) => {
                self.gpu.open(&recorder)?;
                Ok(recorder)
            }
            None => self.gpu.recorder(),
        }
    }

    fn parts(&mut self) -> draw::Parts<'_> {
        draw::Parts {
            gpu: self.gpu,
            heaps: &mut self.heaps,
            uploads: &mut self.uploads,
            colors: &self.colors,
            depths: &self.depths,
            stale: &mut self.stale,
        }
    }

    fn step(&mut self, work: &mut Work<'_>, step: &Step) -> Result<(), (&'static str, String)> {
        match step {
            Step::Draw(_) | Step::Dispatch(_) if work.outputs_unknown => {
                Err(("work behind a refused dispatch", "what that dispatch writes is not known".to_owned()))
            }
            Step::Draw(draw) => self.parts().draw(work, draw).map_err(|why| ("a draw", why)),
            Step::Dispatch(dispatch) => self.parts().dispatch(work, dispatch).map_err(|why| {
                work.outputs_unknown |= !self.parts().leave_stale(dispatch);
                ("a dispatch", why)
            }),
            Step::ClearColor { target, color, rects } => {
                let (texture, format) = textures::target(self.gpu, target, false).map_err(|why| ("a clear", why))?;
                self.stale.remove(&target.resource.serial());
                let view = self.gpu.target_view(&self.colors, Some(texture), format, target.mip, target.slice);
                work.recorder.clear(texture, view, *color, rects);
                Ok(())
            }
            Step::ClearDepth { target, flags, depth, stencil, rects } => {
                let (texture, format) = textures::target(self.gpu, target, true).map_err(|why| ("a depth clear", why))?;
                let view = self.gpu.depth_view(&self.depths, texture, format, target.mip, target.slice);
                work.recorder.clear_depth(texture, view, *flags, *depth, *stencil, rects);
                Ok(())
            }
            Step::CopyMemory { to, from, len } => {
                // What was copied for this submission may be of the bytes
                // this changes.
                work.forget_copies();
                copy_memory(Span::new(*to, *len), Span::new(*from, *len)).map_err(|why| ("a copy of memory", why))
            }
            // The graph serves these itself.
            Step::Wait { .. } | Step::Write { .. } => Ok(()),
        }
    }

    fn submit(&mut self, serial: Serial, steps: &[Step]) -> Vec<Ref<Resource>> {
        let recorder = match self.recorder() {
            Ok(recorder) => recorder,
            Err(why) => {
                reasons::refused("a submission", &format!("no host list: {why}"));
                return Vec::new();
            }
        };
        let completed = Serial(self.gpu.completed());
        let mut work = Work::new(serial, completed, &recorder);
        recorder.set_heaps(&self.heaps.views, &self.heaps.samplers);
        for step in steps {
            if let Some(line) = self.dump.line(self.presents, step) {
                tracing::info!(frame = self.presents, submission = serial.0, "vader-gpu step: {line}");
            }
            if let Err((what, why)) = self.step(&mut work, step) {
                work.counts.dropped += 1;
                reasons::refused(what, &why);
            }
        }
        let (held, counts) = (work.held, work.counts);
        self.counts.add(counts);
        if let Err(why) = self.gpu.run(&recorder) {
            reasons::refused("a submission", &format!("the host list: {why} (device {:#x})", self.gpu.removed_reason()));
        }
        self.resting.give_back(serial, recorder);
        held
    }

    /// The host's line of a present, as often as the queue's own.
    fn say(&mut self) {
        let frame = self.presents;
        if !(frame.is_power_of_two() || frame.is_multiple_of(600)) {
            return;
        }
        let c = self.counts;
        tracing::info!(
            frame,
            draws = c.draws,
            dispatches = c.dispatches,
            stale = self.stale.len(),
            dropped = c.dropped,
            rows = c.rows,
            textures = c.textures,
            texture_mb = c.texture_bytes >> 20,
            buffer_mb = c.buffer_bytes >> 20,
            upload_mb = self.uploads.megabytes(),
            placed = placed::sweep(self.last),
            preparing = ?self.busy,
            removed = format_args!("{:#x}", self.gpu.removed_reason()),
            "vader-gpu host (totals since the start; preparing: since the last line)"
        );
        self.busy = std::time::Duration::ZERO;
    }
}

/// A copy of title memory to title memory, at its place among the steps:
/// what is recorded behind it reads the new bytes, and what is in front of
/// it has read the old ones.
fn copy_memory(to: Span, from: Span) -> Result<(), String> {
    for end in [to, from] {
        if let Some(Owner::Card) = memory::with(|shared| shared.ledger.owner_of(end.start)) {
            return Err(format!("{} bytes of which one end is a target", to.len));
        }
    }
    if let Some(why) = memory::card_write_refused(to) {
        return Err(why);
    }
    title::copy_checked(to, from).map_err(|_| format!("{} bytes, not all mapped", to.len))
}

impl Card for Host {
    fn run(&mut self, serial: Serial, steps: Vec<Step>) {
        let started = std::time::Instant::now();
        self.last = serial;
        let held = if steps.is_empty() { Vec::new() } else { self.submit(serial, &steps) };
        self.gpu.signal(serial.0);
        self.in_flight.push(Flight { serial, _steps: steps, _held: held });
        self.busy += started.elapsed();
    }

    fn completed(&mut self) -> Serial {
        let completed = Serial(self.gpu.completed());
        // Only now may what the finished submissions named be let go.
        self.in_flight.retain(|flight| flight.serial > completed);
        self.planes.retain(|(serial, _)| *serial > completed);
        completed
    }

    fn wait(&mut self, serial: Serial) {
        self.gpu.wait(serial.0);
    }

    fn present(&mut self, plane: &Ref<Resource>, overlay: Option<&Ref<Resource>>, serial: Serial) {
        let started = std::time::Instant::now();
        if self.presents < 4 {
            let shape = |r: &Ref<Resource>| {
                let d = r.desc();
                format!("{}x{} f{} flags {:#x} {:?} at {:#x}", d.width, d.height, d.format, d.flags, r.owner(), r.span().start)
            };
            tracing::info!(frame = self.presents, plane = %shape(plane), overlay = ?overlay.map(shape), "vader-gpu: present");
        }
        self.show(plane, overlay, serial);
        self.presents += 1;
        self.busy += started.elapsed();
        self.say();
        if self.presents == 1 {
            census::log_report();
        }
    }
}
