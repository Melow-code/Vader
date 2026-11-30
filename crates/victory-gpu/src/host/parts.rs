//! Where the card's time of a frame goes (`VICTORY_CARD_PARTS=1`; off by
//! default; every build): a timestamp in front of and behind each part of a
//! submission, read when the card has passed it.
//!
//! The card's clock says the card has work of ours 93 % of a frame, and the
//! system's counter says the same; neither says whose work it is, nor whether
//! the card gets anything done. This does, by the frame: the title's lists
//! (those with indirect draws, whose time is also fitted to their number of
//! executions: what each costs and what is there without any; and the others),
//! what goes up to copies in the card's memory and is hashed, steps done on the
//! card in front of the lists, the compares behind them, and the card's time
//! between submissions.
//!
//! Lists made ahead, each a timestamp and its way into memory the PC reads,
//! stand among a submission's lists, as with the timeline's ([`super::stamps`]).
//! A timestamp is written when everything ahead of it has finished, so a part's
//! time is from where the part ahead ended to where it ended itself. The stamps
//! cost the card about a microsecond each, some 300 a frame.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::Interface;

use super::*;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_CARD_PARTS"))
}

/// Stamps in the ring: several frames of them.
const RING: u32 = 4096;

/// What lies between a stamp and the one ahead of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// Nothing: the first of a submission.
    Begin,
    /// What goes up to copies in the card's memory.
    Up,
    /// Steps done on the card.
    Steps,
    /// A title list, with the indirect executions and the other draws and
    /// dispatches it holds.
    List(u32, u32),
    /// The compares of what shaders wrote.
    Compare,
}

/// What a list holds, counted as it is recorded.
#[derive(Default)]
pub(crate) struct Counts([AtomicU32; 2]);

impl Counts {
    pub(crate) fn indirect(&self) {
        self.0[0].fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn direct(&self) {
        self.0[1].fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn reset(&self) {
        self.0.iter().for_each(|n| n.store(0, Ordering::Relaxed));
    }

    pub(super) fn part(&self) -> Part {
        Part::List(self.0[0].load(Ordering::Relaxed), self.0[1].load(Ordering::Relaxed))
    }
}

/// Milliseconds of a kind of list against its number of executions: the line
/// that fits them best.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Fit {
    n: f64,
    x: f64,
    y: f64,
    xx: f64,
    xy: f64,
}

impl Fit {
    fn add(&mut self, x: f64, y: f64) {
        self.n += 1.0;
        self.x += x;
        self.y += y;
        self.xx += x * x;
        self.xy += x * y;
    }

    /// What each costs, and what a list costs without any. `None` if the
    /// lists all hold as many.
    fn line(&self) -> Option<(f64, f64)> {
        let d = self.n * self.xx - self.x * self.x;
        (d > 0.5).then(|| {
            let each = (self.n * self.xy - self.x * self.y) / d;
            (each, (self.y - each * self.x) / self.n)
        })
    }
}

/// Sums since the last frame line, in the card's ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Sums {
    up: u64,
    steps: u64,
    compare: u64,
    between: u64,
    /// Lists with indirect executions, and the others: how many, their ticks.
    indirect: (u64, u64),
    other: (u64, u64),
    executions: u64,
    fit: Fit,
}

impl Sums {
    /// A submission's parts and the ticks at their ends. `last`: where the
    /// submission before it ended.
    fn add(&mut self, parts: &[(Part, u64)], last: &mut u64) {
        let mut from = 0;
        for &(part, at) in parts {
            let ticks = at.saturating_sub(from);
            match part {
                Part::Begin => {
                    if *last != 0 {
                        self.between += at.saturating_sub(*last);
                    }
                }
                Part::Up => self.up += ticks,
                Part::Steps => self.steps += ticks,
                Part::Compare => self.compare += ticks,
                Part::List(0, _) => {
                    self.other.0 += 1;
                    self.other.1 += ticks;
                }
                Part::List(n, _) => {
                    self.indirect.0 += 1;
                    self.indirect.1 += ticks;
                    self.executions += u64::from(n);
                    self.fit.add(f64::from(n), ticks as f64);
                }
            }
            from = at;
        }
        *last = from;
    }
}

