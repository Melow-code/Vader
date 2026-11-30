//! Review of work/neo-memory, on the card: what the tests of `draw.rs` and
//! `resource.rs` need of this module, and the marks through the very slots
//! the runtime puts their buffer in. The switches are read once a process:
//! each check runs in a process of its own.
use super::*;
use crate::host::HostList;

pub(crate) const CHILD: &str = "VICTORY_REVIEW_CHILD";

/// Runs the ignored test `name` (its whole path) in a process of its own with
/// `set`; whether it passed, and what it wrote.
pub(crate) fn child(name: &str, set: &[(&str, &str)]) -> (bool, String) {
    let mut run = std::process::Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", name, "--ignored", "--nocapture"]).env(CHILD, "1");
    run.envs(set.iter().copied());
    let out = run.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    for line in text.lines().filter(|l| l.contains("REVIEW")) {
        eprintln!("{line}");
    }
    (out.status.success() && text.contains("1 passed"), text)
}

pub(crate) const SWITCHES: [(&str, &str); 4] = [
    ("VICTORY_BINDLESS_FEEDBACK", "1"),
    ("VICTORY_BINDLESS_EVICT", "1"),
    ("VICTORY_SLOT_EVICT", "1"),
    ("VICTORY_BINDLESS_IDLE_S", "5"),
];

/// Whether this is such a child, with a card.
pub(crate) fn here() -> bool {
    if std::env::var_os(CHILD).is_none() {
        return false;
    }
    let card = crate::host::host().is_some();
    if !card {
        eprintln!("REVIEW-SKIP: no card");
    }
    card
}

pub(crate) fn parked_now() -> usize {
    parked().len()
}

pub(crate) fn copies_landed() -> u64 {
    COPIES[0].load(Relaxed)
}

/// A program that marks slot `b0[0]` of what is at heap slot `b0[1]`.
struct Marker(ID3D12RootSignature, ID3D12PipelineState);
unsafe impl Send for Marker {}
unsafe impl Sync for Marker {}

fn marker(host: &crate::host::Host) -> Option<&'static Marker> {
    static MADE: OnceLock<Option<Marker>> = OnceLock::new();
    MADE.get_or_init(|| {
        let dxc = victory_shader::emit::validator::Validator::default_path()?.with_file_name("dxc.exe");
        if !dxc.exists() {
            eprintln!("REVIEW-SKIP: no dxc.exe, the marks are copied in");
            return None;
        }
        let dir = tempfile::tempdir().ok()?;
        let (hlsl, out) = (dir.path().join("m.hlsl"), dir.path().join("m.dxil"));
        std::fs::write(
            &hlsl,
            "cbuffer C : register(b0) { uint index; uint at; }
            [RootSignature(\"RootFlags(CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED), RootConstants(num32BitConstants=2, b0)\")]
            [numthreads(32, 1, 1)] void main() {
                RWByteAddressBuffer m = ResourceDescriptorHeap[at];
                m.InterlockedOr(index / 32 * 4, 1u << (index % 32));
            }",
        )
        .ok()?;
        let ok = std::process::Command::new(dxc)
            .args(["-nologo", "-T", "cs_6_6", "-E", "main", "-Fo"])
            .arg(&out)
            .arg(&hlsl)
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "dxc");
        let code = std::fs::read(&out).ok()?;
        // SAFETY: plain object creation from a live container.
        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &code).unwrap();
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
                ..Default::default()
            };
            let pso = host.device.CreateComputePipelineState(&desc).unwrap();
            Some(Marker(root, pso))
        }
    })
    .as_ref()
}

