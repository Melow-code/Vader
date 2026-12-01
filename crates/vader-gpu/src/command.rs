//! The title's list calls as typed commands: the one recorded form.
//!
//! Forced by the title: it records lists on many threads long before it
//! submits them, releases objects in between, and (on the console) its own
//! inlined code would write packets with no call at all. Our lists keep
//! every inline limit at zero, so each command arrives as a call, and the
//! call becomes one [`Command`] that owns what it names: counted
//! references to objects ([`crate::abi::object::Ref`]) and copies of the
//! arrays the call pointed at. Nothing in a recording points back into the
//! title's stack or into an object it could free.
//!
//! A closed list is a [`Recording`]. It is immutable, and a submission
//! replays it once ([`crate::graph`]).

use crate::abi::layout::{IndexView, Rect, VertexView, Viewport};
use crate::abi::object::Ref;
use crate::census;
use crate::descriptor::Heap;
use crate::pipeline::Pipeline;
use crate::resource::Resource;

/// Which of a list's two sets of root arguments a call sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bind {
    Graphics,
    Compute,
}

/// What a root view argument is (a 64-bit address either way).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootView {
    Constants,
    Shader,
    Unordered,
}

/// A render target or depth view as it was when the command was recorded:
/// D3D12 reads these descriptors at the call, so the title may overwrite
/// the slot right after.
#[derive(Debug, Clone)]
pub struct TargetView {
    pub resource: Ref<Resource>,
    /// The view's format, or 0 for the resource's own.
    pub format: u32,
    pub mip: u32,
    pub slice: u32,
}

/// What a bottom-of-pipe write stores once the list has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Value(u64),
    /// The card's clock ([`crate::queue::TIMESTAMP_FREQUENCY`]).
    GpuTimestamp,
    /// The CPU's performance counter.
    SystemTimestamp,
}

#[derive(Debug, Clone)]
pub enum Command {
    SetPipeline(Option<Ref<Pipeline>>),
    /// The view heap and the sampler heap shaders index.
    SetHeaps { views: Option<Ref<Heap>>, samplers: Option<Ref<Heap>> },
    RootTable { bind: Bind, slot: u32, handle: u64 },
    RootConstants { bind: Bind, slot: u32, offset: u32, values: Vec<u32> },
    RootView { bind: Bind, slot: u32, kind: RootView, address: u64 },
    Topology(u32),
    Viewports(Vec<Viewport>),
    Scissors(Vec<Rect>),
    BlendFactor([f32; 4]),
    StencilRef(u32),
    DepthBounds { min: f32, max: f32 },
    /// The samples draws may write (16 bits a pixel of a quad), until the
    /// next graphics pipeline is set.
    SampleMask(u64),
    IndexBuffer(Option<IndexView>),
    VertexBuffers { start: u32, views: Vec<VertexView> },
    Targets { colors: Vec<Option<TargetView>>, depth: Option<TargetView> },
    ClearColor { target: TargetView, color: [f32; 4], rects: Vec<Rect> },
    ClearDepth { target: TargetView, flags: u32, depth: f32, stencil: u8, rects: Vec<Rect> },
    Draw { vertices: u32, instances: u32, first_vertex: u32, first_instance: u32 },
    DrawIndexed { indices: u32, instances: u32, first_index: u32, base_vertex: i32, first_instance: u32 },
    /// Groups, or with `threads` the threads they hold.
    Dispatch { count: [u32; 3], threads: bool },
    /// Bytes of title memory to other title memory, at this place in the
    /// list.
    CopyMemory { to: u64, from: u64, len: u64 },
    /// The list stands here until the value in title memory compares true.
    WaitValue { address: u64, comparison: u32, reference: u64, wide: bool },
    /// Stored when the card has run the list.
    WriteValue { address: u64, what: Written, wide: bool },
    /// A call we do not serve was made here (the census has said which).
    /// What it would have done is missing from everything after it.
    Unserved { kind: census::Kind, slot: usize },
}

/// The console's comparison codes of a wait (2 to 7; others pass).
pub fn compares(comparison: u32, value: u64, reference: u64) -> bool {
    match comparison {
        2 => value < reference,
        3 => value == reference,
        4 => value <= reference,
        5 => value > reference,
        6 => value != reference,
        7 => value >= reference,
        _ => true,
    }
}

/// What a list holds between its reset and its close.
#[derive(Debug, Default)]
pub struct Recorder {
    commands: Vec<Command>,
    closed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error("a command was recorded into a closed list")]
    Closed,
    #[error("the list was closed twice")]
    ClosedTwice,
}

impl Recorder {
    pub fn push(&mut self, command: Command) -> Result<(), RecordError> {
        if self.closed {
            return Err(RecordError::Closed);
        }
        self.commands.push(command);
        Ok(())
    }

    /// Closes the list: its commands become one recording.
    pub fn close(&mut self) -> Result<Recording, RecordError> {
        if std::mem::replace(&mut self.closed, true) {
            return Err(RecordError::ClosedTwice);
        }
        Ok(Recording { commands: std::mem::take(&mut self.commands).into() })
    }

    /// Reset: whatever was recorded and not closed is dropped, with the
    /// references it held.
    pub fn reset(&mut self) {
        self.commands.clear();
        self.closed = false;
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn len(&self) -> usize {
        self.commands.len()
    }

    pub fn is_empty(&self) -> bool {
        self.commands.is_empty()
    }
}

/// A closed list. Shared, never changed: the title may submit one closed
/// list more than once before it resets it, and each submission replays
/// the same commands.
#[derive(Debug, Clone)]
pub struct Recording {
    commands: std::sync::Arc<[Command]>,
}

impl Recording {
    pub fn commands(&self) -> &[Command] {
        &self.commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_records_until_closed_and_closes_once() {
        let mut list = Recorder::default();
        list.push(Command::Topology(4)).unwrap();
        list.push(Command::Draw { vertices: 3, instances: 1, first_vertex: 0, first_instance: 0 }).unwrap();
        let recording = list.close().unwrap();
        assert_eq!(recording.commands().len(), 2);
        assert_eq!(list.push(Command::Topology(5)), Err(RecordError::Closed));
        assert_eq!(list.close().unwrap_err(), RecordError::ClosedTwice);
        // The recording is its own: a reset does not reach it.
        list.reset();
        assert!(list.is_empty() && !list.is_closed());
        assert_eq!(recording.commands().len(), 2);
        list.push(Command::StencilRef(1)).unwrap();
        assert_eq!(list.close().unwrap().commands().len(), 1);
    }

    #[test]
    fn waits_compare_as_the_console_numbers_them() {
        assert!(compares(7, 5, 5) && compares(7, 6, 5) && !compares(7, 4, 5));
        assert!(compares(2, 4, 5) && !compares(2, 5, 5));
        assert!(compares(3, 5, 5) && compares(6, 4, 5) && compares(4, 5, 5) && compares(5, 6, 5));
        assert!(compares(0, 0, 9), "codes the console does not use pass");
    }
}

