//! Bytes on their way to the card: upload memory cut into pieces, given
//! back behind a fence.
//!
//! Forced by the title: it rewrites its constants, vertices and textures on
//! its own clock, and the card reads them later than it wrote them. So what
//! a submission names is copied when it is submitted, into memory of ours
//! that no later copy touches until the card is done with the submission.

use super::d3d;
use crate::fence::{Recycler, Serial};

/// Bytes of an upload buffer. A movie's frame is 12.7 MB of planes
/// (`t011-a.log`, 20:51:34), so that a few of them fit in one.
const CHUNK: u64 = 32 << 20;
/// Bytes behind the last piece of a buffer: a root constant view has no end,
/// and a shader may read up to 64 KiB past what was copied for it.
const SLACK: u64 = 64 << 10;
/// Bytes of upload memory in all; past them work is refused by name.
const MOST: u64 = 1 << 30;

/// Where a piece lies.
#[derive(Clone)]
pub struct Place {
    pub buffer: d3d::Buffer,
    pub offset: u64,
}

impl Place {
    /// Its address on the card.
    pub fn address(&self) -> u64 {
        self.buffer.address + self.offset
    }
}

#[derive(Default)]
pub struct Uploads {
    open: Option<(d3d::Upload, u64)>,
    resting: Recycler<d3d::Upload>,
    /// Buffers made for one piece longer than a chunk.
    large: Vec<(Serial, d3d::Upload)>,
    bytes: u64,
}

impl Uploads {
    /// Cuts `len` bytes at a multiple of `alignment` for the submission
    /// `serial`, filled by `fill`. The card has finished everything up to
    /// `completed`.
    pub fn put<R>(
        &mut self,
        gpu: &d3d::Gpu,
        len: u64,
        alignment: u64,
        serial: Serial,
        completed: Serial,
        fill: impl FnOnce(&mut [u8]) -> Result<R, String>,
    ) -> Result<(Place, R), String> {
        let (len, alignment) = (len.max(1), alignment.max(1));
        if len > CHUNK {
            let before: u64 = self.large.iter().map(|(_, u)| u.len() as u64 - SLACK).sum();
            self.large.retain(|(used, _)| *used > completed);
            let after: u64 = self.large.iter().map(|(_, u)| u.len() as u64 - SLACK).sum();
            self.bytes -= before - after;
            let mut upload = self.make(gpu, len)?;
            let place = Place { buffer: upload.buffer.clone(), offset: 0 };
            let filled = fill(upload.bytes(0, len as usize).ok_or("an upload buffer shorter than asked")?)?;
            self.large.push((serial, upload));
            return Ok((place, filled));
        }
        let fits = |used: u64| used.next_multiple_of(alignment) + len <= CHUNK;
        if !self.open.as_ref().is_some_and(|&(_, used)| fits(used)) {
            if let Some((full, _)) = self.open.take() {
                self.resting.give_back(serial, full);
            }
            let fresh = match self.resting.take(completed) {
                Some(rested) => rested,
                None => self.make(gpu, CHUNK)?,
            };
            self.open = Some((fresh, 0));
        }
        let (upload, used) = self.open.as_mut().ok_or("no upload buffer")?;
        let offset = used.next_multiple_of(alignment);
        let filled = fill(upload.bytes(offset as usize, len as usize).ok_or("past the end of an upload buffer")?)?;
        *used = offset + len;
        Ok((Place { buffer: upload.buffer.clone(), offset }, filled))
    }

    fn make(&mut self, gpu: &d3d::Gpu, bytes: u64) -> Result<d3d::Upload, String> {
        if self.bytes + bytes > MOST {
            return Err(format!("{} MB of upload memory are in flight already", self.bytes >> 20));
        }
        let made = gpu.upload(bytes + SLACK).map_err(|why| format!("an upload buffer of {bytes} bytes: {why}"))?;
        self.bytes += bytes;
        Ok(made)
    }

    pub fn megabytes(&self) -> u64 {
        self.bytes >> 20
    }
}
