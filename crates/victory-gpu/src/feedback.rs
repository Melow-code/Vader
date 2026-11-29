//! Bindless usage feedback (`VICTORY_BINDLESS_FEEDBACK=1`; off by default): which view heap
//! slots shaders read textures through. After skornuta/victory-memory-stack 57fb136 (GPL-3.0),
//! patches 09 to 12; the marks themselves after trustno1-coder/VIctory-NVIDIA a410fd0f.
//!
//! Shaders pick most of the title's textures by index from the view heap: nothing on the CPU
//! says whether a frame read one, so slot eviction (`crate::resource::slot_evict`) never takes
//! a texture such a slot shows. With the switch translated shaders set the bit of every slot
//! they read a texture through in a raw buffer, which lies in a heap slot of its own
//! (`victory_shader::emit::feedback_slot`) past the null slot. Every
//! `VICTORY_BINDLESS_FEEDBACK_EVERY` frames (4) a list ahead of a submission copies the buffer
//! down and clears it; when the card has run it, each slot found marked was read by then
//! ([`read_since`]).
//!
//! The buffer lies in the card's own memory and is read back by that copy. (Mapped, as
//! VIctory-NVIDIA's are, the marks need card memory the CPU maps; a card without Resizable BAR
//! has none, and in the PC's memory they took the card 200 ms a frame where it took 3.)
//!
//! It rests in the common state between submissions: the copy list goes COMMON -> COPY_SOURCE
//! (copied down) -> COPY_DEST (zeros copied in) -> COMMON, and the title's shaders after it in
//! the same call take it from COMMON as an unordered view.
//!
//! Alone the switch only counts: slot eviction's pass notes what it could take by the marks.
//! With `VICTORY_BINDLESS_EVICT=1` too it takes it ([`evict_on`]). The slots shaders pick by
//! index are parked then ([`park`]): null, and not made again by the queue of textures picked by
//! index, whatever put them there (the title writes its records again all the time), until a
//! shader is found reading one, its texture's host copy is made again, its memory holds
//! something else (`LetGo::asked`), or the marks stop coming.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

use victory_shader::emit::FEEDBACK_MARKS;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::Interface;

use crate::feedback_marks::{Parked, STALE_FRAMES, Seen, fresh_frames, used_words};

/// Whether shaders mark the texture slots they read.
pub(crate) fn on() -> bool {
    victory_shader::emit::bindless_feedback()
}

/// `name`'s number, `unset` without one, within `least` and `most`.
fn setting(name: &str, unset: u64, least: u64, most: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(unset)
        .clamp(least, most)
}

/// Frames between copies of the marks (`VICTORY_BINDLESS_FEEDBACK_EVERY`, 4; 1 to 64).
fn every() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| setting("VICTORY_BINDLESS_FEEDBACK_EVERY", 4, 1, 64))
}

/// How long no shader may have read a texture, by the marks, for it to count as unread, and how
/// long its host copy must have been there (`VICTORY_BINDLESS_IDLE_S`, 60; 5 to 600), in
/// milliseconds. (A world's textures stream in ahead of the frames that show them: a copy just
/// made and never read is not an unread one.)
pub(crate) fn idle_ms() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| setting("VICTORY_BINDLESS_IDLE_S", 60, 5, 600) * 1000)
}

/// Since the start: copies landed, and slots found marked in them (summed).
static COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Of slot eviction's last pass with the marks: the textures it may not take as a slot shaders
/// pick by index shows them, of them those no shader read for [`idle_ms`], and their bytes.
pub(crate) static UNREAD: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Whether slot eviction takes what no shader read, by the marks (`VICTORY_BINDLESS_EVICT=1`
/// beside `VICTORY_BINDLESS_FEEDBACK=1` and `VICTORY_SLOT_EVICT=1`; off by default).
pub(crate) fn evict_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let asked = on() && std::env::var_os("VICTORY_BINDLESS_EVICT").is_some_and(|v| v == "1");
        // (The pass over textures picked by index alone makes a parked slot again; and a bake
        // reads its sources once, which without that look at them it would read parked.)
        let able = crate::draw::heap_textures_on() && crate::draw::bake_sources_brought();
        if asked && !able {
            tracing::warn!(
                "VICTORY_BINDLESS_EVICT=1 has no effect with VICTORY_HEAP_TEXTURES=0 or VICTORY_BAKE_SOURCES=0: parked \
                 slots would not come back, or not for a bake"
            );
        }
        asked && able
    })
}