struct Rig {
    lists: Vec<ID3D12CommandList>,
    back: usize,
    frequency: u64,
    _kept: (ID3D12CommandAllocator, ID3D12QueryHeap, ID3D12Resource),
}

// SAFETY: free-threaded objects, and a mapping only read.
unsafe impl Send for Rig {}
// SAFETY: as above.
unsafe impl Sync for Rig {}

/// Submissions on the card: their stamps in order, and the fence value behind them.
#[derive(Default)]
struct Ring {
    next: u32,
    /// Stamps taken and not read yet.
    taken: u32,
    flying: VecDeque<(u64, Vec<(Part, u32)>)>,
    sums: Sums,
    last: u64,
    /// Submissions without stamps for want of room.
    missed: u64,
}

static RING_OF: Mutex<Option<Ring>> = Mutex::new(None);

fn rig(host: &Host) -> Option<&'static Rig> {
    static RIG: OnceLock<Option<Rig>> = OnceLock::new();
    RIG.get_or_init(|| match make(host) {
        Ok(rig) => Some(rig),
        Err(e) => {
            tracing::warn!(error = %e, "the card's parts are not timed (VICTORY_CARD_PARTS)");
            None
        }
    })
    .as_ref()
}

fn make(host: &Host) -> windows::core::Result<Rig> {
    let Some((buffer, back)) = host.shared_buffer(8 * u64::from(RING)) else {
        return Err(windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY));
    };
    // SAFETY: plain object creation; a fresh mapping of that size.
    unsafe {
        std::ptr::write_bytes(back, 0, 8 * RING as usize);
        let mut heap: Option<ID3D12QueryHeap> = None;
        host.device.CreateQueryHeap(
            &D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                Count: RING,
                NodeMask: 0,
            },
            &mut heap,
        )?;
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
        let mut lists = Vec::with_capacity(RING as usize);
        for at in 0..RING {
            let list: ID3D12GraphicsCommandList =
                host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.EndQuery(&heap, D3D12_QUERY_TYPE_TIMESTAMP, at);
            list.ResolveQueryData(&heap, D3D12_QUERY_TYPE_TIMESTAMP, at, 1, &buffer, u64::from(at) * 8);
            list.Close()?;
            lists.push(list.cast()?);
        }
        Ok(Rig {
            lists,
            back: back as usize,
            frequency: host.queue.GetTimestampFrequency()?,
            _kept: (allocator, heap, buffer),
        })
    }
}

/// The stamps of one submission, as they are put among its lists.
pub(super) struct Submission {
    rig: &'static Rig,
    stamps: Vec<(Part, u32)>,
}

impl Submission {
    /// The stamps of a submission of `lists` lists at most, if it is timed:
    /// two of ours in front, one at the end, one for the compares.
    pub(super) fn begin(host: &Host, lists: usize) -> Option<Submission> {
        if !on() {
            return None;
        }
        let rig = rig(host)?;
        let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
        let ring = ring.get_or_insert_with(Ring::default);
        // SAFETY: a plain query.
        ring.read(unsafe { host.fence.GetCompletedValue() }, rig);
        if ring.taken + lists as u32 + 4 > RING {
            ring.missed += 1;
            return None;
        }
        Some(Submission { rig, stamps: Vec::with_capacity(lists + 4) })
    }

    /// The list that stands behind `part`.
    pub(super) fn stamp(&mut self, part: Part) -> ID3D12CommandList {
        let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
        let ring = ring.get_or_insert_with(Ring::default);
        let at = ring.next;
        ring.next = (at + 1) % RING;
        ring.taken += 1;
        self.stamps.push((part, at));
        self.rig.lists[at as usize].clone()
    }

    /// Whether a stamp stands in front of it.
    pub(super) fn begun(&self) -> bool {
        !self.stamps.is_empty()
    }

