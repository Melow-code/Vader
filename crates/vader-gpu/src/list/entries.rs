//! The list's call table, slot by slot.

use super::*;

extern "system" fn query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<List>(this, wanted, out)
}
extern "system" fn release(this: This) -> u32 {
    object::release::<List>(this)
}
extern "system" fn list_type(this: This) -> u32 {
    census::called(census::Kind::List, 8);
    object::cast::<List>(this).map_or(0, |l| l.kind)
}
extern "system" fn close(this: This) -> Hresult {
    census::called(census::Kind::List, 9);
    let Some(list) = object::cast::<List>(this) else {
        return E_INVALIDARG;
    };
    match list.recorder.lock().unwrap_or_else(|e| e.into_inner()).close() {
        Ok(recording) => {
            *list.closed.lock().unwrap_or_else(|e| e.into_inner()) = Some(recording);
            S_OK
        }
        Err(_) => E_INVALIDARG,
    }
}
extern "system" fn reset(this: This, _allocator: This, pipeline: This) -> Hresult {
    census::called(census::Kind::List, 10);
    match object::cast::<List>(this) {
        Some(list) => {
            list.reset(pipeline);
            S_OK
        }
        None => E_INVALIDARG,
    }
}
/// `ResetX(allocator, pipeline, flags)`; the flags tune the console's
/// command memory, which we do not have.
extern "system" fn reset_x(this: This, allocator: This, pipeline: This, _flags: u32) -> Hresult {
    census::called(census::Kind::List, 137);
    reset(this, allocator, pipeline)
}
extern "system" fn draw(this: This, vertices: u32, instances: u32, first_vertex: u32, first_instance: u32) {
    record(this, 12, Command::Draw { vertices, instances, first_vertex, first_instance });
}
extern "system" fn draw_indexed(
    this: This,
    indices: u32,
    instances: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
) {
    record(this, 13, Command::DrawIndexed { indices, instances, first_index, base_vertex, first_instance });
}
extern "system" fn dispatch(this: This, x: u32, y: u32, z: u32) {
    record(this, 14, Command::Dispatch { count: [x, y, z], threads: false });
}
/// `DispatchX(x, y, z, flags)`: flag 0x20 counts threads, not groups
/// (`victory-gpu`'s `THREAD_DIMENSIONS`).
extern "system" fn dispatch_x(this: This, x: u32, y: u32, z: u32, flags: u32) {
    record(this, 78, Command::Dispatch { count: [x, y, z], threads: flags & 0x20 != 0 });
}
extern "system" fn topology(this: This, topology: u32) {
    record(this, 20, Command::Topology(topology));
}
extern "system" fn viewports(this: This, count: u32, viewports: *const Viewport) {
    record(this, 21, Command::Viewports(read::array(viewports, count.min(16))));
}
extern "system" fn scissors(this: This, count: u32, rects: *const Rect) {
    record(this, 22, Command::Scissors(read::array(rects, count.min(16))));
}
extern "system" fn blend_factor(this: This, factor: *const [f32; 4]) {
    record(this, 23, Command::BlendFactor(read::value(factor).unwrap_or([1.0; 4])));
}
extern "system" fn stencil_ref(this: This, reference: u32) {
    record(this, 24, Command::StencilRef(reference));
}
extern "system" fn set_pipeline(this: This, pipeline: This) {
    record(this, 25, Command::SetPipeline(Ref::of(pipeline)));
}
extern "system" fn depth_bounds(this: This, min: f32, max: f32) {
    record(this, 68, Command::DepthBounds { min, max });
}
/// `OMSetSampleMaskX(mask)`, from the title's own state flush.
extern "system" fn sample_mask(this: This, mask: u64) {
    record(this, 142, Command::SampleMask(mask));
}
/// State that changes when or how finely pixels are shaded and not which
/// (depth order, shading rate): the title sets it in front of its draws,
/// and the old runtime draws without it.
extern "system" fn shading_hint<const SLOT: usize>(_: This) {
    census::called(census::Kind::List, SLOT);
}
/// `ResourceBarrier` and the enhanced `Barrier`: see the module notes.
extern "system" fn barrier<const SLOT: usize>(_: This, _count: u32, _barriers: *const u8) {
    census::called(census::Kind::List, SLOT);
}
/// The view heap and the sampler heap, in any order.
extern "system" fn heaps(this: This, count: u32, heaps: *const u64) {
    let (mut views, mut samplers) = (None, None);
    for heap in read::array(heaps, count.min(4)) {
        if let Some(heap) = Ref::<descriptor::Heap>::of(heap as This) {
            if heap.is_samplers() {
                samplers = Some(heap);
            } else {
                views = Some(heap);
            }
        }
    }
    record(this, 32, Command::SetHeaps { views, samplers });
}
/// Setting a root signature changes nothing we draw with
/// (`crate::root`).
extern "system" fn root_signature<const SLOT: usize>(_: This, _signature: This) {
    census::called(census::Kind::List, SLOT);
}
extern "system" fn compute_table(this: This, slot: u32, handle: u64) {
    record(this, 35, Command::RootTable { bind: Bind::Compute, slot, handle });
}
extern "system" fn graphics_table(this: This, slot: u32, handle: u64) {
    record(this, 36, Command::RootTable { bind: Bind::Graphics, slot, handle });
}
extern "system" fn compute_constant(this: This, slot: u32, value: u32, offset: u32) {
    record(this, 37, Command::RootConstants { bind: Bind::Compute, slot, offset, values: vec![value] });
}
extern "system" fn graphics_constant(this: This, slot: u32, value: u32, offset: u32) {
    record(this, 38, Command::RootConstants { bind: Bind::Graphics, slot, offset, values: vec![value] });
}
extern "system" fn compute_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    let values = read::array(values, count.min(64));
    record(this, 39, Command::RootConstants { bind: Bind::Compute, slot, offset, values });
}
extern "system" fn graphics_constants(this: This, slot: u32, count: u32, values: *const u32, offset: u32) {
    let values = read::array(values, count.min(64));
    record(this, 40, Command::RootConstants { bind: Bind::Graphics, slot, offset, values });
}
/// The six root view setters, 41 to 46: constants, shader, unordered,
/// each for compute (odd slot) then graphics (even slot).
extern "system" fn root_view<const SLOT: usize>(this: This, slot: u32, address: u64) {
    let bind = if SLOT.is_multiple_of(2) { Bind::Graphics } else { Bind::Compute };
    let kind = match (SLOT - 41) / 2 {
        0 => RootView::Constants,
        1 => RootView::Shader,
        _ => RootView::Unordered,
    };
    record(this, SLOT, Command::RootView { bind, slot, kind, address });
}
extern "system" fn index_buffer(this: This, view: *const IndexView) {
    record(this, 47, Command::IndexBuffer(read::value(view).filter(|v| v.address != 0)));
}
/// A null array unbinds `count` buffers from `start`.
extern "system" fn vertex_buffers(this: This, start: u32, count: u32, views: *const VertexView) {
    let count = count.min(32);
    let views = if views.is_null() { vec![VertexView::default(); count as usize] } else { read::array(views, count) };
    record(this, 48, Command::VertexBuffers { start, views });
}
/// `OMSetRenderTargets(count, handles, one range, depth)`: the views are
/// read now, as D3D12 reads them at the call. A handle that holds no
/// target of ours is recorded as a missing piece.
extern "system" fn targets(this: This, count: u32, handles: *const u64, one_range: i32, depth: *const u64) {
    let count = count.min(8);
    let handles: Vec<u64> = match (one_range != 0, read::value(handles)) {
        (true, Some(first)) => (0..u64::from(count)).map(|i| first + i * 128).collect(),
        _ => read::array(handles, count),
    };
    let mut refused = None;
    let mut view = |handle: u64| match descriptor::target_at(handle) {
        Ok(view) => Some(view),
        Err(why) => {
            refused = Some(why);
            None
        }
    };
    let colors = handles.iter().map(|&h| if h == 0 { None } else { view(h) }).collect();
    let depth = read::value(depth).filter(|&h| h != 0).and_then(&mut view);
    if let Some(why) = refused {
        census::unsupported_use(census::Kind::List, 50, format_args!("{why}"));
        record(this, 50, Command::Unserved { kind: census::Kind::List, slot: 50 });
        return;
    }
    record(this, 50, Command::Targets { colors, depth });
}
extern "system" fn clear_dsv(this: This, handle: u64, flags: u32, depth: f32, stencil: u8, count: u32, rects: *const Rect) {
    let command = match descriptor::target_at(handle) {
        Ok(target) => Command::ClearDepth { target, flags, depth, stencil, rects: read::array(rects, count.min(64)) },
        Err(why) => {
            census::unsupported_use(census::Kind::List, 51, format_args!("{why}"));
            Command::Unserved { kind: census::Kind::List, slot: 51 }
        }
    };
    record(this, 51, command);
}
extern "system" fn clear_rtv(this: This, handle: u64, color: *const [f32; 4], count: u32, rects: *const Rect) {
    let command = match descriptor::target_at(handle) {
        Ok(target) => Command::ClearColor {
            target,
            color: read::value(color).unwrap_or_default(),
            rects: read::array(rects, count.min(64)),
        },
        Err(why) => {
            census::unsupported_use(census::Kind::List, 52, format_args!("{why}"));
            Command::Unserved { kind: census::Kind::List, slot: 52 }
        }
    };
    record(this, 52, command);
}
extern "system" fn write32(this: This, address: u64, value: u32, _flush: u32, _flags: u32) {
    record(this, 69, Command::WriteValue { address, what: Written::Value(u64::from(value)), wide: false });
}
/// Flags 1 and 2 ask for the card's and the CPU's clock in place of the
/// value (`victory-gpu`'s `write64`).
extern "system" fn write64(this: This, address: u64, value: u64, _flush: u32, flags: u32) {
    let what = match flags {
        1 => Written::GpuTimestamp,
        2 => Written::SystemTimestamp,
        _ => Written::Value(value),
    };
    record(this, 70, Command::WriteValue { address, what, wide: true });
}
extern "system" fn wait32(this: This, address: u64, comparison: u32, reference: u64) {
    record(this, 71, Command::WaitValue { address, comparison, reference, wide: false });
}
extern "system" fn wait64(this: This, address: u64, comparison: u32, reference: u64) {
    record(this, 72, Command::WaitValue { address, comparison, reference, wide: true });
}
/// `ResolveQueryData(heap, type, first, count, buffer, offset)`: no query
/// runs on the host, so each result is written as the old runtime writes
/// it (`victory-gpu`'s `resolve_queries`): the card's clock for a
/// timestamp, "many samples passed" for occlusion, so that the title culls
/// nothing by a query. Written at the bottom of the pipe, as any value.
extern "system" fn resolve_queries(
    this: This,
    _heap: This,
    kind: u32,
    _first: u32,
    count: u32,
    buffer: This,
    offset: u64,
) {
    let (what, bytes) = match kind {
        0 => (Written::Value(1 << 20), 8),
        1 => (Written::Value(1), 8),
        2 => (Written::GpuTimestamp, 8),
        3 => (Written::Value(0), 88),
        _ => (Written::Value(0), 16),
    };
    let end = offset.saturating_add(u64::from(count) * bytes);
    let Some(buffer) = object::cast::<crate::resource::Resource>(buffer).filter(|b| b.is_buffer() && end <= b.desc().width) else {
        census::unsupported_use(census::Kind::List, 30, format_args!("{count} results of kind {kind} past their buffer"));
        return;
    };
    census::called(census::Kind::List, 30);
    let start = buffer.span().start + offset;
    let Some(list) = object::cast::<List>(this) else {
        return;
    };
    for i in 0..u64::from(count) {
        for piece in 0..bytes / 8 {
            let what = if piece == 0 { what } else { Written::Value(0) };
            list.record(Command::WriteValue { address: start + i * bytes + piece * 8, what, wide: true });
        }
    }
}
/// `CopyBufferRegion(to, offset, from, offset, length)`: both buffers are
/// title memory, so it is a copy of memory.
extern "system" fn copy_buffer(this: This, to: This, to_offset: u64, from: This, from_offset: u64, len: u64) {
    let at = |buffer: This, offset: u64| {
        let buffer = object::cast::<crate::resource::Resource>(buffer)?;
        let inside = offset.checked_add(len).is_some_and(|end| end <= buffer.desc().width);
        (buffer.is_buffer() && inside).then(|| buffer.span().start + offset)
    };
    match (at(to, to_offset), at(from, from_offset)) {
        (Some(to), Some(from)) => record(this, 15, Command::CopyMemory { to, from, len }),
        _ => {
            census::unsupported_use(census::Kind::List, 15, format_args!("{len} bytes past a buffer, or not of one"));
            record(this, 15, Command::Unserved { kind: census::Kind::List, slot: 15 });
        }
    }
}
/// The console's copy of memory by address `(to, from, length, flags)`.
extern "system" fn copy_memory(this: This, to: u64, from: u64, len: u64, _flags: u32) {
    record(this, 60, Command::CopyMemory { to, from, len });
}
/// Pipeline syncs at the top and bottom of the pipe: they order work
/// between the console's queues; ours run in one line already.
extern "system" fn sync<const SLOT: usize>(_: This, _flags: u32, _control: u32, _address: u64, _size: u64) {
    census::called(census::Kind::List, SLOT);
}
/// `AllocateFromCommandAllocatorX(size, alignment)`: memory for the title
/// to fill and name in this list's commands.
extern "system" fn allocate_upload(this: This, size: u64, alignment: u64) -> u64 {
    census::called(census::Kind::List, 148);
    let Some(list) = object::cast::<List>(this) else {
        return 0;
    };
    let Some(block) = Block::zeroed(size, alignment.max(16)) else {
        return 0;
    };
    let at = block.span().start;
    list.uploads.lock().unwrap_or_else(|e| e.into_inner()).push(block);
    at
}