static PARKED: Mutex<Parked> = Mutex::new(Parked::new());

/// Since the start: slots parked as their texture was let go, slots the queue came to and parked
/// instead of making them, and slots queued as their texture came back.
static PARKS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn parked() -> std::sync::MutexGuard<'static, Parked> {
    PARKED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Slot `index` of the view heap at `heap` went back to null as `texture` is let go unread
/// (`by_queue`: it showed nothing, and the queue came to it): made again only once a shader is
/// found reading it, or the texture's host copy is made (a shader read another of its slots, a
/// draw reads it through a table).
pub(crate) fn park(heap: usize, index: u32, texture: usize, by_queue: bool) {
    if parked().park(heap, index, texture) {
        PARKS[usize::from(by_queue)].fetch_add(1, Relaxed);
    }
}

/// Whether slot `index` of the view heap at `heap` is parked with `texture`.
pub(crate) fn is_parked(heap: usize, index: u32, texture: usize) -> bool {
    evict_on() && parked().holds(heap, index, texture)
}

/// `texture` was given its host copy again: its parked slots are queued.
pub(crate) fn texture_back(texture: usize) {
    if evict_on() {
        let slots = parked().back(texture);
        queue_again(slots);
    }
}

/// The view heap at `heap` is gone.
pub(crate) fn heap_gone(heap: usize) {
    if evict_on() {
        parked().purge(heap);
    }
}

/// Slots taken out of [`PARKED`] (its lock let go before: their locks).
fn queue_again(slots: Vec<(usize, u32)>) {
    PARKS[2].fetch_add(slots.len() as u64, Relaxed);
    for (heap, index) in slots {
        crate::descriptor::read_again(heap, index);
    }
}

static SEEN: OnceLock<Seen> = OnceLock::new();

/// Whether a shader read a texture through slot `slot` after frame `cutoff`, as far as the
/// copies landed so far say (a slot they do not know counts as read).
pub(crate) fn read_since(slot: u32, cutoff: u64) -> bool {
    SEEN.get().is_none_or(|s| s.since(slot, cutoff))
}

/// Whether the marks were watched from frame `cutoff` on to just before `frame`: a slot
/// [`read_since`] denies was then not read.
pub(crate) fn covers(cutoff: u64, frame: u64) -> bool {
    SEEN.get().is_some_and(|s| s.covers(cutoff, frame, fresh_frames(every())))
}

/// Whether the marks, watched from frame `cutoff` on, say that no shader read a texture through
/// slot `slot` since. (They may be some frames behind: one read meanwhile is found when they
/// land. Not when they stopped coming.)
pub(crate) fn unread_since(slot: u32, cutoff: u64, frame: u64) -> bool {
    SEEN.get().is_some_and(|s| s.covers(cutoff, frame, STALE_FRAMES) && !s.since(slot, cutoff))
}

/// A buffer the marks are copied into.
struct Back {
    buffer: ID3D12Resource,
    /// Its mapping.
    data: usize,
    use_: Use,
    /// The frame the copy was recorded in.
    frame: u64,
}

/// What a [`Back`] or a list is doing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Free,
    /// Recorded, its submission not sent yet.
    Recorded,
    /// In the submission of this fence value.
    Sent(u64),
}

struct State {
    buffer: ID3D12Resource,
    zeros: ID3D12Resource,
    /// The dwords of marks in use.
    words: u32,
    backs: Vec<Back>,
    lists: Vec<(ID3D12CommandAllocator, ID3D12GraphicsCommandList, Use)>,
    /// The frame the next copy is due in.
    due: u64,
}