/// Records what a shader of the title's does that reads textures through
/// `slots` of `heap`.
pub(crate) fn read_through(list: &HostList, heap: &ID3D12DescriptorHeap, slots: &[u32]) {
    let host = crate::host::host().unwrap();
    let at = victory_shader::emit::feedback_slot().expect("the switch is on");
    if slots.is_empty() {
        return;
    }
    if let Some(Marker(root, pso)) = marker(host) {
        // SAFETY: an open list; live objects.
        unsafe {
            list.list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.list.SetComputeRootSignature(root);
            list.list.SetPipelineState(pso);
            for &slot in slots {
                list.list.SetComputeRoot32BitConstant(0, slot, 0);
                list.list.SetComputeRoot32BitConstant(0, at, 1);
                list.list.Dispatch(1, 1, 1);
            }
        }
        return;
    }
    let buffer = buffer(host).unwrap();
    let mut words = std::collections::BTreeMap::new();
    for slot in slots {
        *words.entry(slot / 32).or_insert(0u32) |= 1 << (slot % 32);
    }
    for (word, bits) in words {
        let (from, data) = host.upload_buffer(256).unwrap();
        // SAFETY: the mapping; an open list, live buffers (leaked: a test).
        unsafe {
            data.cast::<u32>().write(bits);
            list.list.CopyBufferRegion(&buffer, u64::from(word) * 4, &from, 0, 4);
            let common = D3D12_RESOURCE_STATE_COMMON;
            list.list.ResourceBarrier(&[crate::host::transition(&buffer, D3D12_RESOURCE_STATE_COPY_DEST, common)]);
        }
        std::mem::forget(from);
    }
}

pub(crate) fn alive() {
    let host = crate::host::host().unwrap();
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok(), "the device is removed");
    let layer = host.device.cast::<ID3D12InfoQueue>().is_ok();
    eprintln!("REVIEW: D3D12 debug layer active: {layer}");
    if let Some(first) = host.log_messages() {
        panic!("the debug layer: {first}");
    }
}

/// The heap a draw without one gets: as large as shaders index, its marks'
/// buffer in place, made at once.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn fallback_child() {
    if !here() {
        return;
    }
    let host = crate::host::host().unwrap();
    crate::descriptor::host::probe_view_limit();
    let slot = victory_shader::emit::feedback_slot().unwrap();
    let began = std::time::Instant::now();
    let heap = host.fallback_view_heap().expect("a fallback heap").clone();
    let took = began.elapsed();
    // SAFETY: a plain query.
    let d = unsafe { heap.GetDesc() };
    assert_eq!(d.NumDescriptors, slot + 1);
    eprintln!("REVIEW: fallback heap of {} slots in {took:?}", d.NumDescriptors);
    // (0.2 s on a VM; minutes would be a fault, a busy PC is none.)
    assert!(took.as_secs() < 5, "{took:?} in a draw");
    let before = copies_landed();
    // A shader that reads slots through it marks them; the runtime finds them.
    for frame in 0..12 {
        crate::frame::test_advance();
        let list = host.new_list().unwrap();
        read_through(&list, &heap, if frame < 6 { &[3, 31, 32, 77_777] } else { &[] });
        list.close();
        host.execute(&[&list]);
    }
    assert!(copies_landed() > before, "no copy landed");
    let seen = SEEN.get().unwrap();
    let found: Vec<u32> = (0..slot).filter(|&s| seen.since(s, 0)).collect();
    assert_eq!(found, [3, 31, 32, 77_777]);
    alive();
}

#[test]
fn the_fallback_heap_takes_marks_and_is_made_at_once() {
    let (ok, text) = child("feedback::review_mem::fallback_child", &SWITCHES);
    assert!(ok, "{text}");
}

/// With the switch off it is the one slot it was.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn plain_child() {
    if !here() {
        return;
    }
    let host = crate::host::host().unwrap();
    crate::descriptor::host::probe_view_limit();
    assert!(!on() && !evict_on() && victory_shader::emit::feedback_slot().is_none());
    // SAFETY: a plain query.
    assert_eq!(unsafe { host.fallback_view_heap().unwrap().GetDesc() }.NumDescriptors, 1);
    let heap = crate::descriptor::host::HostHeap::new(false, 8).unwrap();
    for _ in 0..8 {
        crate::frame::test_advance();
        let list = host.new_list().unwrap();
        list.close();
        host.execute(&[&list]);
    }
    drop(heap);
    assert!(state().is_none() && SEEN.get().is_none() && copies_landed() == 0, "nothing is made");
    alive();
}

