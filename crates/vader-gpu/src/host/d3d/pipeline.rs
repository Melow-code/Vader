//! Host root signatures and pipeline states, from plain data. Part of the
//! crate's `unsafe` module [`super`].
//!
//! # Why this is sound
//!
//! A creation call reads the structures it is given and the arrays they
//! point at, and keeps nothing of them. Every array here (parameters,
//! samplers, shader bytes, input elements and their names) is a local or a
//! borrowed argument that outlives the call. The fixed state arrives as
//! words: the structures it is turned into are made of integers, floats
//! and integer newtypes, of which every bit pattern is a value, and their
//! sizes are checked when this compiles (`transmute` refuses others).
#![allow(unsafe_code)]

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::PCSTR;

use super::{Gpu, Recorder, text};
use crate::command::RootView;
use crate::pipeline::InputElement;
use crate::pipeline::layout::{Param, RootLayout};
use crate::pipeline::state::HostState;
use victory_shader::HwStage;

/// A host pipeline with the root signature its root parameters follow.
pub struct Pipeline {
    pub(super) root: ID3D12RootSignature,
    pub(super) pso: ID3D12PipelineState,
}

/// The shaders of a graphics pipeline, as DXIL containers.
pub struct Shaders<'a> {
    pub vertex: &'a [u8],
    pub pixel: Option<&'a [u8]>,
    pub geometry: Option<&'a [u8]>,
}

fn visibility(stage: HwStage) -> D3D12_SHADER_VISIBILITY {
    match stage {
        HwStage::Vs => D3D12_SHADER_VISIBILITY_VERTEX,
        HwStage::Ps => D3D12_SHADER_VISIBILITY_PIXEL,
        _ => D3D12_SHADER_VISIBILITY_ALL,
    }
}

fn code(bytes: Option<&[u8]>) -> D3D12_SHADER_BYTECODE {
    bytes.map_or(D3D12_SHADER_BYTECODE::default(), |b| D3D12_SHADER_BYTECODE {
        pShaderBytecode: b.as_ptr().cast(),
        BytecodeLength: b.len(),
    })
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob owns this many bytes at this address for as long as
    // it lives, which the borrow ties the slice to.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }
}

impl Gpu {
    /// The root signature `layout` describes. Both heaps are indexed by
    /// the shaders directly, so no table is declared.
    fn root_signature(&self, layout: &RootLayout, compute: bool) -> Result<ID3D12RootSignature, String> {
        let params: Vec<D3D12_ROOT_PARAMETER1> = layout
            .params
            .iter()
            .map(|param| match *param {
                Param::UserData(stage, dwords) => D3D12_ROOT_PARAMETER1 {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: victory_shader::emit::USER_DATA_SPACE,
                            Num32BitValues: dwords,
                        },
                    },
                    ShaderVisibility: visibility(stage),
                },
                Param::View(kind, index) => D3D12_ROOT_PARAMETER1 {
                    ParameterType: match kind {
                        RootView::Constants => D3D12_ROOT_PARAMETER_TYPE_CBV,
                        RootView::Shader => D3D12_ROOT_PARAMETER_TYPE_SRV,
                        RootView::Unordered => D3D12_ROOT_PARAMETER_TYPE_UAV,
                    },
                    Anonymous: D3D12_ROOT_PARAMETER1_0 {
                        Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                            ShaderRegister: u32::from(index),
                            RegisterSpace: victory_shader::emit::ROOT_CBV_SPACE,
                            Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
                },
            })
            .collect();
        let samplers: Vec<D3D12_STATIC_SAMPLER_DESC> = layout
            .samplers
            .iter()
            .map(|(stage, register, s)| D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER(s.filter_for_host(self.aniso_point_mip) as i32),
                AddressU: D3D12_TEXTURE_ADDRESS_MODE(s.address[0] as i32),
                AddressV: D3D12_TEXTURE_ADDRESS_MODE(s.address[1] as i32),
                AddressW: D3D12_TEXTURE_ADDRESS_MODE(s.address[2] as i32),
                MipLODBias: s.mip_lod_bias,
                MaxAnisotropy: s.max_anisotropy,
                ComparisonFunc: D3D12_COMPARISON_FUNC(s.comparison as i32),
                BorderColor: D3D12_STATIC_BORDER_COLOR(s.border as i32),
                MinLOD: s.min_lod,
                MaxLOD: s.max_lod,
                ShaderRegister: *register,
                RegisterSpace: victory_shader::emit::SAMPLER_SPACE,
                ShaderVisibility: visibility(*stage),
            })
            .collect();
        let heaps = D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED
            | D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED;
        let flags = if compute { heaps } else { heaps | D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT };
        self.serialized_root(&params, &samplers, flags)
    }

    /// A root signature of these parameters.
    pub(super) fn serialized_root(
        &self,
        params: &[D3D12_ROOT_PARAMETER1],
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
        flags: D3D12_ROOT_SIGNATURE_FLAGS,
    ) -> Result<ID3D12RootSignature, String> {
        let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
            Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
            Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                    NumParameters: params.len() as u32,
                    pParameters: params.as_ptr(),
                    NumStaticSamplers: samplers.len() as u32,
                    pStaticSamplers: samplers.as_ptr(),
                    Flags: flags,
                },
            },
        };
        let mut blob: Option<ID3DBlob> = None;
        let mut why: Option<ID3DBlob> = None;
        // SAFETY: the description points at live slices; out-parameters of
        // ours.
        let made = unsafe { D3D12SerializeVersionedRootSignature(&desc, &mut blob, Some(&mut why)) };
        if let Err(error) = made {
            let said = why.map_or_else(String::new, |b| String::from_utf8_lossy(blob_bytes(&b)).into_owned());
            return Err(format!("root signature: {} {said}", text(error)));
        }
        let blob = blob.ok_or("root signature: no bytes came back")?;
        // SAFETY: a creation call on our device with the blob's own bytes.
        unsafe { self.device.CreateRootSignature(0, blob_bytes(&blob)) }.map_err(|e| format!("root signature: {}", text(e)))
    }

    /// A graphics pipeline. `kind` is the topology type (1 points, 2 lines,
    /// 3 triangles).
    pub fn graphics(
        &self,
        layout: &RootLayout,
        state: &HostState,
        shaders: &Shaders<'_>,
        input: &[InputElement],
        kind: u32,
    ) -> Result<Pipeline, String> {
        let root = self.root_signature(layout, false)?;
        let names: Vec<std::ffi::CString> = input
            .iter()
            .map(|e| std::ffi::CString::new(e.semantic.as_str()).map_err(|_| "a semantic name with a NUL in it".to_owned()))
            .collect::<Result<_, _>>()?;
        let elements: Vec<D3D12_INPUT_ELEMENT_DESC> = input
            .iter()
            .zip(&names)
            .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
                SemanticName: PCSTR(name.as_ptr().cast()),
                SemanticIndex: e.index,
                Format: DXGI_FORMAT(crate::pipeline::state::pc_format(e.format) as i32),
                InputSlot: e.slot,
                AlignedByteOffset: e.offset,
                InputSlotClass: if e.per_instance {
                    D3D12_INPUT_CLASSIFICATION_PER_INSTANCE_DATA
                } else {
                    D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA
                },
                InstanceDataStepRate: e.step_rate,
            })
            .collect();
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed copy of the interface pointer for the call
            // below, never released (the field is `ManuallyDrop`).
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            VS: code(Some(shaders.vertex)),
            PS: code(shaders.pixel),
            GS: code(shaders.geometry),
            // SAFETY: integers and integer newtypes of the same size
            // (module notes).
            BlendState: unsafe { std::mem::transmute::<[u32; crate::pipeline::state::BLEND_WORDS], D3D12_BLEND_DESC>(state.blend) },
            SampleMask: state.sample_mask,
            // SAFETY: as above.
            RasterizerState: unsafe {
                std::mem::transmute::<[u32; crate::pipeline::state::RASTERIZER_WORDS], D3D12_RASTERIZER_DESC>(state.rasterizer)
            },
            // SAFETY: as above.
            DepthStencilState: unsafe {
                std::mem::transmute::<[u32; crate::pipeline::state::DEPTH_WORDS], D3D12_DEPTH_STENCIL_DESC>(state.depth)
            },
            InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: elements.as_ptr(), NumElements: elements.len() as u32 },
            IBStripCutValue: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(state.strip_cut as i32),
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE(kind as i32),
            NumRenderTargets: state.targets.len() as u32,
            DSVFormat: DXGI_FORMAT(state.depth_format as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        for (slot, &format) in desc.RTVFormats.iter_mut().zip(&state.targets) {
            *slot = DXGI_FORMAT(format as i32);
        }
        // SAFETY: the description points at live data (module notes).
        let pso: ID3D12PipelineState =
            unsafe { self.device.CreateGraphicsPipelineState(&desc) }.map_err(|e| format!("pipeline state: {}", text(e)))?;
        Ok(Pipeline { root, pso })
    }
}

