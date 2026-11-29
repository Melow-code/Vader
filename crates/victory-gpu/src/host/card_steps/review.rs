//! Review tests of copies at their place and the fills shown their bytes: a
//! random model against the submission that waits, and the card itself.

use super::*;

fn dice(seed: u64) -> impl FnMut(usize) -> usize {
    let mut s = seed | 1;
    move |n| {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        (s >> 11) as usize % n
    }
}

const CELLS: usize = 96;

/// What a submission of `does` leaves and reads.
#[derive(PartialEq, Debug)]
struct Ran {
    /// What each step reads on the CPU, or as a fill on the card.
    reads: Vec<Option<Vec<u32>>>,
    /// Cells of the second host copy as draws find them, by refresh.
    other: Vec<Option<(usize, Vec<u32>)>>,
    title: Vec<u32>,
}

/// One submission, as `Host::submit`, `HostList::run_deferred` and a landing
/// do it, over one title memory, a host copy of it (0) that flights write
/// `air` of, and a second one (1) that they do not. `chosen` goes first on the
/// card, `served` is read where its list draws. Waited for: nothing in the air.
fn submission(does: &[Does], air: &[(usize, usize)], chosen: &[(usize, u32)], served: &[usize], wait: bool) -> Ran {
    let flown = |i: usize| touches(air, i, i + 1);
    let in_air = |from: usize, len: usize| !wait && touches(air, from, from + len);
    let left = |i: usize| served.contains(&i) || chosen.iter().any(|c| c.0 == i);
    let mut title: Vec<u32> = (0..CELLS).map(|i| if flown(i) && !wait { 1000 + i as u32 } else { i as u32 }).collect();
    let mut copy: Vec<u32> = (0..CELLS).map(|i| if flown(i) { i as u32 } else { title[i] }).collect();
    // What the landing takes for unchanged, and what nothing sends over.
    let mut reference = copy.clone();
    let mut pending: Vec<bool> = (0..CELLS).map(|i| flown(i) && !wait).collect();
    let (mut reads, mut other) = (vec![None; does.len()], vec![None; does.len()]);
    let bring = |title: &[u32], copy: &mut [u32], reference: &mut [u32], pending: &[bool], from: usize, to: usize| {
        for i in (from..to).filter(|&i| !pending[i]) {
            (copy[i], reference[i]) = (title[i], title[i]);
        }
    };
    // Our list's own writes are declared first.
    for &(i, _) in chosen {
        if let Does::Copy { dst, len, .. } = does[i] {
            bring(&title, &mut copy, &mut reference, &pending, dst, dst + len);
            pending[dst..dst + len].fill(true);
        }
    }
    let mut declared = pending.clone();
    for (i, d) in does.iter().enumerate() {
        match *d {
            Does::Copy { dst, src, len, .. } if !left(i) => {
                reads[i] = Some(title[src..src + len].to_vec());
                title.copy_within(src..src + len, dst);
            }
            Does::Fill { src, len, .. } if !left(i) => reads[i] = Some(title[src..src + len].to_vec()),
            Does::Read { from, to, .. } => reads[i] = Some(title[from..to].to_vec()),
            Does::Refresh { shadow: 0, from, to } => bring(&title, &mut copy, &mut reference, &pending, from, to),
            Does::Refresh { from, to, .. } => other[i] = Some((from, title[from..to].to_vec())),
            Does::Placed { dst, src, len } => {
                for at in [dst, src] {
                    bring(&title, &mut copy, &mut reference, &pending, at, at + len);
                }
                pending[dst..dst + len].fill(true);
                declared[dst..dst + len].fill(true);
                if !in_air(dst, len) && !in_air(src, len) {
                    title.copy_within(src..src + len, dst);
                    reference.splice(dst..dst + len, title[dst..dst + len].iter().copied());
                }
            }
            _ => {}
        }
    }
    let levels = chosen.iter().map(|c| c.1 + 1).max().unwrap_or(0);
    for level in 0..levels {
        let before = copy.clone();
        for &(i, _) in chosen.iter().filter(|c| c.1 == level) {
            let ((from, to), _) = reads_writes(&does[i]).unwrap();
            reads[i] = Some(before[from..to].to_vec());
            if let Does::Copy { dst, .. } = does[i] {
                copy[dst..dst + to - from].copy_from_slice(&before[from..to]);
            }
        }
    }
    for (i, d) in does.iter().enumerate() {
        match *d {
            Does::Placed { dst, src, len } => copy.copy_within(src..src + len, dst),
            Does::Fill { src, len, .. } if served.contains(&i) => reads[i] = Some(copy[src..src + len].to_vec()),
            _ => {}
        }
    }
    // The flights land, then this submission.
    for (i, cell) in title.iter_mut().enumerate() {
        if flown(i) && !wait && *cell == 1000 + i as u32 {
            *cell = i as u32;
        }
    }
    for i in (0..CELLS).filter(|&i| declared[i] && copy[i] != reference[i]) {
        title[i] = copy[i];
    }
    Ran { reads, other, title }
}