/// A call we do not serve whose effect a later draw could show (a copy, a
/// dispatch, a state we do not apply): said once, and recorded so that
/// the draws behind it are dropped.
extern "system" fn unserved<const SLOT: usize>(this: This, a: usize, b: usize, c: usize) -> Hresult {
    census::unsupported(census::Kind::List, SLOT, [a, b, c], "not written yet; draws recorded after it are dropped");
    if let Some(list) = object::cast::<List>(this) {
        list.record(Command::Unserved { kind: census::Kind::List, slot: SLOT });
    }
    E_NOTIMPL
}

/// A call we do not serve that no draw can show (query marks, markers,
/// hints): said once, counted, and nothing else.
extern "system" fn noted<const SLOT: usize>(_: This, a: usize, b: usize, c: usize) -> Hresult {
    census::unsupported(census::Kind::List, SLOT, [a, b, c], "not written yet; it changes no picture");
    0
}

macro_rules! unserved {
    ($($slot:literal)*) => { [$(($slot, unserved::<$slot> as Slot)),*] };
}

/// Every slot from 11 on starts as [`unserved`], so that a list call we
/// know nothing of still marks its recording.
const UNSERVED: [(usize, Slot); 149] = unserved!(
    11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32 33 34 35 36 37 38 39 40
    41 42 43 44 45 46 47 48 49 50 51 52 53 54 55 56 57 58 59 60 61 62 63 64 65 66 67 68 69 70 71
    72 73 74 75 76 77 78 79 80 81 82 83 84 85 86 87 88 89 90 91 92 93 94 95 96 97 98 99 100 101
    102 103 104 105 106 107 108 109 110 111 112 113 114 115 116 117 118 119 120 121 122 123 124
    125 126 127 128 129 130 131 132 133 134 135 136 137 138 139 140 141 142 143 144 145 146 147
    148 149 150 151 152 153 154 155 156 157 158 159
);

