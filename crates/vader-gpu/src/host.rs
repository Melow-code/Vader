//! The host: the one place that talks to host D3D12.
//!
//! Forced by the PC: the card has its own memory and its own rules
//! (resource states, descriptor heaps of its own, pipelines compiled from
//! DXIL). The front end hands this module steps that stand alone
//! ([`crate::graph::Step`]); it turns each into host commands, and keeps
//! every step of a submission, with the objects it names, until the
//! host's fence says the card has run it.
//!
//! # What is written
//!
//! The device, one direct queue, its fence; render targets the card owns;
//! clears; the present of a plane (copied into a swap chain of the
//! plane's size, which DXGI stretches to the window).
//!
//! # What is not, and is refused by name
//!
//! Draws: the host pipeline (root signature and pipeline state from
//! [`crate::pipeline::layout`]), the mirror of the title's view and
//! sampler heaps, the upload of title-owned textures (detiled by
//! `victory-formats`) and of vertex, index and constant data. Depth
//! clears. Each refusal goes through the census once, and the step is
//! dropped: nothing is drawn in its place.

use std::sync::OnceLock;

use crate::abi::object::Ref;
use crate::census;
use crate::fence::{Recycler, Serial};
use crate::graph::barrier::Need;
use crate::graph::{Card, Step};
use crate::memory::class::Owner;
use crate::resource::Resource;

pub mod d3d;
pub mod pipeline;
pub mod raw;

/// The card's side of a resource: made on first use, with the reason
/// kept when it cannot be made.
pub type ResourceSlot = OnceLock<Result<d3d::Texture, String>>;
/// The card's side of a descriptor heap: not written yet (see the module
/// notes).
pub type HeapSlot = ();
pub use pipeline::PipelineSlot;

static GPU: OnceLock<Result<d3d::Gpu, String>> = OnceLock::new();

fn gpu() -> Option<&'static d3d::Gpu> {
    GPU.get()?.as_ref().ok()
}

/// Makes the host device and installs it as the graph's card. Called
/// when the title creates its device.
pub fn start() -> Result<(), String> {
    let gpu = GPU.get_or_init(d3d::Gpu::new).as_ref().map_err(String::clone)?;
    if crate::graph::has_card() {
        return Ok(());
    }
    let views = gpu.target_views(false, 64)?;
    tracing::info!("vader-gpu: host D3D12 device ready (our renderer; the old runtime makes none)");
    crate::graph::install(Box::new(Host {
        gpu,
        views,
        swap: None,
        resting: Recycler::default(),
        in_flight: Vec::new(),
        planes: Vec::new(),
    }));
    Ok(())
}

/// The console's device is removed when the host's is.
pub fn removed_reason() -> i32 {
    gpu().map_or(0, d3d::Gpu::removed_reason)
}

struct Host {
    gpu: &'static d3d::Gpu,
    views: d3d::TargetViews,
    swap: Option<d3d::Swap>,
    /// Recorders, each with the serial that last used it.
    resting: Recycler<d3d::Recorder>,
    /// The steps of submissions the card has not finished: they hold the
    /// resources the recorded commands name.
    in_flight: Vec<(Serial, Vec<Step>)>,
    /// Planes shown, until the submission after their present is done.
    planes: Vec<(Serial, Ref<Resource>)>,
}