/// Random submissions with copies at their place, fills, buffer copies the
/// CPU keeps, textures and refreshes of two host copies over one memory:
/// whatever is not refused reads and leaves what it does behind the wait. The
/// last word has the submission that waits, not a plan of ours. Fails without
/// [`placed_unmet`] and without [`placed_elsewhere`].
#[test]
fn what_goes_without_the_wait_is_what_the_wait_gave() {
    let mut next = dice(0x5eed_2026);
    let (mut checked, mut with_served) = (0, 0);
    // Refused, and of those the ones that would have come out otherwise.
    let (mut unmet, mut behind_back) = ([0; 2], [0; 2]);
    for round in 0..200_000 {
        let mut air: Vec<(usize, usize)> = Vec::new();
        join_ranges(&mut air, (0..1 + next(3)).map(|_| (next(80), 1 + next(12))).map(|(at, n)| (at, at + n)));
        let asked = |at: usize, len: usize| touches(&air, at, at + len);
        let mut does: Vec<Does> = Vec::new();
        for _ in 0..2 + next(8) {
            let (mut at, other, mut len) = (next(80), next(80), 1 + next(10));
            if next(2) == 0
                && let Some((dst, n)) = does.iter().rev().find_map(|d| match *d {
                    Does::Placed { dst, len, .. } => Some((dst, len)),
                    _ => None,
                })
            {
                at = dst + next(n);
                len = len.min(CELLS - at).min(n + 2);
            }
            does.push(match next(12) {
                0 | 1 => Does::Copy { dst: at, src: other, len, asked: asked(at, len) || asked(other, len) },
                2..6 => Does::Fill { src: at, len, asked: asked(at, len), to: next(8) != 0 },
                6 => Does::Read { from: at, to: at + len, asked: asked(at, len) },
                7 => Does::Refresh { shadow: next(2), from: at, to: at + len },
                _ if meet((at, at + len), (other, other + len)) => continue,
                _ => Does::Placed { dst: at, src: other, len },
            });
        }
        let mut served = Vec::new();
        let Ok(chosen) = plan_with(&does, 2, true, true, &mut None, &mut served) else { continue };
        if chosen.is_empty() && served.is_empty() {
            continue;
        }
        // (As `take_steps` refuses for a copy done on the card.)
        let aside = chosen.iter().any(|&(i, _)| matches!(does[i], Does::Copy { dst, len, .. } if elsewhere(&does, 0, dst, dst + len)));
        // A CPU copy onto itself is undefined on both sides.
        if aside || does.iter().any(|d| matches!(*d, Does::Copy { dst, src, len, .. } if meet((dst, dst + len), (src, src + len)))) {
            continue;
        }
        let mut done = vec![false; does.len()];
        for i in chosen.iter().map(|c| c.0).chain(served.iter().map(|s| s.0)) {
            done[i] = true;
        }
        let held = |p: usize| match does[p] {
            Does::Placed { dst, src, len } if asked(dst, len) || asked(src, len) => Some(0usize),
            _ => None,
        };
        let shown: Vec<usize> = served.iter().map(|s| s.0).collect();
        let both = || (submission(&does, &air, &chosen, &shown, false), submission(&does, &air, &[], &[], true));
        // Whether a refused one would have come out otherwise.
        let apart = || {
            let (went, waited) = both();
            went != waited
        };
        if placed_unmet(&does, &done, |p| if held(p).is_some() { place::Waits::ForReaders } else { place::Waits::No }) {
            unmet[0] += 1;
            unmet[1] += usize::from(apart());
            continue;
        }
        if placed_elsewhere(&does, &done, held) {
            behind_back[0] += 1;
            behind_back[1] += usize::from(apart());
            continue;
        }
        checked += 1;
        with_served += usize::from(!served.is_empty());
        let (went, waited) = both();
        let what = || format!("round {round}: {does:?}, flights {air:?}: {chosen:?} {served:?}");
        assert_eq!(went.reads, waited.reads, "{}", what());
        assert_eq!(went.title, waited.title, "{}", what());
        // Through the second copy: the bytes of copies at their place. (What
        // flights wrote reaches it with their landing, with every rule.)
        let placed = |i: usize| does.iter().any(|d| matches!(*d, Does::Placed { dst, len, .. } if (dst..dst + len).contains(&i)));
        for (a, b) in went.other.iter().zip(&waited.other) {
            let (Some((from, a)), Some((_, b))) = (a, b) else { continue };
            for (k, (a, b)) in a.iter().zip(b).enumerate().filter(|(k, _)| placed(from + k)) {
                assert_eq!(a, b, "cell {} through the second copy, {}", from + k, what());
            }
        }
        // A fill shown a copy's bytes: also what it finds in plain order.
        let mut memory: Vec<u32> = (0..CELLS as u32).collect();
        for (i, d) in does.iter().enumerate() {
            match *d {
                Does::Copy { dst, src, len, .. } | Does::Placed { dst, src, len } => memory.copy_within(src..src + len, dst),
                Does::Fill { src, len, .. } if shown.contains(&i) => {
                    assert_eq!(went.reads[i].as_deref(), Some(&memory[src..src + len]), "{}", what());
                }
                _ => {}
            }
        }
    }
    eprintln!("{checked} went without the wait, {with_served} with fills shown a copy's bytes; refused, and of those wrong without: {unmet:?} unmet, {behind_back:?} elsewhere");
    assert!(checked > 5000 && with_served > 500 && unmet[0] > 500 && behind_back[0] > 100);
    assert!(unmet[1] > 50 && behind_back[1] > 50, "no refusal was needed: {unmet:?} {behind_back:?}");
}

