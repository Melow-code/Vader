//! Every call the title can make, by name, counted.
//!
//! Forced by the title: it calls methods by table offset, with no name, and
//! goes on silently when one fails (a pipeline that was not made, a view
//! that was not written). A wrong picture then has no cause in the log. So
//! each slot has a name here, each supported call is counted, and a call
//! nothing is written for is reported once, with its name and the shape of
//! its arguments, and counted after that. [`report`] is the interface
//! table of a run: what the title really called, and what it got.
//!
//! Slots are numbered as in the older table layout (`victory-gpu`'s
//! `METHODS` tables); the newer layout's shift is undone before a call is
//! counted. Names are PC's where the slot is PC's. A name ending in `?` is
//! inferred from the order of the slots around it, not from a call seen.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod names;
pub mod reasons;

pub const SLOTS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum Kind {
    Device,
    DxgiDevice,
    Adapter,
    Factory,
    Output,
    Heap,
    Resource,
    Fence,
    Queue,
    Allocator,
    List,
    DescriptorHeap,
    RootSignature,
    Pipeline,
    QueryHeap,
    CommandSignature,
}

const KINDS: [Kind; 16] = [
    Kind::Device,
    Kind::DxgiDevice,
    Kind::Adapter,
    Kind::Factory,
    Kind::Output,
    Kind::Heap,
    Kind::Resource,
    Kind::Fence,
    Kind::Queue,
    Kind::Allocator,
    Kind::List,
    Kind::DescriptorHeap,
    Kind::RootSignature,
    Kind::Pipeline,
    Kind::QueryHeap,
    Kind::CommandSignature,
];

impl Kind {
    pub const fn from_index(index: usize) -> Kind {
        KINDS[index]
    }

    pub const fn name(self) -> &'static str {
        match self {
            Kind::Device => "device",
            Kind::DxgiDevice => "DXGI device",
            Kind::Adapter => "adapter",
            Kind::Factory => "factory",
            Kind::Output => "output",
            Kind::Heap => "heap",
            Kind::Resource => "resource",
            Kind::Fence => "fence",
            Kind::Queue => "queue",
            Kind::Allocator => "allocator",
            Kind::List => "list",
            Kind::DescriptorHeap => "descriptor heap",
            Kind::RootSignature => "root signature",
            Kind::Pipeline => "pipeline",
            Kind::QueryHeap => "query heap",
            Kind::CommandSignature => "command signature",
        }
    }
}

struct Counters {
    served: [AtomicU64; SLOTS],
    refused: [AtomicU64; SLOTS],
    reported: [AtomicBool; SLOTS],
}

static COUNTERS: [Counters; KINDS.len()] = [const {
    Counters {
        served: [const { AtomicU64::new(0) }; SLOTS],
        refused: [const { AtomicU64::new(0) }; SLOTS],
        reported: [const { AtomicBool::new(false) }; SLOTS],
    }
}; KINDS.len()];

/// The name of a slot: the method's, or the object and offset when no
/// name is known.
pub fn name(kind: Kind, slot: usize) -> String {
    match names::of(kind, slot) {
        Some(name) => name.to_owned(),
        None => format!("{}+{:#x}", kind.name(), slot * 8),
    }
}

/// A supported call was made.
pub fn called(kind: Kind, slot: usize) {
    COUNTERS[kind as usize].served[slot.min(SLOTS - 1)].fetch_add(1, Ordering::Relaxed);
}

/// Where the title's main image starts, named by the runtime: a refusal
/// then says which code of the title made the call.
static TITLE_IMAGE: AtomicU64 = AtomicU64::new(0);

/// The title's image is mapped at `base`.
pub fn use_title_image(base: u64) {
    TITLE_IMAGE.store(base, Ordering::Relaxed);
}

/// More than the image takes: an address this far behind its start is not
/// in it.
const IMAGE_MOST: u64 = 512 << 20;

/// Return addresses, innermost first, as a report says them: the title's
/// own as `title+offset`, the others as they are.
fn places(frames: &[u64], image: u64) -> String {
    let one = |&at: &u64| match at.checked_sub(image) {
        Some(offset) if image != 0 && offset < IMAGE_MOST => format!("title+{offset:#x}"),
        _ => format!("{at:#x}"),
    };
    // Our own frames come first; the title's say the rest.
    let first = frames.iter().position(|&at| image != 0 && at.wrapping_sub(image) < IMAGE_MOST).unwrap_or(0);
    frames[first..].iter().take(4).map(one).collect::<Vec<_>>().join(" < ")
}

/// Who called: the title's code and its callers.
fn caller() -> String {
    #[cfg(windows)]
    let frames = crate::host::raw::return_addresses();
    #[cfg(not(windows))]
    let frames: Vec<u64> = Vec::new();
    places(&frames, TITLE_IMAGE.load(Ordering::Relaxed))
}

/// What an argument word looks like, without following it.
fn shape(word: usize) -> String {
    match word {
        0 => "null".to_owned(),
        1..=0xffff => format!("int {word}"),
        0x1_0000..=0x7fff_ffff_ffff => format!("pointer {word:#x}"),
        _ => format!("bits {word:#x}"),
    }
}

