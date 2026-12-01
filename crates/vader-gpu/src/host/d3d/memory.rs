//! Host buffers and textures, and memory the CPU writes for the card.
//! Part of the crate's `unsafe` module [`super`].
//!
//! # Why this is sound
//!
//! An upload buffer stays mapped for its whole life (D3D12 allows it), and
//! its mapping is reached only through `&mut Upload`, so two writers never
//! overlap. The card may read other bytes of the same buffer meanwhile;
//! the caller writes only bytes no submission in flight reads, because a
//! buffer is cut from its start again only after the fence of the last
//! submission that used it. Creation calls get structures of ours and
//! out-parameters of ours.
#![allow(unsafe_code)]

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::{Gpu, Texture, text};
use crate::graph::barrier::Need;

/// A buffer of the host's.
#[derive(Clone)]
pub struct Buffer {
    pub(super) resource: ID3D12Resource,
    /// Its address on the card.
    pub address: u64,
}

/// A buffer in memory the CPU writes and the card reads.
pub struct Upload {
    pub buffer: Buffer,
    bytes: *mut u8,
    len: usize,
}
// SAFETY: the mapping is plain memory owned by the buffer, reached only
// through `&mut Upload`.
unsafe impl Send for Upload {}

impl Upload {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bytes of a range, to write; `None` past the end. Write-combined
    /// memory: reading it back is slow and nothing here does.
    pub fn bytes(&mut self, from: usize, len: usize) -> Option<&mut [u8]> {
        let end = from.checked_add(len).filter(|&end| end <= self.len)?;
        // SAFETY: inside the mapping (checked), which lives as long as the
        // buffer; exclusive by `&mut self`.
        Some(unsafe { std::slice::from_raw_parts_mut(self.bytes.add(from), end - from) })
    }
}

/// What a host texture is made as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// PC's resource dimension (2 to 4).
    pub dimension: u32,
    pub width: u32,
    pub height: u32,
    pub layers: u16,
    pub mips: u16,
    /// The title's format; the host's is its family's typeless one.
    pub format: u32,
    /// What commands may do with it.
    pub target: bool,
    pub depth: bool,
    pub unordered: bool,
}

impl Gpu {
    fn committed(
        &self,
        heap: D3D12_HEAP_TYPE,
        desc: &D3D12_RESOURCE_DESC,
        state: D3D12_RESOURCE_STATES,
    ) -> Result<ID3D12Resource, String> {
        let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: structures of ours; an out-parameter of ours.
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut resource) }
            .map_err(text)?;
        resource.ok_or_else(|| "no resource came back".to_owned())
    }

    fn buffer_desc(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: flags,
            ..Default::default()
        }
    }

    /// Memory the CPU writes and the card reads.
    pub fn upload(&self, bytes: u64) -> Result<Upload, String> {
        let desc = Gpu::buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE);
        let resource = self.committed(D3D12_HEAP_TYPE_UPLOAD, &desc, D3D12_RESOURCE_STATE_GENERIC_READ)?;
        let mut mapped = std::ptr::null_mut();
        // SAFETY: our buffer; nothing of it is read by the CPU (the empty
        // range says so); an out-parameter of ours.
        unsafe {
            resource.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut mapped)).map_err(text)?;
            let address = resource.GetGPUVirtualAddress();
            Ok(Upload { buffer: Buffer { resource, address }, bytes: mapped.cast(), len: bytes as usize })
        }
    }

    /// A buffer in the card's memory that shaders may write.
    pub fn card_buffer(&self, bytes: u64) -> Result<Buffer, String> {
        let desc = Gpu::buffer_desc(bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let resource = self.committed(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATE_COMMON)?;
        // SAFETY: a plain query.
        let address = unsafe { resource.GetGPUVirtualAddress() };
        Ok(Buffer { resource, address })
    }

    /// A texture in the card's memory, in state `rests`.
    pub fn texture(&self, shape: &Shape, rests: Need) -> Result<Texture, String> {
        let mut flags = D3D12_RESOURCE_FLAG_NONE;
        if shape.target {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
        }
        if shape.depth {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        }
        if shape.unordered {
            flags |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        }
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION(shape.dimension as i32),
            Width: u64::from(shape.width),
            Height: shape.height.max(1),
            DepthOrArraySize: shape.layers.max(1),
            MipLevels: shape.mips,
            Format: DXGI_FORMAT(crate::format::made_in(shape.format) as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: flags,
            ..Default::default()
        };
        let resource =
            self.committed(D3D12_HEAP_TYPE_DEFAULT, &desc, D3D12_RESOURCE_STATES(rests.state() as i32))?;
        Ok(Texture {
            resource,
            state: Mutex::new(rests),
            width: shape.width,
            height: shape.height,
            format: shape.format,
            unordered: shape.unordered,
        })
    }
}