// SAFETY: D3D12 objects (free-threaded) and persistent mappings, used under the lock.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The buffer of marks, made on the first ask; `None` if it could not be.
fn buffer(host: &crate::host::Host) -> Option<ID3D12Resource> {
    let mut guard = state();
    if let Some(s) = guard.as_ref() {
        return Some(s.buffer.clone());
    }
    let words = used_words(victory_shader::emit::view_heap_limit(), FEEDBACK_MARKS);
    let bytes = u64::from(words) * 4;
    // (A shader marks any index the title's data names, so all of it.)
    let buffer = host.uav_buffer(u64::from(FEEDBACK_MARKS) * 4)?;
    crate::host::name(&buffer, || "texture slots shaders read".into());
    let (zeros, data) = host.upload_buffer(bytes)?;
    // SAFETY: the upload buffer's mapping, `bytes` long.
    unsafe { std::ptr::write_bytes(data, 0, bytes as usize) };
    crate::host::name(&zeros, || "texture slots shaders read: zeros".into());
    let mut backs = Vec::new();
    for _ in 0..3 {
        let (b, data) = host.shared_buffer(bytes)?;
        crate::host::name(&b, || "texture slots shaders read: read back".into());
        backs.push(Back {
            buffer: b,
            data: data as usize,
            use_: Use::Free,
            frame: 0,
        });
    }
    let _ = SEEN.set(Seen::new(words as usize * 32));
    tracing::info!(
        slots = u64::from(words) * 32,
        every = every(),
        idle_s = idle_ms() / 1000,
        "shaders mark the texture slots they read (VICTORY_BINDLESS_FEEDBACK=1)"
    );
    *guard = Some(State {
        buffer: buffer.clone(),
        zeros,
        words,
        backs,
        lists: Vec::new(),
        due: 0,
    });
    Some(buffer)
}

/// Writes the view of the buffer of marks into slot `at` of a view heap shaders see: a raw
/// unordered view of it, or a null one (stores through it are dropped) if it could not be made.
pub(crate) fn install(host: &crate::host::Host, at: D3D12_CPU_DESCRIPTOR_HANDLE) {
    let buffer = buffer(host);
    if buffer.is_none() {
        tracing::warn!(
            "VICTORY_BINDLESS_FEEDBACK=1: no buffer for the marks; nothing is known of what shaders read"
        );
    }
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                NumElements: FEEDBACK_MARKS,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                ..Default::default()
            },
        },
    };
    // SAFETY: a slot of a live view heap; null, or a live buffer of that many dwords.
    unsafe {
        host.device
            .CreateUnorderedAccessView(buffer.as_ref(), None, Some(&desc), at)
    };
}

/// At a submission: lands the copies the card has run (`completed`: the fence's value), and
/// every [`every`] frames makes the list that copies the marks down and clears them, to run
/// before the submission's own. [`sent`] follows once it was sent.
pub(crate) fn pre_list(host: &crate::host::Host, completed: u64) -> Option<ID3D12CommandList> {
    let frame = crate::frame::current();
    let mut marked = Vec::new();
    let copy = {
        let mut guard = state();
        let state = guard.as_mut()?;
        land(state, completed, &mut marked);
        record(host, state, frame, completed)
    };
    if evict_on() {
        // Nothing says any more what shaders read: no slot stays parked.
        let stopped = SEEN.get().is_some_and(|s| s.stale(frame, STALE_FRAMES));
        let again = if stopped { parked().all() } else { parked().read(&marked) };
        queue_again(again);
    }
    copy
}

/// Takes the copies the card has run into [`SEEN`], and the slots found marked into `all`.
fn land(state: &mut State, completed: u64, all: &mut Vec<u32>) {
    let Some(seen) = SEEN.get() else { return };
    for back in &mut state.backs {
        let Use::Sent(value) = back.use_ else {
            continue;
        };
        if value > completed {
            continue;
        }
        let words = back.data as *const u32;
        // SAFETY: the read-back buffer's mapping of that many dwords, which a list that has run
        // wrote and no other list writes until it is free again.
        let marked = seen.land(
            (0..state.words as usize).map(|n| unsafe { words.add(n).read_volatile() }),
            back.frame,
        );
        COPIES[0].fetch_add(1, Relaxed);
        COPIES[1].fetch_add(marked.len() as u64, Relaxed);
        back.use_ = Use::Free;
        line(marked.len());
        all.extend(marked);
    }
}

