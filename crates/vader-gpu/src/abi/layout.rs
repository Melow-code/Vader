//! Every structure the title passes by pointer or reads from us, as plain
//! `repr(C)` data with its size checked. One of the crate's `unsafe`
//! modules: it holds the `unsafe impl`s of [`Plain`] and nothing else that
//! is unsafe.
//!
//! The layouts are PC's D3D12 structures where the console kept them, and
//! the console's own where `victory-gpu` established them (named at each).
//!
//! # Why this is sound
//!
//! [`Plain`] promises that every bit pattern of the type is a valid value
//! and that it has no padding the reader could observe as uninitialised
//! (padding is spelled as fields). Each implementor below is integers,
//! floats and arrays of them in a `repr(C)` struct with explicit padding.
//! Pointers the title passes inside structures are carried as `u64`
//! addresses, never as Rust pointers, so holding one promises nothing.
#![allow(unsafe_code)]

/// A type any bytes are a value of. See the module notes.
///
/// # Safety
///
/// Only for `repr(C)` types made of integers, floats and arrays of them,
/// with padding spelled as fields.
pub unsafe trait Plain: Copy + 'static {}

macro_rules! plain {
    ($($t:ty),* $(,)?) => { $(
        // SAFETY: integers, floats and arrays of them (module notes).
        unsafe impl Plain for $t {}
    )* };
}
plain!(u8, u16, u32, u64, i32, f32, usize);
// SAFETY: an array of plain values is plain.
unsafe impl<T: Plain, const N: usize> Plain for [T; N] {}

macro_rules! layout {
    ($(#[$meta:meta])* $name:ident ($size:literal) { $($(#[$fmeta:meta])* $field:ident: $t:ty),* $(,)? }) => {
        $(#[$meta])*
        #[repr(C)]
        #[derive(Debug, Clone, Copy, Default, PartialEq)]
        pub struct $name { $($(#[$fmeta])* pub $field: $t),* }
        const _: () = assert!(size_of::<$name>() == $size);
        plain!($name);
    };
}

layout!(
    /// Queue creation, as on PC.
    QueueDesc(16) { kind: u32, priority: i32, flags: u32, nodes: u32 }
);
layout!(
    /// The console's queue creation: an engine or pipe and a queue on it in
    /// place of PC's priority and node mask.
    QueueDescX(16) { kind: u32, flags: u32, engine_or_pipe: u32, queue: u32 }
);
layout!(
    /// The console's list creation.
    ListDesc(16) { kind: u32, flags: u32, nodes: u32, barrier_batch: u32 }
);
layout!(
    /// Descriptor heap creation, as on PC. The title follows it with a
    /// [`HeapPlacement`] when it brings the heap's memory itself.
    DescriptorHeapDesc(16) { kind: u32, count: u32, flags: u32, nodes: u32 }
);
layout!(
    /// Memory of the title's own for a descriptor heap: where, and how many
    /// bytes (null: we allocate).
    HeapPlacement(16) { address: u64, size: u64 }
);
layout!(HeapProperties(20) { kind: u32, cpu_pages: u32, pool: u32, creation_nodes: u32, visible_nodes: u32 });
layout!(HeapDesc(48) { size: u64, properties: HeapProperties, pad: u32, alignment: u64, flags: u32, pad2: u32 });
layout!(
    /// A resource description, as on PC. `layout` carries the console's
    /// swizzle mode (`0x100 | mode`), 1 for linear rows, 0 for its own pick.
    ResourceDesc(56) {
        dimension: u32,
        pad: u32,
        alignment: u64,
        width: u64,
        height: u32,
        depth_or_array_size: u16,
        mip_levels: u16,
        format: u32,
        sample_count: u32,
        sample_quality: u32,
        layout: u32,
        flags: u32,
        pad2: u32,
    }
);
layout!(AllocationInfo(16) { size: u64, alignment: u64 });
layout!(PlacedFootprint(32) { offset: u64, format: u32, width: u32, height: u32, depth: u32, row_pitch: u32, pad: u32 });
layout!(Viewport(24) { x: f32, y: f32, width: f32, height: f32, min_depth: f32, max_depth: f32 });
layout!(Rect(16) { left: i32, top: i32, right: i32, bottom: i32 });
layout!(VertexView(16) { address: u64, size: u32, stride: u32 });
layout!(IndexView(16) { address: u64, size: u32, format: u32 });
layout!(
    /// A resource barrier, as on PC: the three words after the header are
    /// a transition's resource, subresource and states, an aliasing
    /// barrier's two resources, or an unordered-access barrier's resource.
    Barrier(32) { kind: u32, flags: u32, first: u64, second: u64, third: u64 }
);
layout!(
    /// One side of a texture copy, as on PC: a resource, then a
    /// subresource index (kind 0, in `footprint.offset`'s low word) or a
    /// placed footprint (kind 1).
    CopyLocation(48) { resource: u64, kind: u32, pad: u32, footprint: PlacedFootprint }
);
layout!(
    /// A plane of a present: a frame token, then `count` resources.
    Plane(24) { token: u64, count: u32, pad: u32, resources: u64 }
);
layout!(Bytecode(16) { code: u64, size: u64 });
layout!(
    /// A pipeline described as a stream of subobjects.
    StreamDesc(16) { size: u64, stream: u64 }
);
layout!(
    /// What `D3D12ConfigureVirtualMemoryX` takes and fills in.
    VirtualMemory(32) { flags: u32, page_table_pages: u32, preserved_bytes: u32, pad: u32, lowest: u64, highest: u64 }
);
layout!(
    /// A display mode as the console lists it.
    Mode(32) { width: u32, height: u32, refresh: [u32; 2], format: u32, scanlines: u32, scaling: u32, flags: u32 }
);
layout!(FeatureLevels(24) { count: u32, pad: u32, requested: u64, highest: u32, pad2: u32 });

/// The console's adapter description (not `Default`: 128 name units).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AdapterDescription {
    pub name: [u16; 128],
    pub vendor: u32,
    pub device: u32,
    pub subsystem: u32,
    pub revision: u32,
    pub dedicated_video_memory: u64,
    pub dedicated_system_memory: u64,
    pub shared_system_memory: u64,
    pub luid: [u32; 2],
}
const _: () = assert!(size_of::<AdapterDescription>() == 0x130);
plain!(AdapterDescription);

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    /// The offsets the title's code and `victory-gpu`'s assertions name.
    #[test]
    fn fields_sit_where_the_title_reads_them() {
        assert_eq!(offset_of!(ResourceDesc, alignment), 8);
        assert_eq!(offset_of!(ResourceDesc, flags), 48);
        assert_eq!(offset_of!(HeapDesc, alignment), 32);
        assert_eq!(offset_of!(CopyLocation, footprint), 16);
        assert_eq!(offset_of!(Plane, resources), 16);
        assert_eq!(offset_of!(Barrier, first), 8);
    }
}
