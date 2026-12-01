use super::*;
use crate::abi::layout::{HeapProperties, ListDesc, ResourceDesc};
use crate::abi::object::slot;

fn queue() -> This {
    let desc = QueueDescX { kind: 2, flags: 0, engine_or_pipe: 1, queue: 0 };
    let mut out = std::ptr::null();
    assert_eq!(create_x(std::ptr::null(), &desc, &iid::QUEUE, &mut out), S_OK);
    out
}

#[test]
fn the_title_reads_the_kind_after_the_header_and_gets_its_description_back() {
    let this = queue();
    assert_eq!(crate::memory::title::peek(this as u64 + 0x10, false), Some(2));
    let mut back = QueueDesc::default();
    let slot_of_desc = if crate::device::newer() { 0xe0 } else { 0xd0 };
    slot::<extern "system" fn(This, *mut QueueDesc)>(this, slot_of_desc)(this, &mut back);
    assert_eq!((back.kind, back.nodes), (2, 1));
    let mut frequency = 0u64;
    assert_eq!(timestamp_frequency(this, &mut frequency), S_OK);
    assert_eq!(frequency, TIMESTAMP_FREQUENCY);
    let (a, b) = (gpu_clock(), gpu_clock());
    assert!(b >= a);
    assert_eq!(release(this), 0);
}

#[test]
fn a_submission_replays_closed_lists_and_a_signal_follows_it() {
    let _one = graph::test_lock();
    graph::test_reset(None);
    let this = queue();
    let desc = ListDesc { kind: 0, ..ListDesc::default() };
    let (mut closed, mut open) = (std::ptr::null(), std::ptr::null());
    for out in [&mut closed, &mut open] {
        let hr = crate::list::create_list_x(std::ptr::null(), &desc, std::ptr::null(), std::ptr::null(), &iid::LISTS[7], out);
        assert_eq!(hr, S_OK);
    }
    slot::<extern "system" fn(This) -> Hresult>(closed, 0x48)(closed);
    let lists = [closed as u64, open as u64, closed as u64];
    execute(this, 3, lists.as_ptr());
    // The closed list twice (the title may submit one again), the open
    // one not at all.
    assert_eq!(graph::counts().recordings, 2);
    assert_eq!(graph::counts().submissions, 1);
    let mut fence = std::ptr::null();
    crate::fence::create(std::ptr::null(), 0, 0, &iid::FENCES[0], &mut fence);
    assert_eq!(signal(this, fence, 31), S_OK);
    assert_eq!(object::cast::<Fence>(fence).unwrap().completed(), 31);
    assert_eq!(wait(this, fence, 31), S_OK);
    assert_eq!(signal(this, closed, 1), E_INVALIDARG, "not a fence");
    for list in [closed, open] {
        object::release::<List>(list);
    }
    object::release::<Fence>(fence);
    release(this);
    graph::test_reset(None);
}

#[test]
fn a_present_shows_the_first_planes_resource_or_is_refused() {
    let _one = graph::test_lock();
    graph::test_reset(None);
    let this = queue();
    let heap = HeapProperties { kind: 1, ..HeapProperties::default() };
    let desc = ResourceDesc {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        flags: 1,
        ..ResourceDesc::default()
    };
    let mut plane_resource = std::ptr::null();
    crate::resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &iid::RESOURCE, &mut plane_resource);
    let resources = [plane_resource as u64];
    let plane = Plane { token: 1, count: 1, pad: 0, resources: resources.as_ptr() as u64 };
    let before = frames();
    assert_eq!(present(this, 1, &plane, std::ptr::null()), S_OK);
    assert_eq!(frames(), before + 1);
    assert_eq!(graph::counts().presents, 1);
    let empty = Plane::default();
    assert_eq!(present(this, 1, &empty, std::ptr::null()), E_INVALIDARG);
    assert_eq!(present(this, 1, std::ptr::null(), std::ptr::null()), E_INVALIDARG);
    object::release::<Resource>(plane_resource);
    release(this);
    graph::test_reset(None);
}

#[test]
fn the_second_plane_is_72_bytes_behind_the_first_and_shown_over_it() {
    use std::sync::{Arc, Mutex};
    /// What was asked to be shown.
    struct Shown(Arc<Mutex<Vec<(u64, Option<u64>)>>>);
    impl graph::Card for Shown {
        fn run(&mut self, _: crate::fence::Serial, _: Vec<graph::Step>) {}
        fn completed(&mut self) -> crate::fence::Serial {
            crate::fence::Serial(0)
        }
        fn wait(&mut self, _: crate::fence::Serial) {}
        fn present(&mut self, plane: &Ref<Resource>, overlay: Option<&Ref<Resource>>, _: crate::fence::Serial) {
            self.0.lock().unwrap().push((plane.serial(), overlay.map(|o| o.serial())));
        }
    }
    let _one = graph::test_lock();
    let shown = Arc::new(Mutex::new(Vec::new()));
    graph::test_reset(Some(Box::new(Shown(shown.clone()))));
    let desc = crate::abi::layout::ResourceDesc {
        dimension: 3,
        width: 16,
        height: 16,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        flags: 1,
        ..Default::default()
    };
    let heap = crate::abi::layout::HeapProperties { kind: 1, ..Default::default() };
    let texture = || {
        let mut out: This = std::ptr::null();
        let made = crate::resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &iid::RESOURCE, &mut out);
        assert_eq!(made, S_OK);
        out
    };
    let (scene, interface) = (texture(), texture());
    let serials = [scene, interface].map(|t| object::cast::<Resource>(t).unwrap().serial());
    let pointers = [scene as u64, interface as u64];
    // Two planes of nine words each: token, count, where the resource is.
    let mut planes = [0u64; 18];
    planes[1..3].copy_from_slice(&[1, (&raw const pointers[0]) as u64]);
    planes[10..12].copy_from_slice(&[1, (&raw const pointers[1]) as u64]);
    assert_eq!(present(std::ptr::null(), 2, planes.as_ptr().cast(), std::ptr::null()), S_OK);
    assert_eq!(present(std::ptr::null(), 1, planes.as_ptr().cast(), std::ptr::null()), S_OK);
    assert_eq!(*shown.lock().unwrap(), vec![(serials[0], Some(serials[1])), (serials[0], None)]);
    graph::test_reset(None);
    for texture in [scene, interface] {
        object::release::<Resource>(texture);
    }
}
