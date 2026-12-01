//! The commands of a draw. Part of the crate's `unsafe` module [`super`].
//!
//! # Why this is sound
//!
//! Every call records into an open list of ours with plain values and
//! views made by the functions next to them: target handles that were just
//! written (the call reads them when it is recorded), addresses of buffers
//! of ours, and textures the caller holds until the submission's fence.
#![allow(unsafe_code)]

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32_UINT};

use super::{Buffer, Recorder, ShaderHeap, TargetHandle, Texture};
use crate::abi::layout::{Rect, Viewport};
use crate::command::RootView;
use crate::format;
use crate::resource::upload::Sub;

/// The state of a draw the host keeps on the list.
pub struct Fixed<'a> {
    pub viewports: &'a [Viewport],
    pub scissors: &'a [Rect],
    pub blend_factor: [f32; 4],
    pub stencil_ref: u32,
    pub topology: u32,
}

impl Recorder {
    /// The heaps the shaders of everything after this index.
    pub fn set_heaps(&self, views: &ShaderHeap, samplers: &ShaderHeap) {
        let heaps = [Some(views.heap.clone()), Some(samplers.heap.clone())];
        // SAFETY: an open list; live shader-visible heaps of both kinds.
        unsafe { self.list.SetDescriptorHeaps(&heaps) };
    }

    /// The targets of the draws after this.
    pub fn set_targets(&self, colors: &[TargetHandle], depth: Option<TargetHandle>) {
        let colors: Vec<D3D12_CPU_DESCRIPTOR_HANDLE> = colors.iter().map(|c| c.0).collect();
        let depth = depth.map(|d| d.0);
        // SAFETY: an open list; handles written just now.
        unsafe {
            self.list.OMSetRenderTargets(
                colors.len() as u32,
                (!colors.is_empty()).then_some(colors.as_ptr()),
                false,
                depth.as_ref().map(std::ptr::from_ref),
            );
        }
    }

    pub fn set_fixed(&self, fixed: &Fixed<'_>) {
        let viewports: Vec<D3D12_VIEWPORT> = fixed
            .viewports
            .iter()
            .map(|v| D3D12_VIEWPORT {
                TopLeftX: v.x,
                TopLeftY: v.y,
                Width: v.width,
                Height: v.height,
                MinDepth: v.min_depth,
                MaxDepth: v.max_depth,
            })
            .collect();
        let scissors: Vec<RECT> = fixed
            .scissors
            .iter()
            .map(|r| RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom })
            .collect();
        // SAFETY: an open list; plain values.
        unsafe {
            self.list.RSSetViewports(&viewports);
            self.list.RSSetScissorRects(&scissors);
            self.list.OMSetBlendFactor(Some(&fixed.blend_factor));
            self.list.OMSetStencilRef(fixed.stencil_ref);
            self.list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(fixed.topology as i32));
        }
    }

    /// User data of a graphics stage: root constants.
    pub fn graphics_constants(&self, param: u32, words: &[u32]) {
        // SAFETY: an open list with the root signature set; the parameter
        // holds this many constants (the same layout made it).
        unsafe { self.list.SetGraphicsRoot32BitConstants(param, words.len() as u32, words.as_ptr().cast(), 0) };
    }

    pub fn graphics_view(&self, param: u32, kind: RootView, address: u64) {
        // SAFETY: as above; an address of a live buffer of ours.
        unsafe {
            match kind {
                RootView::Constants => self.list.SetGraphicsRootConstantBufferView(param, address),
                RootView::Shader => self.list.SetGraphicsRootShaderResourceView(param, address),
                RootView::Unordered => self.list.SetGraphicsRootUnorderedAccessView(param, address),
            }
        }
    }

    pub fn set_vertices(&self, slot: u32, address: u64, bytes: u32, stride: u32) {
        let view = D3D12_VERTEX_BUFFER_VIEW { BufferLocation: address, SizeInBytes: bytes, StrideInBytes: stride };
        // SAFETY: an open list; an address of a live buffer of ours.
        unsafe { self.list.IASetVertexBuffers(slot, Some(&[view])) };
    }

    pub fn set_indices(&self, address: u64, bytes: u32, size: u32) {
        let format = if size == 2 { DXGI_FORMAT_R16_UINT } else { DXGI_FORMAT_R32_UINT };
        let view = D3D12_INDEX_BUFFER_VIEW { BufferLocation: address, SizeInBytes: bytes, Format: format };
        // SAFETY: as above.
        unsafe { self.list.IASetIndexBuffer(Some(&view)) };
    }

    pub fn draw(&self, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
        // SAFETY: an open list with everything set.
        unsafe { self.list.DrawInstanced(vertices, instances, first_vertex, first_instance) };
    }

    pub fn draw_indexed(&self, indices: u32, instances: u32, base_vertex: i32, first_instance: u32) {
        // SAFETY: an open list with everything set; the index buffer view
        // starts at the first index.
        unsafe { self.list.DrawIndexedInstanced(indices, instances, 0, base_vertex, first_instance) };
    }

    /// Copies one subresource's rows, which lie in `from` at `offset` plus
    /// the subresource's own offset, into `to` (which is a copy's end).
    pub fn copy_rows(&self, from: &Buffer, offset: u64, sub: &Sub, to: &Texture) {
        // The host copies a typeless texture from rows of its family's
        // plain format.
        let rows = format::made_in(to.format);
        let source = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed copy of the interface pointer for the call
            // below, never released (the field is `ManuallyDrop`).
            pResource: unsafe { std::mem::transmute_copy(&from.resource) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: offset + sub.offset,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT(rows as i32),
                        Width: sub.width,
                        Height: sub.height,
                        Depth: sub.depth,
                        RowPitch: sub.row_pitch,
                    },
                },
            },
        };
        let end = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as above.
            pResource: unsafe { std::mem::transmute_copy(&to.resource) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub.index },
        };
        // SAFETY: an open list; a live buffer holding the rows and a live
        // texture that has the subresource (one plan made both).
        unsafe { self.list.CopyTextureRegion(&end, 0, 0, 0, &source, None) };
    }
}
