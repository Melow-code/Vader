//! The host's shader-visible heaps and the descriptors written into them.
//! Part of the crate's `unsafe` module [`super`].
//!
//! # Why this is sound
//!
//! A descriptor call writes one slot of a heap: the slot is checked
//! against the heap's count here, and the caller takes slots from
//! [`crate::blocks::Blocks`], which hands out a slot again only once the
//! card has finished the submission that named it. View descriptions
//! arrive as words in PC's layout, checked by `descriptor::host_view`
//! against the resource they show; the structures they are read as are
//! integers and integer newtypes of the same size (`transmute` refuses
//! others). Resources shown are live: the caller holds them until the
//! submission's fence.
#![allow(unsafe_code)]

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R32_TYPELESS};

use super::memory::Buffer;
use super::{Gpu, Texture, text};
use crate::descriptor::host_view::BufferView;
use crate::descriptor::sampler::HostSampler;

/// A shader-visible heap: views or samplers.
pub struct ShaderHeap {
    pub(super) heap: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    count: u32,
}

/// What an empty slot of a table is made as, so that a read of it gives
/// zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Empty {
    Constants,
    Read,
    Write,
    Sampler,
}

impl Gpu {
    /// A heap of `count` slots for shaders to index.
    pub fn shader_heap(&self, samplers: bool, count: u32) -> Result<ShaderHeap, String> {
        let kind = if samplers { D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER } else { D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV };
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: kind,
            NumDescriptors: count,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        // SAFETY: creation and plain queries on our device.
        unsafe {
            let heap: ID3D12DescriptorHeap = self.device.CreateDescriptorHeap(&desc).map_err(text)?;
            Ok(ShaderHeap {
                cpu: heap.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: heap.GetGPUDescriptorHandleForHeapStart().ptr,
                step: self.device.GetDescriptorHandleIncrementSize(kind),
                count,
                heap,
            })
        }
    }

    /// An empty slot.
    pub fn empty(&self, heap: &ShaderHeap, slot: u32, what: Empty) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        // SAFETY: a slot of the heap (checked); descriptions of ours; null
        // resources are allowed with a description.
        unsafe {
            match what {
                Empty::Constants => self.device.CreateConstantBufferView(Some(&D3D12_CONSTANT_BUFFER_VIEW_DESC::default()), at),
                Empty::Read => {
                    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT(28),
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                        },
                    };
                    self.device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), at);
                }
                Empty::Write => {
                    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                        Format: DXGI_FORMAT(42),
                        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                        ..Default::default()
                    };
                    self.device.CreateUnorderedAccessView(None::<&ID3D12Resource>, None::<&ID3D12Resource>, Some(&desc), at);
                }
                Empty::Sampler => self.device.CreateSampler(&plain_sampler(), at),
            }
        }
    }

    /// A constant buffer of `bytes` (rounded up to 256) at `address` of the
    /// card's memory.
    pub fn constants(&self, heap: &ShaderHeap, slot: u32, address: u64, bytes: u32) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        let desc = D3D12_CONSTANT_BUFFER_VIEW_DESC {
            BufferLocation: address,
            SizeInBytes: bytes.next_multiple_of(D3D12_CONSTANT_BUFFER_DATA_PLACEMENT_ALIGNMENT),
        };
        // SAFETY: a slot of the heap (checked); an address of a live buffer
        // of ours, 256-byte aligned by the caller.
        unsafe { self.device.CreateConstantBufferView(Some(&desc), at) };
    }

    /// A read view of `texture` (`D3D12_SHADER_RESOURCE_VIEW_DESC` in words).
    pub fn texture_read(&self, heap: &ShaderHeap, slot: u32, texture: &Texture, view: [u32; 10]) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        // SAFETY: integers of the same size (module notes); the description
        // was checked against this texture.
        unsafe {
            let desc = std::mem::transmute::<[u32; 10], D3D12_SHADER_RESOURCE_VIEW_DESC>(view);
            self.device.CreateShaderResourceView(&texture.resource, Some(&desc), at);
        }
    }

    /// A write view of `texture` (`D3D12_UNORDERED_ACCESS_VIEW_DESC` in
    /// words).
    pub fn texture_write(&self, heap: &ShaderHeap, slot: u32, texture: &Texture, view: [u32; 10]) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        // SAFETY: as [`Gpu::texture_read`].
        unsafe {
            let desc = std::mem::transmute::<[u32; 10], D3D12_UNORDERED_ACCESS_VIEW_DESC>(view);
            self.device.CreateUnorderedAccessView(&texture.resource, None::<&ID3D12Resource>, Some(&desc), at);
        }
    }

    /// A read view of the bytes of `buffer` from `start`, which is a
    /// multiple of the view's alignment.
    pub fn buffer_read(&self, heap: &ShaderHeap, slot: u32, buffer: &Buffer, start: u64, view: &BufferView) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: if view.raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT(view.format as i32) },
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    FirstElement: start / u64::from(view.element),
                    NumElements: view.elements,
                    StructureByteStride: view.stride,
                    Flags: if view.raw { D3D12_BUFFER_SRV_FLAG_RAW } else { D3D12_BUFFER_SRV_FLAG_NONE },
                },
            },
        };
        // SAFETY: a slot of the heap (checked); a live buffer of ours that
        // holds the view's bytes from `start`.
        unsafe { self.device.CreateShaderResourceView(&buffer.resource, Some(&desc), at) };
    }

    /// A write view, as [`Gpu::buffer_read`].
    pub fn buffer_write(&self, heap: &ShaderHeap, slot: u32, buffer: &Buffer, start: u64, view: &BufferView) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: if view.raw { DXGI_FORMAT_R32_TYPELESS } else { DXGI_FORMAT(view.format as i32) },
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: start / u64::from(view.element),
                    NumElements: view.elements,
                    StructureByteStride: view.stride,
                    CounterOffsetInBytes: 0,
                    Flags: if view.raw { D3D12_BUFFER_UAV_FLAG_RAW } else { D3D12_BUFFER_UAV_FLAG_NONE },
                },
            },
        };
        // SAFETY: as [`Gpu::buffer_read`].
        unsafe {
            self.device.CreateUnorderedAccessView(&buffer.resource, None::<&ID3D12Resource>, Some(&desc), at);
        }
    }

    /// A sampler (`D3D12_SAMPLER_DESC` in words).
    pub fn sampler(&self, heap: &ShaderHeap, slot: u32, sampler: HostSampler) {
        let Some(at) = heap.at(slot) else {
            return;
        };
        // SAFETY: integers and floats of the same size (module notes); a
        // slot of the heap (checked).
        unsafe {
            let desc = std::mem::transmute::<HostSampler, D3D12_SAMPLER_DESC>(sampler);
            self.device.CreateSampler(&desc, at);
        }
    }
}

fn plain_sampler() -> D3D12_SAMPLER_DESC {
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: f32::MAX,
        ..Default::default()
    }
}

impl ShaderHeap {
    fn at(&self, slot: u32) -> Option<D3D12_CPU_DESCRIPTOR_HANDLE> {
        (slot < self.count).then(|| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.cpu + slot as usize * self.step as usize })
    }

    /// The card's handle of a slot, for a table of our own.
    pub(super) fn gpu(&self, slot: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.gpu + u64::from(slot.min(self.count - 1)) * u64::from(self.step) }
    }
}
