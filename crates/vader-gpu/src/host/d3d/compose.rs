//! Two presented planes as one picture. Part of the crate's `unsafe`
//! module [`super`].
//!
//! Forced by the title: from its first frame it presents two planes, the
//! scene and the interface over it, each in its own texture (`t011-a.log`,
//! 20:51:03: "compositing two planes (overlay active)", both R8G8B8A8,
//! 2560x1440). The console's display blends them. The formula is the one
//! `victory-gpu/src/compose.rs` found to match: the interface's colour is
//! already multiplied by its alpha, so it is added to what its alpha
//! leaves of the scene. A value that is no number comes out as one, not as
//! black.
//!
//! # Why this is sound
//!
//! The source text is a constant of ours; the compiler's blobs live
//! through the calls that read them; descriptors go into slots the caller
//! took for this submission.
#![allow(unsafe_code)]

use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::{PCSTR, s};

use super::{Gpu, Pipeline, Recorder, ShaderHeap, text};

const SOURCE: &str = r"
Texture2D<float4> scene : register(t0);
Texture2D<float4> over : register(t1);
SamplerState smooth_ : register(s0);
struct V { float4 at : SV_Position; float2 uv : TEXCOORD0; };
V vs(uint id : SV_VertexID) {
    V v;
    v.uv = float2((id << 1) & 2, id & 2);
    v.at = float4(v.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return v;
}
float clean(float x) { return (asuint(x) & 0x7FFFFFFFu) > 0x7F800000u ? 1.0 : saturate(x); }
float4 ps(V v) : SV_Target {
    float4 s = scene.SampleLevel(smooth_, v.uv, 0);
    float4 o = over.SampleLevel(smooth_, v.uv, 0);
    float3 c = o.rgb + s.rgb * (1 - clean(o.a));
    return float4(clean(c.r), clean(c.g), clean(c.b), 1);
}
";

fn compile(entry: PCSTR, target: PCSTR) -> Result<ID3DBlob, String> {
    let mut made: Option<ID3DBlob> = None;
    let mut why: Option<ID3DBlob> = None;
    // SAFETY: our own source and NUL-terminated names; out-parameters of
    // ours.
    let hr = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            s!("compose"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut made,
            Some(&mut why),
        )
    };
    hr.map_err(text)?;
    made.ok_or_else(|| "the compiler gave no code".to_owned())
}

fn code(blob: &ID3DBlob) -> D3D12_SHADER_BYTECODE {
    // SAFETY: plain queries on a live blob, which outlives the pipeline's
    // creation.
    unsafe { D3D12_SHADER_BYTECODE { pShaderBytecode: blob.GetBufferPointer(), BytecodeLength: blob.GetBufferSize() } }
}

impl Gpu {
    /// The pipeline that puts an interface plane over a scene plane, into
    /// a target of `format`.
    pub fn composer(&self, format: u32) -> Result<Pipeline, String> {
        let (vs, ps) = (compile(s!("vs"), s!("vs_5_0"))?, compile(s!("ps"), s!("ps_5_0"))?);
        let range = D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
            OffsetInDescriptorsFromTableStart: 0,
        };
        let params = [D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &range },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        }];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let root = self.serialized_root(&params, &[sampler], D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
        let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed copy for the call below, never released.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            VS: code(&vs),
            PS: code(&ps),
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            NumRenderTargets: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        desc.RTVFormats[0] = DXGI_FORMAT(format as i32);
        desc.BlendState.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
        // SAFETY: the description points at live data.
        let pso = unsafe { self.device.CreateGraphicsPipelineState(&desc) }.map_err(text)?;
        Ok(Pipeline { root, pso })
    }
}

impl Recorder {
    /// Draws the composition: the heap is set, its slots `first` and the
    /// next show the scene and the interface, and the target is set.
    pub fn compose(&self, pipeline: &Pipeline, heap: &ShaderHeap, first: u32) {
        self.set_pipeline(pipeline);
        // SAFETY: an open list with the heap and the target set.
        unsafe {
            self.list.SetGraphicsRootDescriptorTable(0, heap.gpu(first));
            self.list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.list.DrawInstanced(3, 1, 0, 0);
        }
    }
}
