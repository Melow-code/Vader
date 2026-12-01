//! Host D3D12 and DXGI, behind safe types. One of the crate's `unsafe`
//! modules, with [`super::raw`].
//!
//! # Why this is sound
//!
//! Every D3D12 call is `unsafe` in the `windows` crate because it trusts
//! its arguments: interface pointers must be live objects of the right
//! type, structures must be valid, and resources named by a recorded
//! command must stay alive until the queue has run it. Here:
//!
//! * interfaces are owned, counted wrappers (`ID3D12Device` and the
//!   rest), created in this module and never made from raw pointers;
//! * structures are built in the function that passes them, from plain
//!   values;
//! * the lifetime rule is kept by the caller with a type, not by care:
//!   [`super::Host`] holds every step of a submission (and so every
//!   resource it names) until the fence of that submission is reached;
//! * a list is only recorded between [`Gpu::open`] and [`Gpu::run`], by
//!   the one thread that holds the host's lock.
#![allow(unsafe_code)]

use std::sync::Mutex;

use windows::Win32::Foundation::{HANDLE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

use crate::abi::layout::Rect;

mod pipeline;

pub use pipeline::{Pipeline, Shaders};

/// The state a texture rests in between the commands that use it: read
/// by shaders. The title's own barriers name console states, which are
/// looser than the host's, so the host moves a texture out of this state
/// for a command and back after it.
const REST: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(0x40 | 0x80);

fn text(error: windows::core::Error) -> String {
    format!("{:#010x} {}", error.code().0, error.message())
}

pub struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    /// Reaches a submission's serial when the queue has run it.
    fence: ID3D12Fence,
    factory: IDXGIFactory4,
    /// Whether the host filters anisotropically with point mips.
    aniso_point_mip: bool,
}

/// A host list and the allocator its commands live in.
pub struct Recorder {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
}

/// A host texture and the state the last recorded command left it in.
pub struct Texture {
    resource: ID3D12Resource,
    state: Mutex<D3D12_RESOURCE_STATES>,
    pub width: u32,
    pub height: u32,
    pub format: u32,
}

/// A few render target view slots, used round-robin: a view is made
/// right before the command that uses it, which reads it when recorded.
pub struct TargetViews {
    heap: ID3D12DescriptorHeap,
    step: usize,
    next: Mutex<usize>,
    count: usize,
}

pub struct Swap {
    chain: IDXGISwapChain3,
    buffers: Vec<Texture>,
    pub width: u32,
    pub height: u32,
}

/// A feature query into a structure of ours; `false` if the runtime does
/// not know it.
///
/// # Safety
///
/// `T` is the structure the query documents.
unsafe fn feature<T>(device: &ID3D12Device, query: D3D12_FEATURE, into: &mut T) -> bool {
    // SAFETY: the structure is ours, of the size given.
    unsafe { device.CheckFeatureSupport(query, std::ptr::from_mut(into).cast(), size_of::<T>() as u32) }.is_ok()
}

