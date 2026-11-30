//! Draws, mesh dispatches and dispatches the title asked for and the host did
//! not run: why, and of which programs.
//!
//! The frame line says how many there were; with that alone a run's log could
//! not tell a stage of the ray-tracing structure builder (left out on purpose)
//! from a hat whose draw found no descriptor slots. Each reason is counted
//! (a line every five seconds), and each distinct set of programs is named
//! once with its reason. Always on: a drop already named is two relaxed
//! operations.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU16, AtomicU64, Ordering::Relaxed};

use crate::object::This;

/// Why a draw or dispatch did not run.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
#[repr(u8)]
pub(crate) enum Why {
    /// The list had no pipeline set.
    NoPipeline,
    /// A stage of the ray-tracing structure builder, which is off or rests.
    Builder,
    /// The pipeline is left out on purpose (`pipeline::make`'s `left_out`).
    LeftOut,
    /// The reflections' miss program for surfaces it is left out for.
    MissLeftOut,
    /// The host pipeline is still being made.
    Making,
    /// One of its shaders does not translate.
    Untranslated,
    /// The host refused the pipeline, or it is of a kind not made.
    Refused,
    /// Its descriptor table, root view or raw twin found no free host slot.
    NoSlots,
    /// The index buffer lies in no host copy.
    NoIndices,
    /// The pipeline is of another kind than the call.
    OtherKind,
    /// A buffer, argument or signature an indirect execution needs is not there.
    Indirect,
    /// Anything else (a binding that failed, rectangles without their stage).
    Other,
}

const ALL: [(Why, &str); 12] = [
    (Why::NoPipeline, "no pipeline set"),
    (Why::Builder, "a stage of the ray-tracing structure builder, which is off"),
    (Why::LeftOut, "left out on purpose"),
    (Why::MissLeftOut, "the reflections' miss program, left out (VICTORY_RAYMISS_KEEP=0)"),
    (Why::Making, "its host pipeline is still being made"),
    (Why::Untranslated, "a shader of it does not translate"),
    (Why::Refused, "no host pipeline could be made"),
    (Why::NoSlots, "no free dynamic descriptor slots"),
    (Why::NoIndices, "its index buffer is in no host copy"),
    (Why::OtherKind, "a pipeline of another kind"),
    (Why::Indirect, "its indirect arguments could not be used"),
    (Why::Other, "its bindings could not be made"),
];

/// Since the last line, by reason.
static COUNTS: [AtomicU64; ALL.len()] = [const { AtomicU64::new(0) }; ALL.len()];

/// The sets of programs named, by reason.
static NAMED: Mutex<Option<HashSet<(String, Why)>>> = Mutex::new(None);

/// The most lines that name one.
const MOST_NAMED: usize = 1500;

thread_local! {
    /// What the step of the binding that failed on this thread last said.
    static SAID: Cell<Option<Why>> = const { Cell::new(None) };
}

/// A draw or dispatch begins to be bound: nothing has failed yet.
pub(crate) fn begins() {
    SAID.set(None);
}

/// The binding fails for `why`; false, for the caller to return.
pub(crate) fn because(why: Why) -> bool {
    SAID.set(Some(why));
    false
}

/// What is known of the pipeline: why it has no host pipeline, `None` if it
/// has one. The builder's are never asked for theirs while it is off, and a
/// step that failed is the reason only of one that has a pipeline.
fn pick(said: Option<Why>, pipeline: Option<Why>) -> Why {
    match (said, pipeline) {
        (Some(Why::Builder), _) => Why::Builder,
        (_, Some(why)) => why,
        (Some(why), None) => why,
        (None, None) => Why::Other,
    }
}

/// A draw or dispatch of the title's pipeline `this` did not run.
pub(crate) fn note(this: This) {
    let why = pick(SAID.take(), crate::pipeline::unmade(this));
    COUNTS[why as usize].fetch_add(1, Relaxed);
    crate::pipeline::drop_named(this, |named, what| name(named, why, what));
}

/// Names `what` (its programs, and what more is known) once for `why`;
/// `named` are the reasons its pipeline was named for already.
fn name(named: &AtomicU16, why: Why, what: &dyn Fn() -> (String, String)) -> bool {
    let bit = 1u16 << (why as u8);
    if named.load(Relaxed) & bit != 0 || named.fetch_or(bit, Relaxed) & bit != 0 {
        return false;
    }
    let (programs, more) = what();
    {
        let mut all = NAMED.lock().unwrap_or_else(|e| e.into_inner());
        let all = all.get_or_insert_with(HashSet::new);
        if all.len() >= MOST_NAMED || !all.insert((programs.clone(), why)) {
            return false;
        }
    }
    tracing::info!(%programs, why = ALL[why as usize].1, %more, "not run on the host (each set of programs named once)");
    true
}