/// The host texture of a card-owned 2D texture, made on first use.
fn texture<'a>(gpu: &d3d::Gpu, resource: &'a Resource) -> Result<&'a d3d::Texture, &'a str> {
    resource
        .host
        .get_or_init(|| {
            let desc = resource.desc();
            if resource.owner() != Owner::Card {
                return Err("a texture the title fills is used as a target".to_owned());
            }
            if desc.dimension != 3 || desc.sample_count > 1 || desc.format == 0 || desc.format > 115 {
                return Err(format!("no host texture for {desc:?}"));
            }
            let shape = d3d::Shape {
                dimension: desc.dimension,
                width: u32::try_from(desc.width).map_err(|_| "width".to_owned())?,
                height: desc.height,
                layers: desc.depth_or_array_size,
                mips: desc.mip_levels,
                format: desc.format,
                target: true,
                depth: false,
                unordered: false,
            };
            gpu.texture(&shape, Need::Read)
        })
        .as_ref()
        .map_err(String::as_str)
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

    fn record(&self, recorder: &d3d::Recorder, step: &Step) {
        match step {
            Step::ClearColor { target, color, rects } => match texture(self.gpu, &target.resource) {
                Ok(texture) => {
                    let view = self.gpu.target_view(&self.views, Some(texture), if target.format == 0 { texture.format } else { target.format }, target.mip, target.slice);
                    recorder.clear(texture, view, *color, rects);
                }
                Err(why) => {
                    census::unsupported_use(census::Kind::List, 52, format_args!("the clear's target: {why}"));
                }
            },
            Step::ClearDepth { .. } => {
                census::unsupported_use(census::Kind::List, 51, format_args!("depth targets are not written in the host"));
            }
            Step::Draw(draw) => {
                // The pipeline's own line says what came of it.
                let variant = pipeline::Variant { rectangles: false, kind: 3 };
                let _ = pipeline::graphics(self.gpu, &draw.pipeline, variant);
                census::unsupported_use(
                    census::Kind::List,
                    12,
                    format_args!(
                        "the host's draw path is not written (pipeline, heaps, uploads): a {:?} with {} colour \
                         targets was dropped",
                        draw.call,
                        draw.colors.len()
                    ),
                );
            }
            // The graph serves these itself.
            Step::Wait { .. } | Step::Write { .. } => {}
        }
    }
}

impl Card for Host {
    fn run(&mut self, serial: Serial, steps: Vec<Step>) {
        if !steps.is_empty() {
            match self.recorder() {
                Ok(recorder) => {
                    for step in &steps {
                        self.record(&recorder, step);
                    }
                    if let Err(why) = self.gpu.run(&recorder) {
                        tracing::error!(%why, "vader-gpu: a host list could not be run");
                    }
                    self.resting.give_back(serial, recorder);
                }
                Err(why) => tracing::error!(%why, "vader-gpu: no host list for a submission; its steps are dropped"),
            }
        }
        self.gpu.signal(serial.0);
        self.in_flight.push((serial, steps));
    }

    fn completed(&mut self) -> Serial {
        let completed = Serial(self.gpu.completed());
        // Only now may what the finished submissions named be let go.
        self.in_flight.retain(|(serial, _)| *serial > completed);
        self.planes.retain(|(serial, _)| *serial > completed);
        completed
    }

    fn wait(&mut self, serial: Serial) {
        self.gpu.wait(serial.0);
    }

    fn present(&mut self, plane: &Ref<Resource>, serial: Serial) {
        let shown = match texture(self.gpu, plane) {
            Ok(texture) => texture,
            Err(why) => {
                census::unsupported_use(census::Kind::Queue, 30, format_args!("the plane: {why}"));
                return;
            }
        };
        if !matches!(shown.format, 27..=29) {
            census::unsupported_use(census::Kind::Queue, 30, format_args!("a plane of format {}", shown.format));
            return;
        }
        if self.swap.as_ref().is_none_or(|s| (s.width, s.height) != (shown.width, shown.height)) {
            // A swap chain can only be replaced once the card is done
            // with the old one's buffers.
            self.gpu.wait(serial.0);
            self.swap = None;
            let made = raw::title_window()
                .ok_or_else(|| "no window of the title's to present to".to_owned())
                .and_then(|(window, ..)| self.gpu.swap(window, shown.width, shown.height));
            match made {
                Ok(swap) => self.swap = Some(swap),
                Err(why) => {
                    census::unsupported_use(census::Kind::Queue, 30, format_args!("no swap chain: {why}"));
                    return;
                }
            }
        }
        let Some(swap) = self.swap.as_ref() else {
            return;
        };
        // The copy runs behind everything submitted; the fence is not
        // moved by it, so the plane is held until the next submission's
        // serial, which is signalled behind this copy.
        match self.gpu.recorder() {
            Ok(recorder) => {
                recorder.show(shown, swap.back());
                if let Err(why) = self.gpu.run(&recorder).and_then(|()| swap.present()) {
                    tracing::error!(%why, "vader-gpu: the present failed");
                }
                self.resting.give_back(Serial(serial.0 + 1), recorder);
                self.planes.push((Serial(serial.0 + 1), plane.clone()));
            }
            Err(why) => tracing::error!(%why, "vader-gpu: no host list for a present"),
        }
    }
}