/// Served in both layouts, numbered as in the older one.
const SERVED: [(usize, Slot); 58] = [
    (0, query as Slot),
    (2, release as Slot),
    (6, object::set_name as Slot),
    (7, crate::device::parent as Slot),
    (8, list_type as Slot),
    (9, close as Slot),
    (10, reset as Slot),
    (12, draw as Slot),
    (13, draw_indexed as Slot),
    (14, dispatch as Slot),
    (15, copy_buffer as Slot),
    (20, topology as Slot),
    (21, viewports as Slot),
    (22, scissors as Slot),
    (23, blend_factor as Slot),
    (24, stencil_ref as Slot),
    (25, set_pipeline as Slot),
    (26, barrier::<26> as Slot),
    (28, noted::<28> as Slot),
    (29, noted::<29> as Slot),
    (30, resolve_queries as Slot),
    (32, heaps as Slot),
    (33, root_signature::<33> as Slot),
    (34, root_signature::<34> as Slot),
    (35, compute_table as Slot),
    (36, graphics_table as Slot),
    (37, compute_constant as Slot),
    (38, graphics_constant as Slot),
    (39, compute_constants as Slot),
    (40, graphics_constants as Slot),
    (41, root_view::<41> as Slot),
    (42, root_view::<42> as Slot),
    (43, root_view::<43> as Slot),
    (44, root_view::<44> as Slot),
    (45, root_view::<45> as Slot),
    (46, root_view::<46> as Slot),
    (47, index_buffer as Slot),
    (48, vertex_buffers as Slot),
    (50, targets as Slot),
    (51, clear_dsv as Slot),
    (52, clear_rtv as Slot),
    (55, noted::<55> as Slot),
    (56, noted::<56> as Slot),
    (57, noted::<57> as Slot),
    (58, noted::<58> as Slot),
    (60, copy_memory as Slot),
    (68, depth_bounds as Slot),
    (69, write32 as Slot),
    (70, write64 as Slot),
    (71, wait32 as Slot),
    (72, wait64 as Slot),
    (73, shading_hint::<73> as Slot),
    (78, dispatch_x as Slot),
    (99, noted::<99> as Slot),
    (124, shading_hint::<124> as Slot),
    (129, sync::<129> as Slot),
    (130, sync::<130> as Slot),
    (137, reset_x as Slot),
];