/// The counts since the last line, per frame, the largest first; `None` if
/// nothing was dropped.
fn summary(counts: [u64; ALL.len()], frames: f64) -> Option<String> {
    let mut some: Vec<(u64, &str)> = counts.iter().zip(ALL).filter(|(n, _)| **n > 0).map(|(n, (_, t))| (*n, t)).collect();
    some.sort_by_key(|s| std::cmp::Reverse(s.0));
    let parts: Vec<String> = some.iter().map(|(n, t)| format!("{:.1} {t}", *n as f64 / frames)).collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// The line with the frame rate's.
pub(crate) fn line(frames: f64) {
    let counts = COUNTS.each_ref().map(|c| c.swap(0, Relaxed));
    if let Some(text) = summary(counts, frames.max(1.0)) {
        let named = NAMED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, HashSet::len);
        tracing::info!("not run on the host, per frame: {text}; {named} sets of programs named so far");
    }
    let [graphics, compute] = crate::device::unmade_pipelines();
    if graphics + compute > 0 {
        tracing::info!(
            "pipelines the title asked for through device methods that are not written, since the start: {graphics} graphics (0x1c8), {compute} compute (0x218)"
        );
    }
}

/// A program's name in its container: the first identifier that begins with
/// `CS_` (or `CS` and a capital), as its debug names have it; empty if none.
pub(crate) fn program_name(container: &[u8]) -> &str {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    for at in 0..container.len().saturating_sub(3) {
        let begins = container[at..].starts_with(b"CS")
            && (container[at + 2] == b'_' || container[at + 2].is_ascii_uppercase())
            && (at == 0 || !word(container[at - 1]));
        if !begins {
            continue;
        }
        let end = container[at..].iter().position(|&b| !word(b)).map_or(container.len(), |n| at + n);
        if end - at >= 8 {
            return std::str::from_utf8(&container[at..end.min(at + 96)]).unwrap_or("");
        }
    }
    ""
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reasons_are_in_the_order_of_their_numbers() {
        for (i, (why, _)) in ALL.iter().enumerate() {
            assert_eq!(*why as usize, i);
        }
        assert!(ALL.len() <= u16::BITS as usize);
    }

    /// A stage of the builder has no host pipeline either (it is never asked
    /// for): the builder is the reason, not "still being made". Any other
    /// pipeline that has none is named by that, whatever a step said before.
    #[test]
    fn a_reason_is_picked() {
        assert_eq!(pick(Some(Why::Builder), Some(Why::Making)), Why::Builder);
        assert_eq!(pick(Some(Why::NoSlots), Some(Why::LeftOut)), Why::LeftOut);
        assert_eq!(pick(Some(Why::NoSlots), None), Why::NoSlots);
        assert_eq!(pick(None, None), Why::Other);
        assert!(!because(Why::NoIndices));
        assert_eq!(SAID.take(), Some(Why::NoIndices));
        because(Why::NoIndices);
        begins();
        assert_eq!(SAID.take(), None);
    }

    #[test]
    fn a_set_of_programs_is_named_once_for_each_reason() {
        let what = || ("compute test-of-drops".to_owned(), String::new());
        let (first, second) = (AtomicU16::new(0), AtomicU16::new(0));
        assert!(name(&first, Why::NoSlots, &what));
        assert!(!name(&first, Why::NoSlots, &what), "the pipeline was named for it");
        assert!(!name(&second, Why::NoSlots, &what), "another pipeline of the same programs");
        assert!(name(&second, Why::Making, &what), "another reason");
    }

    #[test]
    fn the_line_has_the_reasons_most_first() {
        let mut counts = [0; ALL.len()];
        assert_eq!(summary(counts, 5.0), None);
        counts[Why::NoSlots as usize] = 10;
        counts[Why::Builder as usize] = 1500;
        assert_eq!(
            summary(counts, 5.0).unwrap(),
            "300.0 a stage of the ray-tracing structure builder, which is off; 2.0 no free dynamic descriptor slots"
        );
    }

    #[test]
    fn a_programs_name_is_found() {
        assert_eq!(program_name(b"\0\x01ab:CS_RayMiss_12345678_x\0CS_Other_thing"), "CS_RayMiss_12345678_x");
        assert_eq!(program_name(b"xCSComputeSkinning\0 CSComputeSkinningFast\0"), "CSComputeSkinningFast");
        assert_eq!(program_name(b"CS_\0CSx"), "");
        assert_eq!(program_name(b""), "");
    }
}
