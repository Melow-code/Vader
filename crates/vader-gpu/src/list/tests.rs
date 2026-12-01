use super::*;
use crate::abi::object::slot;

fn list_of(table_newer: bool) -> This {
    let table = if table_newer { &NEWER_LIST_FUNCTIONS } else { &LIST_FUNCTIONS };
    let list = Box::new(List {
        header: Header::new(table),
        kind: 0,
        put: [const { AtomicU64::new(0) }; 5],
        reserved: [const { AtomicU32::new(0) }; 64],
        graphics_root_headers: [const { AtomicU32::new(0) }; 128],
        compute_root_headers: [const { AtomicU32::new(0) }; 128],
        pipeline_shadow: [const { AtomicU32::new(0) }; 8],
        newer: [const { AtomicU32::new(0) }; 256],
        recorder: Mutex::new(Recorder::default()),
        closed: Mutex::new(None),
        uploads: Mutex::new(Vec::new()),
    });
    let mut out = std::ptr::null();
    assert_eq!(object::hand_out(list, &iid::LISTS[7], &mut out), S_OK);
    out
}

type Draw = extern "system" fn(This, u32, u32, u32, u32);
type Close = extern "system" fn(This) -> Hresult;
type Reset = extern "system" fn(This, This, This) -> Hresult;

#[test]
fn the_title_sees_zero_limits_so_every_command_is_a_call() {
    let list = list_of(false);
    let limits = crate::memory::title::read_vec(crate::memory::Span::new(list as u64 + 0x18, 40)).unwrap();
    assert_eq!(limits, [0; 40]);
    object::release::<List>(list);
}

#[test]
fn calls_become_commands_and_a_closed_list_is_a_recording() {
    let list = list_of(false);
    slot::<extern "system" fn(This, u32)>(list, 0xa0)(list, 4);
    let constants = [5u32, 6];
    slot::<extern "system" fn(This, u32, u32, *const u32, u32)>(list, 0x140)(list, 3, 2, constants.as_ptr(), 1);
    slot::<extern "system" fn(This, u32, u64)>(list, 0x150)(list, 1, 0xd_0000_0000);
    slot::<Draw>(list, 0x60)(list, 3, 1, 0, 0);
    slot::<extern "system" fn(This, u64, u64, u32, u32)>(list, 0x230)(list, 0x1000, 0, 0, 1);
    let this = object::cast::<List>(list).unwrap();
    assert!(this.recording().is_none(), "an open list has no recording");
    assert_eq!(slot::<Close>(list, 0x48)(list), S_OK);
    assert_eq!(slot::<Close>(list, 0x48)(list), E_INVALIDARG, "closed twice");
    let recording = this.recording().unwrap();
    let commands = recording.commands();
    assert_eq!(commands.len(), 5);
    assert!(matches!(commands[0], Command::Topology(4)));
    assert!(
        matches!(&commands[1], Command::RootConstants { bind: Bind::Graphics, slot: 3, offset: 1, values } if values == &[5, 6])
    );
    assert!(matches!(
        commands[2],
        Command::RootView { bind: Bind::Graphics, slot: 1, kind: RootView::Constants, address: 0xd_0000_0000 }
    ));
    assert!(matches!(commands[3], Command::Draw { vertices: 3, instances: 1, .. }));
    assert!(matches!(commands[4], Command::WriteValue { address: 0x1000, what: Written::GpuTimestamp, wide: true }));
    // Reset: the list records again; the recording taken before stays whole.
    assert_eq!(slot::<Reset>(list, 0x50)(list, std::ptr::null(), std::ptr::null()), S_OK);
    assert!(this.recording().is_none());
    assert_eq!(recording.commands().len(), 5);
    object::release::<List>(list);
}

#[test]
fn the_newer_layout_moves_the_late_slots_by_two() {
    let (old, new) = (list_of(false), list_of(true));
    // A 64-bit wait: 0x240 in the older layout, 0x250 in the newer.
    type Wait = extern "system" fn(This, u64, u32, u64);
    slot::<Wait>(old, 0x240)(old, 0x10, 7, 1);
    slot::<Wait>(new, 0x250)(new, 0x10, 7, 1);
    // Draws are below the shift in both.
    slot::<Draw>(new, 0x60)(new, 3, 1, 0, 0);
    for (list, count) in [(old, 1), (new, 2)] {
        slot::<Close>(list, 0x48)(list);
        let recording = object::cast::<List>(list).unwrap().recording().unwrap();
        assert_eq!(recording.commands().len(), count);
        assert!(matches!(recording.commands()[0], Command::WaitValue { address: 0x10, comparison: 7, reference: 1, wide: true }));
        object::release::<List>(list);
    }
}

#[test]
fn a_call_we_do_not_serve_fails_and_marks_the_recording() {
    let list = list_of(false);
    // Dispatch (0x70).
    let dispatch = slot::<extern "system" fn(This, usize, usize, usize) -> Hresult>(list, 0x70);
    assert_eq!(dispatch(list, 8, 8, 1), E_NOTIMPL);
    assert!(census::unsupported_calls(census::Kind::List, 14) >= 1);
    // Query marks change no picture: counted, not marked.
    slot::<extern "system" fn(This, usize, usize, usize) -> Hresult>(list, 0xe0)(list, 0, 0, 0);
    slot::<Close>(list, 0x48)(list);
    let recording = object::cast::<List>(list).unwrap().recording().unwrap();
    assert_eq!(recording.commands().len(), 1);
    assert!(matches!(recording.commands()[0], Command::Unserved { kind: census::Kind::List, slot: 14 }));
    object::release::<List>(list);
}

#[test]
fn memory_handed_to_the_title_is_aligned_and_lives_until_the_reset() {
    let _one = crate::graph::test_lock();
    crate::graph::test_reset(None);
    let list = list_of(true);
    let allocate = slot::<extern "system" fn(This, u64, u64) -> u64>(list, 0x4a0);
    let at = allocate(list, 40, 0x100);
    assert!(at != 0 && at.is_multiple_of(0x100));
    assert!(crate::memory::title::write(at, &[0xab; 40]));
    assert_eq!(allocate(list, 8, 0x30), 0, "not a power of two");
    let this = object::cast::<List>(list).unwrap();
    assert_eq!(this.uploads.lock().unwrap().len(), 1);
    slot::<Reset>(list, 0x50)(list, std::ptr::null(), std::ptr::null());
    assert!(this.uploads.lock().unwrap().is_empty());
    object::release::<List>(list);
}

#[test]
fn an_allocator_is_an_object_the_title_can_reset_and_release() {
    let mut out = std::ptr::null();
    assert_eq!(create_allocator(std::ptr::null(), 0, &iid::ALLOCATOR, &mut out), S_OK);
    assert_eq!(slot::<extern "system" fn(This) -> Hresult>(out, 0x40)(out), S_OK);
    assert_eq!(slot::<extern "system" fn(This) -> u32>(out, 0x10)(out), 0);
}