#[test]
fn with_the_switches_off_nothing_is_made() {
    let off: Vec<(&str, &str)> = SWITCHES.iter().map(|&(k, _)| (k, "0")).collect();
    let (ok, text) = child("feedback::review_mem::plain_child", &off);
    assert!(ok, "{text}");
    // Nor by the second switch alone.
    let (ok, text) = child("feedback::review_mem::plain_child", &[SWITCHES[1], SWITCHES[2]]);
    assert!(ok, "{text}");
}

/// Eviction is off where parked slots would not come back, or not for a bake.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn able_child() {
    let want = std::env::var("VICTORY_REVIEW_WANT").unwrap() == "1";
    assert_eq!(evict_on(), want);
}

#[test]
fn eviction_needs_what_brings_slots_back() {
    for (set, want) in [
        (None, "1"),
        (Some(("VICTORY_HEAP_TEXTURES", "0")), "0"),
        (Some(("VICTORY_BAKE_SOURCES", "0")), "0"),
        // (The sources are brought without the pass before a bake too.)
        (Some(("VICTORY_BAKE_TEXTURES_MS", "0")), "1"),
        (Some(("VICTORY_BINDLESS_FEEDBACK", "0")), "0"),
    ] {
        let mut all = SWITCHES.to_vec();
        all.push(("VICTORY_REVIEW_WANT", want));
        all.extend(set);
        let (ok, text) = child("feedback::review_mem::able_child", &all);
        assert!(ok, "{set:?}: {text}");
    }
}

/// Submissions by the title's own queue (sent ahead, not waited for, and
/// waited for): each is followed by its value, the buffers for the copies come
/// free again and nothing is lost over hundreds of frames.
#[test]
#[ignore = "run by its parent, in a process of its own"]
fn queue_child() {
    if !here() {
        return;
    }
    use crate::object::{self, S_OK, This, slot};
    let null = std::ptr::null();
    let iid = object::guid(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);
    let allocator_iid = object::guid(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
    let list_iid = object::guid(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]);
    let mut queue: This = null;
    assert_eq!(crate::queue::create(null, [0u32; 4].as_ptr().cast(), &iid, &mut queue), S_OK);
    let host = crate::host::host().unwrap();
    let heap = crate::descriptor::host::HostHeap::new(false, 64).unwrap();
    let mut last = 0;
    for frame in 0..400u32 {
        crate::frame::test_advance();
        let (mut allocator, mut list) = (null, null);
        assert_eq!(crate::list::create_allocator(null, 0, &allocator_iid, &mut allocator), S_OK);
        assert_eq!(crate::list::create_list(null, 0, 0, allocator, null, &list_iid, &mut list), S_OK);
        let h = crate::list::host_list(list).unwrap();
        read_through(h, &heap.heap, &[frame % 64]);
        slot::<extern "system" fn(This) -> object::HRESULT>(list, 0x48)(list);
        slot::<extern "system" fn(This, u32, *const This)>(queue, 0x50)(queue, 1, &list);
        if frame % 50 == 49 {
            // One that is waited for, among them.
            let own = host.new_list().unwrap();
            own.close();
            host.execute(&[&own]);
            let now = copies_landed();
            assert!(now >= last + 8, "frame {frame}: {} copies landed in 50 frames", now - last);
            last = now;
        }
    }
    let (started, finished) = crate::host::submissions();
    eprintln!("REVIEW: late {}, {} copies in 400 frames, submissions {started}/{finished}", crate::host::late(), copies_landed());
    let seen = SEEN.get().unwrap();
    for s in 0..64 {
        assert!(seen.since(s, 300), "slot {s} was read in the last 64 frames");
    }
    let guard = state();
    let s = guard.as_ref().unwrap();
    assert!(s.backs.iter().all(|b| b.use_ != Use::Recorded) && s.lists.iter().all(|l| l.2 != Use::Recorded));
    assert!(s.lists.len() <= 4, "{} lists", s.lists.len());
    drop(guard);
    alive();
}

#[test]
fn every_submission_lands_its_copies() {
    for late in ["0", "1", "2"] {
        let mut all = SWITCHES.to_vec();
        all.push(("VICTORY_LATE_WAIT", late));
        all.push(("VICTORY_D3D12_DEBUG", "1"));
        let (ok, text) = child("feedback::review_mem::queue_child", &all);
        assert!(ok, "VICTORY_LATE_WAIT={late}: {text}");
    }
}