/// Each of the two reasons alone.
#[test]
fn a_placed_copy_looked_at_elsewhere_refuses() {
    let placed = Does::Placed { dst: 2000, src: 3000, len: 64 };
    let refused = |more: &[Does], done: &[bool], shadow: Option<usize>| {
        let does: Vec<Does> = std::iter::once(placed).chain(more.iter().copied()).collect();
        let done: Vec<bool> = std::iter::once(false).chain(done.iter().copied()).collect();
        placed_elsewhere(&does, &done, |_| shadow)
    };
    let seen = |shadow| Does::Refresh { shadow, from: 2032, to: 2033 };
    assert!(refused(&[seen(8)], &[false], Some(7)));
    assert!(!refused(&[seen(7)], &[false], Some(7)), "its own host copy");
    assert!(!refused(&[seen(8)], &[false], None), "title memory has it");
    assert!(!refused(&[Does::Refresh { shadow: 8, from: 2064, to: 2100 }], &[false], Some(7)), "beside it");
    let over = Does::Copy { dst: 2060, src: 100, len: 8, asked: false };
    assert!(refused(&[over], &[false], Some(7)));
    assert!(refused(&[over], &[false], None), "whoever waits");
    assert!(refused(&[Does::Copy { dst: 3000, src: 100, len: 8, asked: false }], &[false], None), "its source");
    assert!(!refused(&[over], &[true], Some(7)), "done on the card: another rule's");
    assert!(!placed_elsewhere(&[over, placed], &[false, false], |_| Some(7)), "ahead of it");
}

// The tests below run on the card, each in a process of its own
// ([`each_in_a_process_of_its_own`] runs all of them).