impl Gpu {
    /// The default adapter's device, a direct queue and its fence.
    pub fn new() -> Result<Gpu, String> {
        // SAFETY: plain creation calls with out-parameters of ours (module
        // notes).
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(text)?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None::<&windows::core::IUnknown>, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(text)?;
            let device = device.ok_or("D3D12CreateDevice gave no device")?;
            let desc = D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() };
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&desc).map_err(text)?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(text)?;
            let mut options19 = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
            let aniso_point_mip = feature(&device, D3D12_FEATURE_D3D12_OPTIONS19, &mut options19)
                && options19.AnisoFilterWithPointMipSupported.as_bool();
            let mut options1 = D3D12_FEATURE_DATA_D3D12_OPTIONS1::default();
            if feature(&device, D3D12_FEATURE_D3D12_OPTIONS1, &mut options1) {
                // Which forms of the console's wave64 programs the
                // translator may choose depends on the host's waves.
                victory_shader::emit::set_host_max_wave(options1.WaveLaneCountMax);
            }
            tracing::info!(
                waves = format_args!("{} to {}", options1.WaveLaneCountMin, options1.WaveLaneCountMax),
                aniso_point_mip,
                "vader-gpu: host device"
            );
            Ok(Gpu { device, queue, fence, factory, aniso_point_mip })
        }
    }

    pub fn completed(&self) -> u64 {
        // SAFETY: a plain query on our fence.
        unsafe { self.fence.GetCompletedValue() }
    }

    /// Returns when the fence has reached `value`: with a null event the
    /// call itself waits.
    pub fn wait(&self, value: u64) {
        // SAFETY: our fence; a null event makes the call block.
        if let Err(error) = unsafe { self.fence.SetEventOnCompletion(value, HANDLE::default()) } {
            tracing::error!(error = %text(error), value, "vader-gpu: waiting for the host fence failed");
        }
    }

    /// The fence takes `value` when the queue has run what it was given.
    pub fn signal(&self, value: u64) {
        // SAFETY: our queue and fence.
        if let Err(error) = unsafe { self.queue.Signal(&self.fence, value) } {
            tracing::error!(error = %text(error), value, "vader-gpu: the host queue's signal failed");
        }
    }

    pub fn removed_reason(&self) -> i32 {
        // SAFETY: a plain query.
        unsafe { self.device.GetDeviceRemovedReason() }.map_or_else(|e| e.code().0, |()| 0)
    }

    /// A new list, open for recording.
    pub fn recorder(&self) -> Result<Recorder, String> {
        // SAFETY: creation calls on our device.
        unsafe {
            let allocator: ID3D12CommandAllocator =
                self.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(text)?;
            let list: ID3D12GraphicsCommandList = self
                .device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None::<&ID3D12PipelineState>)
                .map_err(text)?;
            Ok(Recorder { allocator, list })
        }
    }

    /// Opens a recorder whose earlier commands the queue has finished
    /// (the caller takes it from a pool ordered by fence).
    pub fn open(&self, recorder: &Recorder) -> Result<(), String> {
        // SAFETY: the caller only passes recorders whose submission has
        // completed, which is when an allocator may be reset.
        unsafe {
            recorder.allocator.Reset().map_err(text)?;
            recorder.list.Reset(&recorder.allocator, None::<&ID3D12PipelineState>).map_err(text)
        }
    }

    /// Closes the list and gives it to the queue.
    pub fn run(&self, recorder: &Recorder) -> Result<(), String> {
        // SAFETY: an open list of ours; the caller keeps what its commands
        // name alive until the fence behind this execution.
        unsafe {
            recorder.list.Close().map_err(text)?;
            let list: ID3D12CommandList = recorder.list.cast().map_err(text)?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
        }
        Ok(())
    }

    /// A texture the card owns (a render target of the title).
    pub fn target(&self, format: u32, width: u32, height: u32, mips: u16, layers: u16) -> Result<Texture, String> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(width),
            Height: height,
            DepthOrArraySize: layers.max(1),
            MipLevels: mips.max(1),
            Format: DXGI_FORMAT(format as i32),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: structures of ours; an out-parameter of ours.
        unsafe { self.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, REST, None, &mut resource) }
            .map_err(text)?;
        let resource = resource.ok_or("no resource came back")?;
        Ok(Texture { resource, state: Mutex::new(REST), width, height, format })
    }

    pub fn target_views(&self, count: usize) -> Result<TargetViews, String> {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: count as u32,
            ..Default::default()
        };
        // SAFETY: creation and a plain query on our device.
        unsafe {
            let heap: ID3D12DescriptorHeap = self.device.CreateDescriptorHeap(&desc).map_err(text)?;
            let step = self.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
            Ok(TargetViews { heap, step, next: Mutex::new(0), count })
        }
    }

    /// A view of mip `mip`, layer `slice` of `texture` as `format` (0: the
    /// texture's own), in the next slot of `views`.
    pub fn target_view(&self, views: &TargetViews, texture: &Texture, format: u32, mip: u32, slice: u32) -> TargetHandle {
        let slot = {
            let mut next = views.next.lock().unwrap_or_else(|e| e.into_inner());
            *next = (*next + 1) % views.count;
            *next
        };
        let format = DXGI_FORMAT(if format == 0 { texture.format } else { format } as i32);
        let desc = D3D12_RENDER_TARGET_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_RENDER_TARGET_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_RTV { MipSlice: mip, FirstArraySlice: slice, ArraySize: 1, PlaneSlice: 0 },
            },
        };
        // SAFETY: our heap's start plus a slot inside it; a live texture.
        unsafe {
            let mut handle = views.heap.GetCPUDescriptorHandleForHeapStart();
            handle.ptr += slot * views.step;
            self.device.CreateRenderTargetView(&texture.resource, Some(&desc), handle);
            TargetHandle(handle)
        }
    }

    /// A swap chain on `window`, of the plane's size: DXGI stretches it to
    /// the window, so a plane is shown whole whatever the window's size.
    pub fn swap(&self, window: isize, width: u32, height: u32) -> Result<Swap, String> {
        const BUFFERS: u32 = 2;
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT(28),
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: BUFFERS,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        // SAFETY: the window handle was found among this process's
        // windows just now; the description is ours.
        unsafe {
            let chain = self
                .factory
                .CreateSwapChainForHwnd(&self.queue, HWND(window as *mut _), &desc, None, None::<&IDXGIOutput>)
                .map_err(text)?;
            let chain: IDXGISwapChain3 = chain.cast().map_err(text)?;
            let mut buffers = Vec::new();
            for i in 0..BUFFERS {
                let resource: ID3D12Resource = chain.GetBuffer(i).map_err(text)?;
                let state = Mutex::new(D3D12_RESOURCE_STATE_PRESENT);
                buffers.push(Texture { resource, state, width, height, format: 28 });
            }
            Ok(Swap { chain, buffers, width, height })
        }
    }
}