/// A call we do not serve was made: counted, and said once, loudly.
/// `arguments` are the words after `this`. Returns whether this was the
/// first time (the one that was logged).
pub fn unsupported(kind: Kind, slot: usize, arguments: [usize; 3], reason: &str) -> bool {
    let slot = slot.min(SLOTS - 1);
    let counters = &COUNTERS[kind as usize];
    counters.refused[slot].fetch_add(1, Ordering::Relaxed);
    let first = !counters.reported[slot].swap(true, Ordering::Relaxed);
    if first {
        tracing::error!(
            call = %name(kind, slot),
            object = kind.name(),
            slot,
            offset = format_args!("{:#x}", slot * 8),
            caller = %caller(),
            arguments = %arguments.map(shape).join(", "),
            reason,
            "UNSUPPORTED by vader-gpu: the title called this and got nothing (said once; counted after)"
        );
    }
    first
}

/// As [`unsupported`], for one use of a supported call that is not served
/// (a format, a flag): said once per call, with what was asked.
pub fn unsupported_use(kind: Kind, slot: usize, what: std::fmt::Arguments<'_>) -> bool {
    let slot = slot.min(SLOTS - 1);
    let counters = &COUNTERS[kind as usize];
    counters.refused[slot].fetch_add(1, Ordering::Relaxed);
    let first = !counters.reported[slot].swap(true, Ordering::Relaxed);
    if first {
        tracing::error!(
            call = %name(kind, slot),
            object = kind.name(),
            slot,
            offset = format_args!("{:#x}", slot * 8),
            caller = %caller(),
            what = %what,
            "UNSUPPORTED by vader-gpu: this use of the call is not written (said once; counted after)"
        );
    }
    first
}

pub fn unsupported_calls(kind: Kind, slot: usize) -> u64 {
    COUNTERS[kind as usize].refused[slot.min(SLOTS - 1)].load(Ordering::Relaxed)
}

pub fn served_calls(kind: Kind, slot: usize) -> u64 {
    COUNTERS[kind as usize].served[slot.min(SLOTS - 1)].load(Ordering::Relaxed)
}

/// One line of the interface table of this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub kind: Kind,
    pub slot: usize,
    pub name: String,
    pub served: u64,
    pub refused: u64,
}

/// Every call made so far, in table order.
pub fn report() -> Vec<Line> {
    let mut lines = Vec::new();
    for kind in KINDS {
        for slot in 0..SLOTS {
            let (served, refused) = (served_calls(kind, slot), unsupported_calls(kind, slot));
            if served + refused > 0 {
                lines.push(Line { kind, slot, name: name(kind, slot), served, refused });
            }
        }
    }
    lines
}

/// The report in the log: the calls the title made, and those it made in
/// vain. Asked for at a present every so often ([`crate::queue`]).
pub fn log_report() {
    let lines = report();
    let refused: Vec<String> =
        lines.iter().filter(|l| l.refused > 0).map(|l| format!("{} x{}", l.name, l.refused)).collect();
    let served: Vec<String> =
        lines.iter().filter(|l| l.served > 0).map(|l| format!("{} x{}", l.name, l.served)).collect();
    tracing::info!(
        distinct_served = served.len(),
        distinct_unsupported = refused.len(),
        unsupported = %refused.join("; "),
        served = %served.join("; "),
        "vader-gpu interface census since the start"
    );
    let reasons: Vec<String> = reasons::report().into_iter().map(|(why, n)| format!("{n} x {why}")).collect();
    if !reasons.is_empty() {
        tracing::info!(reasons = %reasons.join("; "), "vader-gpu refusals and notes since the start");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slot_has_its_name_or_its_offset() {
        assert_eq!(name(Kind::List, 12), "DrawInstanced");
        assert_eq!(name(Kind::Queue, 10), "ExecuteCommandLists");
        assert_eq!(name(Kind::Device, 150), "device+0x4b0");
    }

    #[test]
    fn an_unsupported_call_is_said_once_and_counted_each_time() {
        // A slot no other test touches.
        let (kind, slot) = (Kind::QueryHeap, 77);
        assert!(unsupported(kind, slot, [0, 3, 0x7ff6_0000_0000], "test"));
        assert!(!unsupported(kind, slot, [0, 0, 0], "test"));
        assert_eq!(unsupported_calls(kind, slot), 2);
        let line = report().into_iter().find(|l| l.kind == kind && l.slot == slot).unwrap();
        assert_eq!((line.served, line.refused), (0, 2));
    }

    #[test]
    fn a_caller_is_named_by_its_place_in_the_title() {
        let image = 0x7ffb_8000_0000;
        let frames = [0x7ff6_4400_1234, 0x7ff6_4400_2000, image + 0x19f_4f58, image + 0x580_437e, 0x7ffd_0000_1000];
        assert_eq!(places(&frames, image), "title+0x19f4f58 < title+0x580437e < 0x7ffd00001000");
        assert_eq!(places(&frames[..1], 0), "0x7ff644001234", "no image named");
        assert_eq!(places(&[], image), "");
    }

    #[test]
    fn argument_words_are_described_not_followed() {
        assert_eq!(shape(0), "null");
        assert_eq!(shape(33), "int 33");
        assert_eq!(shape(0xd_0000_0000), "pointer 0xd00000000");
        assert_eq!(shape(usize::MAX), format!("bits {:#x}", usize::MAX));
    }
}