/// Every test of the card here and in `crate::pool`'s review, one process each:
/// `cargo test -p victory-gpu --lib each_in_a_process -- --ignored --nocapture`.
#[test]
#[ignore = "runs the others"]
fn each_in_a_process_of_its_own() {
    let mut failed = Vec::new();
    for name in [
        "host::card_steps::review::on_the_card_a_copy_whose_source_a_flight_writes_waits",
        "host::card_steps::review::on_the_card_another_host_copy_of_the_same_submission_sees_the_copy",
        "host::card_steps::review::on_the_card_another_host_copy_of_the_next_submission_sees_the_copy",
        "host::card_steps::review::on_the_card_draws_behind_copies_read_their_bytes_served",
        "host::card_steps::review::on_the_card_draws_behind_copies_read_their_bytes_waited",
        "pool::review::a_buffer_the_stalled_card_still_reads_is_not_handed_out",
        "host::upcheck::tests::copies_stand_where_the_list_has_them_on_the_card",
        "host::upcheck::tests::copies_stand_where_the_list_has_them_mixed",
        "host::card_steps::tests::a_copy_behind_a_flight_reads_what_the_flight_wrote",
    ] {
        let ran = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "--test-threads=1", "--nocapture", name])
            .envs([("VICTORY_RELAY", "2"), ("VICTORY_RELAY_COPY", "1"), ("VICTORY_CARD_STEPS", "2")])
            .output()
            .unwrap();
        let (out, err) = (String::from_utf8_lossy(&ran.stdout), String::from_utf8_lossy(&ran.stderr));
        eprintln!("--- {name}: {}\n{}", ran.status, err.lines().filter(|l| !l.is_empty()).take(12).collect::<Vec<_>>().join("\n"));
        if !ran.status.success() || !out.contains("1 passed") {
            failed.push(name);
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn switches(more: &[(&str, &str)]) -> &'static Host {
    let always = [
        ("VICTORY_RELAY", "2"),
        ("VICTORY_RELAY_COPY", "1"),
        ("VICTORY_CARD_STEPS", "2"),
        ("VICTORY_CARD_BUFFERS_MIN_KB", "64"),
        ("VICTORY_WC_NO_BACK", "0"),
    ];
    for (k, v) in always.iter().chain(more) {
        // SAFETY: the first thing of a process of one test.
        unsafe { std::env::set_var(k, v) };
    }
    let host = host().expect("a card");
    assert!(relay_exact() && stage() == 2);
    host
}

const LEN: usize = 4 << 20;

fn title(len: usize) -> (&'static mut [u8], usize) {
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
    const WRITE_WATCH: u32 = 0x20_0000;
    // SAFETY: memory of our own, never freed.
    let base = unsafe { VirtualAlloc(std::ptr::null(), len, MEM_RESERVE | MEM_COMMIT | WRITE_WATCH, PAGE_READWRITE) }.cast::<u8>();
    assert!(!base.is_null());
    // SAFETY: `len` bytes just committed.
    (unsafe { std::slice::from_raw_parts_mut(base, len) }, base as usize)
}

/// Work for the card that takes some tens of milliseconds.
struct Slow(ID3D12Resource, ID3D12Resource);

impl Slow {
    fn new(host: &Host) -> Slow {
        Slow(host.uav_buffer(64 << 20).unwrap(), host.uav_buffer(64 << 20).unwrap())
    }