/// At most once in five seconds: what the marks say, `marked` slots in the last copy.
fn line(marked: usize) {
    static AT: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    if now < AT.load(Relaxed) + 5000 {
        return;
    }
    AT.store(now, Relaxed);
    let [blocked, unread, bytes] = UNREAD.each_ref().map(|c| c.load(Relaxed));
    let [gone, gone_bytes, _, back, back_fast, ..] = crate::resource::SLOT_EVICT
        .each_ref()
        .map(|c| c.load(Relaxed));
    tracing::info!(
        "bindless feedback (VICTORY_BINDLESS_FEEDBACK=1): {marked} texture slots read in the last {} frames, {} copies of the \
         marks so far; slot eviction's last pass: of {blocked} idle textures shown by a slot shaders pick by index, {unread} \
         ({} MB) were read by no shader for {} s; since the start: {gone} host copies let go ({} MB), {back} made again, \
         {back_fast} of them within 2 s{}",
        every(),
        COPIES[0].load(Relaxed),
        bytes >> 20,
        idle_ms() / 1000,
        gone_bytes >> 20,
        if evict_on() {
            let [let_go, queue, again] = PARKS.each_ref().map(|c| c.load(Relaxed));
            format!(
                "; slots parked (VICTORY_BINDLESS_EVICT=1): {let_go} with their texture, {queue} by the queue, {again} queued again \
                 as a shader read their texture or it came back, {} parked now",
                parked().len()
            )
        } else {
            String::new()
        },
    );
}

/// The copy list, if one is due and a buffer for it is free.
fn record(
    host: &crate::host::Host,
    state: &mut State,
    frame: u64,
    completed: u64,
) -> Option<ID3D12CommandList> {
    if frame < state.due {
        return None;
    }
    let back = state.backs.iter().position(|b| b.use_ == Use::Free)?;
    let idle = |use_: Use| match use_ {
        Use::Free => true,
        Use::Recorded => false,
        Use::Sent(value) => value <= completed,
    };
    let at = match state.lists.iter().position(|l| idle(l.2)) {
        Some(at) => at,
        None => {
            // SAFETY: plain object creation.
            let made = unsafe {
                host.device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                    .and_then(|allocator: ID3D12CommandAllocator| {
                        let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(
                            0,
                            D3D12_COMMAND_LIST_TYPE_DIRECT,
                            &allocator,
                            None,
                        )?;
                        list.Close()?;
                        Ok((allocator, list))
                    })
            };
            match made {
                Ok((allocator, list)) => {
                    state.lists.push((allocator, list, Use::Free));
                    state.lists.len() - 1
                }
                Err(e) => {
                    tracing::warn!(error = %e, "bindless feedback: no list for the copy of the marks");
                    state.due = frame + 1000;
                    return None;
                }
            }
        }
    };
    let bytes = u64::from(state.words) * 4;
    let (allocator, list, _) = &state.lists[at];
    let (marks, down, zeros) = (&state.buffer, &state.backs[back].buffer, &state.zeros);
    let to = crate::host::transition;
    let (common, source, dest) = (
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
        D3D12_RESOURCE_STATE_COPY_DEST,
    );
    // SAFETY: the allocator's last list has run; live buffers of at least `bytes` bytes.
    let recorded = unsafe {
        allocator
            .Reset()
            .and_then(|()| list.Reset(allocator, None))
            .and_then(|()| {
                list.ResourceBarrier(&[to(marks, common, source)]);
                list.CopyBufferRegion(down, 0, marks, 0, bytes);
                list.ResourceBarrier(&[to(marks, source, dest)]);
                list.CopyBufferRegion(marks, 0, zeros, 0, bytes);
                list.ResourceBarrier(&[to(marks, dest, common)]);
                list.Close()
            })
    };
    let run = match recorded.and_then(|()| list.cast()) {
        Ok(run) => run,
        Err(e) => {
            tracing::warn!(error = %e, "bindless feedback: the copy of the marks could not be recorded");
            state.due = frame + 1000;
            return None;
        }
    };
    state.backs[back].use_ = Use::Recorded;
    state.backs[back].frame = frame;
    state.lists[at].2 = Use::Recorded;
    state.due = frame + every();
    Some(run)
}

/// The submission [`pre_list`]'s list went into was sent, its end signalled as `value`.
pub(crate) fn sent(value: u64) {
    if let Some(state) = state().as_mut() {
        let uses = state
            .backs
            .iter_mut()
            .map(|b| &mut b.use_)
            .chain(state.lists.iter_mut().map(|l| &mut l.2));
        for use_ in uses.filter(|u| **u == Use::Recorded) {
            *use_ = Use::Sent(value);
        }
    }
}

#[cfg(test)]
pub(crate) mod review_mem;