    /// Sent; the fence reaches `value` when the card has run it.
    pub(super) fn sent(self, value: u64) {
        let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
        ring.get_or_insert_with(Ring::default).flying.push_back((value, self.stamps));
    }
}

impl Ring {
    /// Takes what the card has run.
    fn read(&mut self, completed: u64, rig: &Rig) {
        while self.flying.front().is_some_and(|f| f.0 <= completed) && completed != u64::MAX {
            let Some((_, stamps)) = self.flying.pop_front() else {
                break;
            };
            self.taken -= stamps.len() as u32;
            let parts: Vec<(Part, u64)> = stamps
                .iter()
                // SAFETY: inside the mapping; the card has written it.
                .map(|&(part, at)| (part, unsafe { std::ptr::read_volatile((rig.back as *const u64).add(at as usize)) }))
                .collect();
            self.sums.add(&parts, &mut self.last);
        }
    }
}

/// `lists` (a submission's, each run's from `firsts` on, and after the last
/// run its compares if `compare`) with a stamp behind each run and the
/// compares; `firsts` goes on saying where the runs begin, and where the first
/// part of `lists` ends what is ahead of the first run goes with it.
pub(super) fn among<L>(
    lists: Vec<L>,
    firsts: &mut [usize],
    compare: bool,
    parts: &[Part],
    mut stamp: impl FnMut(Part) -> L,
) -> Vec<L> {
    let mut out = Vec::with_capacity(lists.len() + firsts.len() + 1);
    let runs_end = lists.len() - usize::from(compare);
    let mut at = 0;
    for (k, list) in lists.into_iter().enumerate() {
        // The run before ends where the next one begins.
        while at < firsts.len() && k == firsts[at] && k < runs_end {
            if at > 0 {
                out.push(stamp(parts[at - 1]));
            }
            firsts[at] = out.len();
            at += 1;
        }
        if compare && k == runs_end && at > 0 {
            out.push(stamp(parts[at - 1]));
        }
        out.push(list);
    }
    match (compare, at) {
        (true, _) => out.push(stamp(Part::Compare)),
        (false, 0) => {}
        (false, at) => out.push(stamp(parts[at - 1])),
    }
    out
}