impl Recorder {
    /// The pipeline of the draws that follow. The heaps must be set before
    /// it: its root signature says that shaders index them.
    pub fn set_pipeline(&self, pipeline: &Pipeline) {
        // SAFETY: an open list; live objects the caller holds until the
        // list has run.
        unsafe {
            self.list.SetGraphicsRootSignature(&pipeline.root);
            self.list.SetPipelineState(&pipeline.pso);
        }
    }
}

impl Gpu {
    /// A compute pipeline.
    pub fn compute(&self, layout: &RootLayout, shader: &[u8]) -> Result<Pipeline, String> {
        let root = self.root_signature(layout, true)?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed copy of the interface pointer for the call
            // below, never released (the field is `ManuallyDrop`).
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            CS: code(Some(shader)),
            ..Default::default()
        };
        // SAFETY: the description points at live data (module notes).
        let pso: ID3D12PipelineState =
            unsafe { self.device.CreateComputePipelineState(&desc) }.map_err(|e| format!("compute pipeline: {}", text(e)))?;
        Ok(Pipeline { root, pso })
    }
}

impl Recorder {
    /// A dispatch with its pipeline, user data and root views; the heaps
    /// are set.
    pub fn dispatch(&self, pipeline: &Pipeline, constants: &[(u32, Vec<u32>)], views: &[(u32, RootView, u64)], groups: [u32; 3]) {
        // SAFETY: an open list; live objects the caller holds; parameters
        // of the layout the signature was made from; addresses of live
        // buffers of ours.
        unsafe {
            self.list.SetComputeRootSignature(&pipeline.root);
            self.list.SetPipelineState(&pipeline.pso);
            for (param, words) in constants {
                self.list.SetComputeRoot32BitConstants(*param, words.len() as u32, words.as_ptr().cast(), 0);
            }
            for &(param, kind, address) in views {
                match kind {
                    RootView::Constants => self.list.SetComputeRootConstantBufferView(param, address),
                    RootView::Shader => self.list.SetComputeRootShaderResourceView(param, address),
                    RootView::Unordered => self.list.SetComputeRootUnorderedAccessView(param, address),
                }
            }
            self.list.Dispatch(groups[0], groups[1], groups[2]);
        }
    }
}