/// Slots of the newer layout alone, by their own number there: its two
/// added methods (unknown: counted as 158 and 159), the enhanced barrier
/// and the allocation from the list's allocator.
const NEWER_ONLY: [(usize, Slot); 5] = [
    (59, unserved::<158> as Slot),
    (60, unserved::<159> as Slot),
    (142, sample_mask as Slot),
    (146, barrier::<146> as Slot),
    (148, allocate_upload as Slot),
];

/// The newer layout has two more methods at 59: every slot from there on
/// is two later (`victory-gpu`'s `newer_slot`).
const fn place(slot: usize, newer: bool) -> usize {
    if newer && slot >= 59 { slot + 2 } else { slot }
}

pub(super) const fn table(newer: bool) -> [Slot; 160] {
    let mut f = object::table::<{ census::Kind::List as usize }, 160>();
    let mut i = 0;
    while i < UNSERVED.len() {
        let at = place(UNSERVED[i].0, newer);
        if at < 160 {
            f[at] = UNSERVED[i].1;
        }
        i += 1;
    }
    let mut i = 0;
    while i < SERVED.len() {
        f[place(SERVED[i].0, newer)] = SERVED[i].1;
        i += 1;
    }
    let mut i = 0;
    while newer && i < NEWER_ONLY.len() {
        f[NEWER_ONLY[i].0] = NEWER_ONLY[i].1;
        i += 1;
    }
    f
}