/// With the frame line, over `frames` frames.
pub(super) fn line(frames: f64) {
    if !on() {
        return;
    }
    let Some(host) = host() else { return };
    let Some(rig) = rig(host) else { return };
    let (sums, missed) = {
        let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
        let ring = ring.get_or_insert_with(Ring::default);
        // SAFETY: a plain query.
        ring.read(unsafe { host.fence.GetCompletedValue() }, rig);
        (std::mem::take(&mut ring.sums), std::mem::take(&mut ring.missed))
    };
    let each = 1000.0 / rig.frequency.max(1) as f64;
    let ms = |ticks: u64| ticks as f64 * each / frames;
    let (slope, without) = sums.fit.line().unwrap_or_default();
    tracing::info!(
        "the card's time per frame by part (VICTORY_CARD_PARTS): title lists with indirect draws {:.2} ms ({:.1} lists, {:.0} \
         executions; by the lists' fit {:.2} us an execution and {:.3} ms a list without any), other title lists {:.2} ms ({:.1}), sent up \
         and hashed {:.2}, steps done on the card {:.2}, compares {:.2}, between submissions {:.2}; {missed} submissions not timed",
        ms(sums.indirect.1),
        sums.indirect.0 as f64 / frames,
        sums.executions as f64 / frames,
        slope * each * 1000.0,
        without * each,
        ms(sums.other.1),
        sums.other.0 as f64 / frames,
        ms(sums.up),
        ms(sums.steps),
        ms(sums.compare),
        ms(sums.between),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare_submission<T>(
        submitted: &Mutex<u64>,
        prepare: impl FnOnce() -> T,
    ) -> (std::sync::MutexGuard<'_, u64>, T) {
        // The ring's invariant check must not see slots reserved by an unsent submission.
        let submitted = submitted.lock().unwrap_or_else(|e| e.into_inner());
        let prepared = prepare();
        (submitted, prepared)
    }

    #[test]
    fn stamp_slots_are_prepared_under_the_submission_lock() {
        let submitted = Mutex::new(0);
        let (_guard, ()) = prepare_submission(&submitted, || {
            assert!(matches!(submitted.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
        });
    }

    /// What a list is in these tests: a name.
    fn run(lists: &[&str], mut firsts: Vec<usize>, compare: bool, parts: &[Part]) -> (String, Vec<usize>) {
        let out = among(lists.iter().map(|l| l.to_string()).collect(), &mut firsts, compare, parts, |p| format!("{p:?}"));
        (out.join(" "), firsts)
    }

    #[test]
    fn a_stamp_stands_behind_each_run() {
        let parts = [Part::Steps, Part::List(3, 1), Part::List(0, 2)];
        // Ours (with a prelude), a run with a prelude, one without, compares.
        let (out, firsts) = run(&["p0", "ours", "p1", "a", "b", "check"], vec![0, 2, 4], true, &parts);
        assert_eq!(out, "p0 ours Steps p1 a List(3, 1) b List(0, 2) check Compare");
        assert_eq!(firsts, [0, 3, 6]);
        // No compares, and a list in front of the first run.
        let (out, firsts) = run(&["marks", "a", "b"], vec![1, 2], false, &parts[1..]);
        assert_eq!(out, "marks a List(3, 1) b List(0, 2)");
        assert_eq!(firsts, [1, 3]);
        let (out, _) = run(&["a"], vec![0], true, &[]);
        assert_eq!(out, "a Compare");
    }

    #[test]
    fn each_part_has_the_time_to_its_end() {
        let mut sums = Sums::default();
        let mut last = 0;
        let parts = [(Part::Begin, 100), (Part::Up, 130), (Part::Steps, 140), (Part::List(2, 0), 200), (Part::List(0, 9), 250), (Part::Compare, 255)];
        sums.add(&parts, &mut last);
        assert_eq!((sums.up, sums.steps, sums.compare, sums.between), (30, 10, 5, 0));
        assert_eq!((sums.indirect, sums.other, sums.executions), ((1, 60), (1, 50), 2));
        sums.add(&[(Part::Begin, 300), (Part::List(1, 0), 340)], &mut last);
        assert_eq!((sums.between, sums.indirect, last), (45, (2, 100), 340));
    }

    #[test]
    fn the_fit_finds_what_an_execution_costs() {
        let mut fit = Fit::default();
        assert_eq!(fit.line(), None);
        for n in [1.0, 4.0, 10.0, 50.0] {
            fit.add(n, 100.0 + 7.0 * n);
        }
        let (each, without) = fit.line().unwrap();
        assert!((each - 7.0).abs() < 1e-6 && (without - 100.0).abs() < 1e-6, "{each} {without}");
    }

    /// Review: whatever the runs are, each stays whole and in order, its stamp
    /// behind it, and `firsts` says where each begins (submissions are cut there).
    #[test]
    fn stamps_never_part_a_run() {
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        for _ in 0..20_000 {
            let runs = next(7) as usize;
            let (mut lists, mut firsts, mut parts, mut want) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            // What goes ahead of the first run stands among its lists.
            if runs > 0 && next(2) == 0 {
                lists.push("marks".to_string());
            }
            for r in 0..runs {
                firsts.push(if r == 0 { 0 } else { lists.len() });
                for k in 0..1 + next(2) {
                    lists.push(format!("{r}.{k}"));
                }
                parts.push(Part::List(r as u32, 0));
                want.push(lists[firsts[r]].clone());
            }
            let compare = next(2) == 0;
            if compare {
                lists.push("check".into());
            }
            if lists.is_empty() {
                continue;
            }
            let mut out = among(lists.clone(), &mut firsts, compare, &parts, |p| format!("<{p:?}"));
            for (r, want) in want.iter().enumerate() {
                assert_eq!(&out[firsts[r]], want);
                // The stamp ahead of where a run begins is the last run's.
                if r > 0 {
                    assert_eq!(out[firsts[r] - 1], format!("<{:?}", parts[r - 1]));
                }
            }
            assert!(out.last().unwrap().starts_with('<'));
            let stamps = out.iter().filter(|l| l.starts_with('<')).count();
            assert_eq!(stamps, runs + usize::from(compare));
            out.retain(|l| !l.starts_with('<'));
            assert_eq!(out, lists);
        }
    }

    /// Review, on the card: the ring goes round several times while work is in
    /// the air; no stamp is read before the card wrote it, none is given twice.
    #[test]
    fn the_ring_goes_round() {
        let Some(host) = host() else {
            return;
        };
        let began = std::time::Instant::now();
        let Some(rig) = rig(host) else {
            return;
        };
        println!("the ring's lists: {:.1} ms", began.elapsed().as_secs_f64() * 1e3);
        let (mut sent, mut missed) = (0u32, 0);
        let mut last = 0;
        while sent < 3 * RING {
            let mut submitted = host.submitted.lock().unwrap_or_else(|e| e.into_inner());
            let Some(mut sub) = ({
                let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
                let ring = ring.get_or_insert_with(Ring::default);
                // SAFETY: a plain query.
                ring.read(unsafe { host.fence.GetCompletedValue() }, rig);
                let flying: std::collections::HashSet<u32> = ring.flying.iter().flat_map(|f| f.1.iter().map(|s| s.1)).collect();
                assert_eq!(flying.len(), ring.taken as usize, "reserved slots must match unique in-flight slots");
                (ring.taken + 304 <= RING).then(|| Submission { rig, stamps: Vec::new() })
            }) else {
                missed += 1;
                drop(submitted);
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            };
            let mut lists = vec![Some(sub.stamp(Part::Begin))];
            lists.extend((0..299).map(|_| Some(sub.stamp(Part::List(1, 0)))));
            sent += 300;
            *submitted += 1;
            // SAFETY: closed lists; the fence is the host's, under its lock.
            unsafe {
                host.queue.ExecuteCommandLists(&lists);
                host.queue.Signal(&host.fence, *submitted).unwrap();
            }
            let (value, stamps) = (*submitted, sub.stamps.clone());
            sub.sent(value);
            if sent.is_multiple_of(1500) {
                // SAFETY: the host's fence and event, under its lock.
                unsafe {
                    host.fence.SetEventOnCompletion(value, host.event).unwrap();
                    WaitForSingleObject(host.event, INFINITE);
                }
                for &(_, at) in &stamps {
                    // SAFETY: inside the mapping; the card has written it.
                    let now = unsafe { std::ptr::read_volatile((rig.back as *const u64).add(at as usize)) };
                    assert!(now >= last && now != 0, "{now} after {last}");
                    last = now;
                }
            }
        }
        println!("{sent} stamps, {missed} times no room");
    }

    /// On the card: what was sent is read back, in order, and the ring gives its stamps again.
    #[test]
    fn the_cards_time_is_read_back() {
        let Some(host) = host() else {
            return;
        };
        let Some(rig) = rig(host) else {
            return;
        };
        for _ in 0..3 {
            let (mut submitted, (sub, lists)) = prepare_submission(&host.submitted, || {
                let mut sub = Submission { rig, stamps: Vec::new() };
                let lists = [Part::Begin, Part::Up, Part::List(1, 0)].map(|p| Some(sub.stamp(p)));
                (sub, lists)
            });
            *submitted += 1;
            // SAFETY: closed lists; the fence and event are the host's, under its lock.
            unsafe {
                host.queue.ExecuteCommandLists(&lists);
                host.queue.Signal(&host.fence, *submitted).unwrap();
                host.fence.SetEventOnCompletion(*submitted, host.event).unwrap();
                WaitForSingleObject(host.event, INFINITE);
            }
            sub.sent(*submitted);
            let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
            let ring = ring.as_mut().unwrap();
            let before = ring.sums.indirect.0;
            // SAFETY: a plain query.
            ring.read(unsafe { host.fence.GetCompletedValue() }, rig);
            assert!(ring.flying.is_empty() && ring.taken == 0);
            assert!(ring.last > 0 && ring.sums.indirect.0 > before);
        }
    }

    /// What a shader's reads cost the card from its own memory and from the
    /// PC's, over the bus: 16-byte loads of 128 MB, at places spread over a
    /// 256 MB buffer (a window's vertices are read so), and how many
    /// bytes a second that is.
    #[test]
    #[ignore = "a measurement"]
    fn reads_over_the_bus() {
        const READ: &str = r#"
#define RS "RootConstants(num32BitConstants=1, b0), SRV(t0), UAV(u0)"
cbuffer Part : register(b0) { uint step; };
ByteAddressBuffer from : register(t0);
RWByteAddressBuffer sum : register(u0);
[RootSignature(RS)]
[numthreads(64, 1, 1)]
void main(uint3 group : SV_GroupID, uint lane : SV_GroupIndex) {
    // A group reads 32 KiB, 4 lines of 128 bytes a lane, each lane its own.
    uint4 x = 0;
    uint at = (group.x * step) & (0x10000000u - 1u);
    for (uint i = 0; i < 32; i++) x += from.Load4((at + lane * 512u + i * 16u) & (0x10000000u - 1u));
    if (all(x == 0x12345678u)) sum.Store(0, x.x);
}
"#;
        let Some(host) = host() else {
            return;
        };
        let code = compile(READ, windows::core::s!("main"), windows::core::s!("cs_5_1")).unwrap();
        // SAFETY: plain objects of our own.
        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
            let pso: ID3D12PipelineState = host
                .device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                    ..Default::default()
                })
                .unwrap();
            let sum = host.uav_buffer(65536).unwrap();
            let card = host.uav_buffer(256 << 20).unwrap();
            let (pc, ..) = host.shared_buffer(256 << 20).unwrap();
            let rig = rig(host).unwrap();
            for (what, buffer) in [("the card's", &card), ("the PC's", &pc)] {
                for _ in 0..4 {
                    let list = host.new_list().unwrap();
                    list.list.SetComputeRootSignature(&root);
                    list.list.SetPipelineState(&pso);
                    // (32 KiB a group, each its own place: 4096 groups of it are 128 MB.)
                    list.list.SetComputeRoot32BitConstants(0, 1, (&STEP as *const u32).cast(), 0);
                    list.list.SetComputeRootShaderResourceView(1, buffer.GetGPUVirtualAddress());
                    list.list.SetComputeRootUnorderedAccessView(2, sum.GetGPUVirtualAddress());
                    list.list.Dispatch(4096, 1, 1);
                    list.close();
                    let (mut submitted, (sub, lists)) = prepare_submission(&host.submitted, || {
                        let mut sub = Submission { rig, stamps: Vec::new() };
                        let begin = Some(sub.stamp(Part::Begin));
                        let lists = [begin, list.list.cast().ok(), Some(sub.stamp(Part::List(1, 0)))];
                        (sub, lists)
                    });
                    *submitted += 1;
                    host.queue.ExecuteCommandLists(&lists);
                    host.queue.Signal(&host.fence, *submitted).unwrap();
                    host.fence.SetEventOnCompletion(*submitted, host.event).unwrap();
                    WaitForSingleObject(host.event, INFINITE);
                    let at = |i: usize| std::ptr::read_volatile((rig.back as *const u64).add(sub.stamps[i].1 as usize));
                    let ms = (at(1) - at(0)) as f64 * 1e3 / rig.frequency as f64;
                    println!("128 MB out of {what} memory: {ms:.2} ms, {:.1} GB/s", 0.134_217_728 / (ms / 1e3));
                    sub.sent(*submitted);
                    let mut ring = RING_OF.lock().unwrap_or_else(|e| e.into_inner());
                    ring.as_mut().unwrap().read(host.fence.GetCompletedValue(), rig);
                }
            }
        }
    }
    static STEP: u32 = 0x8000;
}