    fn record(&self, list: &HostList) {
        for _ in 0..60 {
            // SAFETY: an open list; live buffers.
            unsafe {
                list.list.CopyBufferRegion(&self.1, 0, &self.0, 0, 64 << 20);
                list.list
                    .ResourceBarrier(&[transition(&self.1, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
            }
        }
    }
}

/// A shader's stand-in: `bytes` go to title address `at` of the copy.
fn shader(host: &Host, list: &HostList, shadow: &Arc<Shadow>, at: usize, bytes: &[u8]) {
    let (upload, data) = host.upload_buffer(bytes.len() as u64).unwrap();
    // SAFETY: the mapping; an open list and live buffers.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
        list.list
            .CopyBufferRegion(&shadow.buffer, shadow.offset(at as u64), &upload, 0, bytes.len() as u64);
        list.list
            .ResourceBarrier(&[transition(&shadow.buffer, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)]);
    }
    list.keep(&upload);
}

/// A program that reads 256 bytes of constants of a descriptor table.
struct Draws {
    heap: &'static crate::descriptor::Heap,
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    out: ID3D12Resource,
    seen: *mut u8,
}

const OUT: u64 = 1 << 20;

impl Draws {
    fn new(host: &Host) -> Draws {
        const SOURCE: &str = r#"
#define RS "DescriptorTable(CBV(b0,flags=DESCRIPTORS_VOLATILE|DATA_VOLATILE)), UAV(u0), RootConstants(num32BitConstants=1,b1)"
cbuffer C : register(b0) { uint4 c[16]; };
cbuffer K : register(b1) { uint at; };
RWByteAddressBuffer o : register(u0);
[RootSignature(RS)]
[numthreads(16, 1, 1)]
void main(uint i : SV_DispatchThreadID) { o.Store4(at + i * 16, c[i]); }
"#;
        let code = compile(SOURCE, windows::core::s!("main"), windows::core::s!("cs_5_1")).unwrap();
        // SAFETY: plain creation from bytes that live through the calls.
        let (root, pipeline) = unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
            let pipeline = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .unwrap();
            (root, pipeline)
        };
        let (out, seen) = host.shared_buffer_own(OUT).unwrap();
        Draws { heap: crate::descriptor::test_heap(1024), root, pipeline, out, seen }
    }

    /// As `draw.rs` binds a constant buffer of a table: `at` of `out` gets the
    /// 256 bytes at title address `from`.
    fn draw(&self, list: &HostList, from: usize, at: usize) {
        let heap = self.heap.host().expect("a host heap");
        let index = heap.dynamic(1).expect("a slot");
        let (buffer, gpu, to) = list.scratch_held(256).unwrap();
        list.defer_constants(to, from as *const u8, 256, (std::ptr::from_ref(self.heap) as usize, index));
        heap.constant_at(index, &buffer, gpu, 256);
        // SAFETY: an open list; live objects.
        unsafe {
            list.list.SetDescriptorHeaps(&[Some(heap.heap.clone())]);
            list.list.SetComputeRootSignature(&self.root);
            list.list.SetPipelineState(&self.pipeline);
            list.list.SetComputeRootDescriptorTable(0, heap.gpu_handle(index));
            list.list.SetComputeRootUnorderedAccessView(1, self.out.GetGPUVirtualAddress());
            list.list.SetComputeRoot32BitConstant(2, at as u32, 0);
            list.list.Dispatch(1, 1, 1);
        }
    }

    fn read(&self, at: usize) -> &[u8] {
        // SAFETY: inside the mapping; the lists that write it have landed.
        unsafe { std::slice::from_raw_parts(self.seen.add(at), 256) }
    }
}

fn pattern(seed: usize, len: usize) -> Vec<u8> {
    let mut next = dice(seed as u64 * 0x9e37 + 77);
    (0..len).map(|_| next(255) as u8 + 1).collect()
}

/// Copies at their place, shader writes and draws with constants in random
/// order behind a flight that writes everything: every draw reads what stands
/// before it in its list, and title memory ends with the last of everything.
/// `served`: with fills shown the copies' bytes (else each round waits, and a
/// shader of the same list writes no source ahead of its copy: the wait takes
/// such a source from before the list).
fn draws_behind_copies(host: &Host, served: bool) {
    let (memory, start) = title(LEN);
    crate::shadow::register(0xa001, start as u64, LEN as u64);
    let shadow = crate::shadow::find(start as u64, 64).unwrap();
    assert!(shadow.carded());
    let (slow, draws) = (Slow::new(host), Draws::new(host));
    const D: usize = 1 << 20;
    const S: usize = 2 << 20;
    const SLOT: usize = 512;
    const SLOTS: usize = 16;
    let mut model = vec![0u8; LEN];
    let mut next = dice(if served { 11 } else { 12 });
    let mut lists = Vec::new();
    // (Its source counts as the shaders' once they have written.)
    let first = host.new_list().unwrap();
    shadow.refresh(&first, start as u64, LEN as u64);
    shadow.gpu_writes(&first, start as u64, LEN as u64);
    first.close();
    host.execute_own(&first);
    settle_now(WHY_SYNC);
    lists.push(first);
    let before = (SERVED.load(Ordering::Relaxed), DONE[3].load(Ordering::Relaxed));
    let mut drawn = 0;
    for round in 0..100usize {
        let a = host.new_list().unwrap();
        shadow.refresh(&a, start as u64, LEN as u64);
        shadow.gpu_writes(&a, start as u64, LEN as u64);
        slow.record(&a);
        for k in 0..4 {
            let (at, bytes) = (S + next(SLOTS) * SLOT, pattern(round * 64 + k, SLOT));
            shader(host, &a, &shadow, start + at, &bytes);
            model[at..at + SLOT].copy_from_slice(&bytes);
        }
        a.close();
        // Recorded ahead of the flight's sending: it is in the air for all of it.
        let mut wanted: Vec<(usize, Vec<u8>, String)> = Vec::new();
        let b = host.new_list().unwrap();
        // Sources this list's shaders wrote: no constants are read of them.
        let mut own = [false; SLOTS];
        // Destinations its copies wrote: most of its draws are of those.
        let mut put: Vec<usize> = Vec::new();
        let mut told = String::new();
        for op in 0..4 + next(12) {
            let (d, s) = (next(SLOTS), next(SLOTS));
            match if op == 0 { 0 } else { next(8) } {
                0 | 1 => {
                    let (to, from) = (D + d * SLOT, S + s * SLOT);
                    assert!(b.place_copy(start + to, start + from, SLOT));
                    model.copy_within(from..from + SLOT, to);
                    put.push(d);
                    told += &format!("\n  copy D{d} <- S{s}");
                }
                2 if served => {
                    let bytes = pattern(round * 64 + 32 + op, SLOT);
                    shadow.gpu_writes(&b, (start + S + s * SLOT) as u64, SLOT as u64);
                    shader(host, &b, &shadow, start + S + s * SLOT, &bytes);
                    model[S + s * SLOT..][..SLOT].copy_from_slice(&bytes);
                    own[s] = true;
                    told += &format!("\n  shader S{s}");
                }
                _ => {
                    let (half, d) = (next(2) * 256, if next(3) == 0 { d } else { put[next(put.len())] });
                    let from = if next(5) == 0 && !own[s] { S + s * SLOT } else { D + d * SLOT } + half;
                    let at = wanted.len() * 256;
                    draws.draw(&b, start + from, at);
                    wanted.push((at, model[from..from + 256].to_vec(), format!("draw of {from:#x}")));
                    told += &format!("\n  draw {from:#x}");
                }
            }
        }
        b.close();
        // A submission behind it that reads what the copies put, as constants.
        let c = host.new_list().unwrap();
        for _ in 0..2 {
            let from = D + next(SLOTS) * SLOT;
            let at = wanted.len() * 256;
            draws.draw(&c, start + from, at);
            wanted.push((at, model[from..from + 256].to_vec(), format!("next submission's draw of {from:#x}")));
        }
        c.close();
        host.execute_own(&a);
        host.execute_own(&b);
        host.execute_own(&c);
        settle_now(WHY_SYNC);
        for (at, bytes, what) in &wanted {
            assert!(draws.read(*at) == &bytes[..], "round {round}, {what}: {:#x}, not {:#x}{told}", draws.read(*at)[0], bytes[0]);
            drawn += 1;
        }
        for at in [D, S] {
            let n = SLOT * SLOTS;
            if let Some(k) = (0..n).find(|&k| memory[at + k] != model[at + k]) {
                panic!("round {round}: title memory +{:#x} is {:#x}, not {:#x}{told}", at + k, memory[at + k], model[at + k]);
            }
        }
        lists.extend([a, b, c]);
    }
    let after = (SERVED.load(Ordering::Relaxed) - before.0, DONE[3].load(Ordering::Relaxed) - before.1);
    eprintln!("{drawn} draws right; {} fills shown a copy's bytes, {} submissions refused and waited", after.0, after.1);
    assert_eq!(after.0 > 100, served, "{after:?}");
    assert_eq!(host.log_messages(), None);
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
}

#[test]
#[ignore = "wants a process of its own"]
fn on_the_card_draws_behind_copies_read_their_bytes_served() {
    draws_behind_copies(switches(&[("VICTORY_PLACED_FILLS", "1")]), true);
}

#[test]
#[ignore = "wants a process of its own"]
fn on_the_card_draws_behind_copies_read_their_bytes_waited() {
    draws_behind_copies(switches(&[("VICTORY_PLACED_FILLS", "0")]), false);
}

/// Two title buffers over one memory, each with its host copy. A draw behind
/// the copy reads its bytes as constants (shown), and they are read through the
/// other host copy: in the same submission, or in the next one.
fn read_through_the_other(same: bool) {
    let host = switches(&[("VICTORY_PLACED_FILLS", "1")]);
    let (_, start) = title(LEN);
    let inner = start + (1 << 20);
    crate::shadow::register(0xb001, start as u64, LEN as u64);
    let big = crate::shadow::find(start as u64, LEN as u64).unwrap();
    crate::shadow::register(0xb002, inner as u64, 1 << 16);
    let small = crate::shadow::find(inner as u64, 64).unwrap();
    assert!(!Arc::ptr_eq(&big, &small));
    let (slow, draws) = (Slow::new(host), Draws::new(host));
    let (src, dst) = (inner + 0x8000, inner + 0x1000);
    let mut lists = Vec::new();
    let all = host.new_list().unwrap();
    big.refresh(&all, start as u64, LEN as u64);
    small.refresh(&all, inner as u64, 1 << 16);
    small.gpu_writes(&all, inner as u64, 1 << 16);
    all.close();
    host.execute_own(&all);
    settle_now(WHY_SYNC);
    lists.push(all);
    let (mut wrong, mut served) = (0, 0);
    for round in 0..8 {
        let bytes = pattern(round + 900, 512);
        let a = host.new_list().unwrap();
        small.refresh(&a, inner as u64, 1 << 16);
        small.gpu_writes(&a, inner as u64, 1 << 16);
        slow.record(&a);
        shader(host, &a, &small, src, &bytes);
        a.close();
        let b = host.new_list().unwrap();
        assert!(b.place_copy(dst, src, 512));
        draws.draw(&b, dst, 0);
        let next = host.new_list().unwrap();
        let reads = if same { &b } else { &next };
        big.refresh(reads, dst as u64, 256);
        // SAFETY: an open list; live buffers.
        unsafe { reads.list.CopyBufferRegion(&draws.out, 4096, &big.buffer, big.offset(dst as u64), 256) };
        b.close();
        next.close();
        let was = SERVED.load(Ordering::Relaxed);
        host.execute_own(&a);
        host.execute_own(&b);
        host.execute_own(&next);
        settle_now(WHY_SYNC);
        served += SERVED.load(Ordering::Relaxed) - was;
        assert!(draws.read(0) == &bytes[..256], "round {round}: the draw");
        wrong += usize::from(draws.read(4096) != &bytes[..256]);
        lists.extend([a, b, next]);
    }
    eprintln!("{wrong} of 8 rounds read other bytes through the other copy, {served} fills shown a copy's bytes");
    assert_eq!(wrong, 0);
    assert_eq!(served > 0, !same, "the first waits, the second does not");
}

#[test]
#[ignore = "wants a process of its own"]
fn on_the_card_another_host_copy_of_the_same_submission_sees_the_copy() {
    read_through_the_other(true);
}

#[test]
#[ignore = "wants a process of its own"]
fn on_the_card_another_host_copy_of_the_next_submission_sees_the_copy() {
    read_through_the_other(false);
}

/// With the switches off: a copy at its place that takes its source on the CPU
/// (no shader had written it when the list was recorded), a flight that writes
/// that source, and beside it constants that the flight writes too. The card
/// brings the constants, so nothing asked for the copy's wait.
#[test]
#[ignore = "wants a process of its own"]
fn on_the_card_a_copy_whose_source_a_flight_writes_waits() {
    let host = switches(&[("VICTORY_PLACED_FILLS", "0"), ("VICTORY_PLACED_ORDER", "0"), ("VICTORY_PLACED_READS", "0")]);
    let (memory, start) = title(LEN);
    let (sources, other) = title(1 << 20);
    crate::shadow::register(0xc001, start as u64, LEN as u64);
    let shadow = crate::shadow::find(start as u64, 64).unwrap();
    crate::shadow::register(0xc002, other as u64, 1 << 20);
    let from = crate::shadow::find(other as u64, 64).unwrap();
    let (slow, draws) = (Slow::new(host), Draws::new(host));
    sources[..512].fill(0x11);
    let constants = start + (3 << 20);
    let all = host.new_list().unwrap();
    shadow.refresh(&all, start as u64, LEN as u64);
    from.refresh(&all, other as u64, 1 << 20);
    all.close();
    host.execute_own(&all);
    settle_now(WHY_SYNC);
    let b = host.new_list().unwrap();
    assert!(b.place_copy(start + 4096, other, 512));
    draws.draw(&b, constants, 0);
    b.close();
    let (bytes, shown) = (pattern(5, 512), pattern(6, 256));
    let a = host.new_list().unwrap();
    from.gpu_writes(&a, other as u64, 512);
    shadow.gpu_writes(&a, constants as u64, 256);
    slow.record(&a);
    shader(host, &a, &from, other, &bytes);
    shader(host, &a, &shadow, constants, &shown);
    a.close();
    host.execute_own(&a);
    host.execute_own(&b);
    settle_now(WHY_SYNC);
    assert!(draws.read(0) == &shown[..], "the constants");
    assert!(sources[..512] == bytes[..], "what the flight wrote");
    assert!(memory[4096..4608] == bytes[..], "the copy took its source from before the flight: {:#x}", memory[4096]);
}
