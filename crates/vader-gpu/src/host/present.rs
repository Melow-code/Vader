//! Showing the title's planes.
//!
//! Forced by the title: it presents a texture of its own (a scene plane of
//! R8G8B8A8, 2560x1440 in our runs), and over it an interface plane from
//! its first frame on. One plane is copied into the back buffer; two are
//! composed there ([`d3d::Gpu::composer`]). DXGI stretches the back buffer
//! to the window.

use super::{Host, d3d, raw, textures};
use crate::abi::object::Ref;
use crate::census::{self, reasons};
use crate::fence::Serial;
use crate::format;
use crate::graph::barrier::Need;
use crate::memory::class::Owner;
use crate::resource::Resource;

/// The back buffers' format.
const BACK: u32 = 28;

/// The format a plane is read as: bits as they are, so that nothing is
/// converted twice.
fn plain(format: u32) -> Option<u32> {
    match format::made_in(format) {
        27 => Some(28),
        23 => Some(24),
        90 => Some(87),
        9 => Some(10),
        _ => None,
    }
}

fn read_view(format: u32) -> [u32; 10] {
    [format, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]
}

impl Host {
    /// A swap chain of this size, kept until the size changes.
    fn chain(&mut self, width: u32, height: u32) -> Result<(), String> {
        if self.swap.as_ref().is_some_and(|s| (s.width, s.height) == (width, height)) {
            return Ok(());
        }
        // A swap chain can only be replaced once the card is done with the
        // old one's buffers.
        self.gpu.idle();
        self.swap = None;
        let (window, ..) = raw::title_window().ok_or("no window of the title's to present to")?;
        self.swap = Some(self.gpu.swap(window, width, height)?);
        tracing::info!(width, height, "vader-gpu: swap chain made");
        Ok(())
    }

    /// The texture of a plane the title presents, filled if the title
    /// fills it itself.
    fn plane<'a>(&self, plane: &'a Resource) -> Result<(&'a d3d::Texture, u32), String> {
        let texture = textures::of(self.gpu, plane)?;
        let format = plain(texture.format).ok_or_else(|| format!("a plane of format {}", texture.format))?;
        if plane.owner() == Owner::Title {
            reasons::noted("a plane", "in memory the title fills: shown as it was last copied");
        }
        Ok((texture, format))
    }

    pub(super) fn show(&mut self, base: &Ref<Resource>, overlay: Option<&Ref<Resource>>, serial: Serial) {
        // The overlay can be the same texture: one plane, then.
        let overlay = overlay.filter(|over| !over.same(base));
        if let Err(why) = self.try_show(base, overlay, serial) {
            reasons::refused("a present", &why);
            census::unsupported_use(census::Kind::Queue, 30, format_args!("{why}"));
        }
    }

    fn try_show(&mut self, base: &Ref<Resource>, overlay: Option<&Ref<Resource>>, serial: Serial) -> Result<(), String> {
        let (width, height) = {
            let (texture, _) = self.plane(base)?;
            (texture.width, texture.height)
        };
        self.chain(width, height)?;
        let next = Serial(serial.0 + 1);
        if overlay.is_some() && self.composer.is_none() {
            let made = self.gpu.composer(BACK);
            if let Err(why) = &made {
                reasons::refused("the composition of two planes", why);
            }
            self.composer = Some(made);
        }
        // Without a composer, or without the interface's texture: the scene
        // plane alone.
        let overlay = overlay.filter(|over| match (self.plane(over), &self.composer) {
            (Ok(_), Some(Ok(_))) => true,
            (Err(why), _) => {
                reasons::refused("the interface plane", &why);
                false
            }
            _ => false,
        });
        let recorder = self.recorder()?;
        let recorded = match overlay {
            Some(over) => self.compose(&recorder, base, over, next),
            None => self.copy(&recorder, base),
        };
        // The list is closed and given back whatever happened on it.
        let ran = self.gpu.run(&recorder);
        self.resting.give_back(next, recorder);
        for plane in [Some(base), overlay].into_iter().flatten() {
            self.planes.push((next, plane.clone()));
        }
        recorded.and(ran)?;
        self.swap.as_ref().ok_or("no swap chain")?.present()
    }

    fn copy(&self, recorder: &d3d::Recorder, base: &Resource) -> Result<(), String> {
        let (texture, format) = self.plane(base)?;
        if format != BACK {
            return Err(format!("one plane of format {}: only R8G8B8A8 is copied", texture.format));
        }
        let back = self.swap.as_ref().ok_or("no swap chain")?.back();
        recorder.show(texture, back);
        Ok(())
    }

    fn compose(&mut self, recorder: &d3d::Recorder, base: &Resource, over: &Resource, serial: Serial) -> Result<(), String> {
        let completed = Serial(self.gpu.completed());
        let first = self.heaps.pair(serial, completed).ok_or("no free descriptors for the composition")?;
        let (base, base_format) = self.plane(base)?;
        let (over, over_format) = self.plane(over)?;
        let back = self.swap.as_ref().ok_or("no swap chain")?.back();
        let Some(Ok(composer)) = &self.composer else {
            return Err("no composer".to_owned());
        };
        self.gpu.texture_read(&self.heaps.views, first, base, read_view(base_format));
        self.gpu.texture_read(&self.heaps.views, first + 1, over, read_view(over_format));
        recorder.needs(&[(base, Need::Read), (over, Need::Read), (back, Need::Target)]);
        let target = self.gpu.target_view(&self.colors, Some(back), BACK, 0, 0);
        recorder.set_heaps(&self.heaps.views, &self.heaps.samplers);
        recorder.set_targets(&[target], None);
        let area = crate::abi::layout::Viewport {
            width: back.width as f32,
            height: back.height as f32,
            max_depth: 1.0,
            ..Default::default()
        };
        let edge = crate::abi::layout::Rect { left: 0, top: 0, right: back.width as i32, bottom: back.height as i32 };
        recorder.set_fixed(&d3d::Fixed {
            viewports: &[area],
            scissors: &[edge],
            blend_factor: [1.0; 4],
            stencil_ref: 0,
            topology: 4,
        });
        recorder.compose(composer, &self.heaps.views, first);
        recorder.needs(&[(back, Need::Present)]);
        Ok(())
    }
}