/// A render target view handle, valid for the next recorded command.
#[derive(Clone, Copy)]
pub struct TargetHandle(D3D12_CPU_DESCRIPTOR_HANDLE);

impl Recorder {
    /// Moves `texture` to `to`, if it is not there.
    fn transition(&self, texture: &Texture, to: D3D12_RESOURCE_STATES) {
        let mut state = texture.state.lock().unwrap_or_else(|e| e.into_inner());
        if *state == to {
            return;
        }
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: a borrowed copy of the interface pointer for
                    // the call below, never released (the field is
                    // `ManuallyDrop` and the barrier is dropped without
                    // running it).
                    pResource: unsafe { std::mem::transmute_copy(&texture.resource) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: *state,
                    StateAfter: to,
                }),
            },
        };
        // SAFETY: an open list; the barrier names a live texture.
        unsafe { self.list.ResourceBarrier(&[barrier]) };
        *state = to;
    }

    /// Clears a target through `view`, and leaves the texture at rest.
    pub fn clear(&self, texture: &Texture, view: TargetHandle, color: [f32; 4], rects: &[Rect]) {
        self.transition(texture, D3D12_RESOURCE_STATE_RENDER_TARGET);
        let rects: Vec<RECT> =
            rects.iter().map(|r| RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }).collect();
        // SAFETY: an open list; the view was made for this texture.
        unsafe { self.list.ClearRenderTargetView(view.0, &color, (!rects.is_empty()).then_some(&rects[..])) };
        self.transition(texture, REST);
    }

    /// Copies the whole of `plane` into `back`, and leaves `back` ready to
    /// be shown.
    pub fn show(&self, plane: &Texture, back: &Texture) {
        self.transition(plane, D3D12_RESOURCE_STATE_COPY_SOURCE);
        self.transition(back, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: an open list; two live textures of one size and one
        // format family (the caller checked).
        unsafe { self.list.CopyResource(&back.resource, &plane.resource) };
        self.transition(back, D3D12_RESOURCE_STATE_PRESENT);
        self.transition(plane, REST);
    }
}

impl Swap {
    /// The buffer the next present shows.
    pub fn back(&self) -> &Texture {
        // SAFETY: a plain query on our swap chain.
        let index = unsafe { self.chain.GetCurrentBackBufferIndex() } as usize;
        &self.buffers[index % self.buffers.len()]
    }

    /// Shows the back buffer. No wait for the display: the title paces
    /// its frames itself (`crate::frame`).
    pub fn present(&self) -> Result<(), String> {
        // SAFETY: our swap chain.
        unsafe { self.chain.Present(0, DXGI_PRESENT(0)) }.ok().map_err(text)
    }
}
