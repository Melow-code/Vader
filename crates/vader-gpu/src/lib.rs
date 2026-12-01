//! Our own renderer for the title, selected with `VADER_RENDERER=1`.
//!
//! The title is a console program: it calls the console's D3D12 through
//! objects whose layout its inlined code knows, and it believes that the
//! CPU and the card share one memory. This crate answers those calls and
//! draws on host D3D12. It replaces `victory-gpu` piece by piece; until a
//! piece is written here its call fails loudly, once, with its name.
//!
//! # The rules
//!
//! **1. Memory by what the title says.** The title states, for each page,
//! which processor may write it (its allocation protections), and, for each
//! resource, what the card does with it (its creation flags). From those two
//! statements every byte gets exactly one owner ([`memory`]):
//!
//! * *CPU writes, card reads* (textures the title fills, vertex, index and
//!   constant data, the view heap): title memory owns the bytes. The card
//!   gets a copy at the title's release points only (a submission that
//!   names them), and only of pages the write watch says changed.
//! * *Card only* (render targets, depth, what shaders write): card memory
//!   owns the bytes. Nothing is kept in title memory for them.
//! * *Both* (buffers shaders may write): an owner per page. A read-back is a
//!   named command with a byte count, never a sweep.
//!
//! No mirror is kept "just in case", and nothing is compared to find out
//! what changed unless a byte counter proves the write watch cannot say.
//!
//! **2. One frame graph.** The title's list calls become typed commands
//! ([`command`]) when they are called. A closed list is one recording. A
//! submission replays each of its recordings once, in the title's order
//! ([`graph`]); a recording is never changed after its close. There is no second recorded
//! form, and no host list is kept across submissions.
//!
//! **3. Lifetimes by fences.** A recording holds every object it names. A
//! host resource is freed only when the fence of the last submission that
//! named it has been reached ([`fence`]). A list reset frees nothing that
//! work in flight may name: what the list handed the title is retired
//! behind the submissions made so far ([`graph::retire`]).
//!
//! **4. `unsafe` in small named modules.** The title hands us raw pointers
//! and expects raw layouts. Those meet Rust in [`abi::object`] (object
//! headers and call tables), [`abi::read`] (reading what a call points at),
//! [`abi::layout`] (the structures themselves),
//! [`memory::title`] (reading title memory), and `host::raw` and `host::d3d` (the host's
//! own unsafe API). Each states why it is sound. Everything else, and every
//! interface between modules, is typed and safe.
//!
//! **5. Small files, named reasons.** Every file stays below 600 lines.
//! Every mechanism says which behaviour of the title forces it; a mechanism
//! without such a reason is deleted.
//!
//! # What comes from where
//!
//! Object layouts, call table slots and structure sizes are facts about the
//! title's console interface. They were established by `victory-gpu`
//! (`device.rs`, `object.rs`, `queue.rs`, `list.rs`, `descriptor.rs`,
//! `resource.rs`, `pipeline.rs`, `frame.rs`, `dxgi.rs` at tag `vader-0.1.1`)
//! and are restated here, each where it is used. No code of that crate is
//! linked into this one. Texture layouts come from `victory-formats`, shader
//! translation from `victory-shader`; both are used as libraries.
//!
//! # Map
//!
//! [`device`] is the object the title creates first and the table of every
//! call it can make on it. [`queue`], [`list`], [`resource`],
//! [`descriptor`], [`pipeline`], [`root`], [`fence`], [`frame`] and
//! [`dxgi`] are the objects it hands out, [`child`] the small ones. [`blocks`]
//! cuts bounded heaps behind fences. [`census`] names every call and
//! counts it. `host` (Windows only) is the one place that talks to host
//! D3D12.

#![deny(unsafe_code)]
#![deny(dropping_references)]

pub mod abi;
pub mod blocks;
pub mod census;
pub mod child;
pub mod command;
pub mod descriptor;
pub mod device;
pub mod dxgi;
pub mod fence;
pub mod format;
pub mod frame;
pub mod graph;
#[cfg(windows)]
pub mod host;
pub mod list;
pub mod memory;
pub mod pipeline;
pub mod queue;
pub mod resource;
pub mod root;

/// Whether our renderer is asked for: `VADER_RENDERER=1`. Anything else,
/// and the variable unset, leaves the old runtime in place. Read once: the
/// title's device cannot change hands while it runs.
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| asks(std::env::var("VADER_RENDERER").ok().as_deref()))
}

/// What a value of `VADER_RENDERER` asks for. Only `1` turns ours on, so
/// that a typo keeps the default.
pub fn asks(value: Option<&str>) -> bool {
    value.map(str::trim) == Some("1")
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_one_selects_ours() {
        assert!(super::asks(Some("1")));
        assert!(super::asks(Some(" 1 ")));
        for other in [None, Some(""), Some("0"), Some("true"), Some("on"), Some("2")] {
            assert!(!super::asks(other), "{other:?}");
        }
    }
}
