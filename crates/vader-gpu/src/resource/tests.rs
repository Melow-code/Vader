use super::*;
use crate::abi::object::slot;

fn buffer(width: u64, flags: u32) -> ResourceDesc {
    ResourceDesc { dimension: footprint::BUFFER, width, height: 1, depth_or_array_size: 1, mip_levels: 1, flags, ..ResourceDesc::default() }
}

fn committed(desc: ResourceDesc) -> This {
    let heap = HeapProperties { kind: 2, ..HeapProperties::default() };
    let mut out = std::ptr::null();
    let hr = create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &iid::RESOURCE, &mut out);
    assert_eq!(hr, S_OK);
    out
}

#[test]
fn the_creation_flags_pick_the_owner_and_the_title_gets_an_address() {
    let filled = committed(buffer(100, 0));
    let target = committed(ResourceDesc {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        flags: 1,
        ..ResourceDesc::default()
    });
    let (f, t) = (object::cast::<Resource>(filled).unwrap(), object::cast::<Resource>(target).unwrap());
    assert_eq!((f.owner(), t.owner()), (Owner::Title, Owner::Card));
    assert_eq!(f.span().len, 64 << 10);
    let address = slot::<extern "system" fn(This) -> u64>(filled, 0x58)(filled);
    assert_eq!(address, f.span().start);
    assert!(address.is_multiple_of(64 << 10));
    let mut mapped = 0u64;
    let map = slot::<extern "system" fn(This, u32, *const u8, *mut u64) -> Hresult>(filled, 0x40);
    assert_eq!(map(filled, 0, std::ptr::null(), &mut mapped), S_OK);
    assert_eq!(mapped, address);
    let mut back = ResourceDesc::default();
    slot::<extern "system" fn(This, *mut ResourceDesc)>(filled, 0x50)(filled, &mut back);
    assert_eq!(back.width, 100);
    for object in [filled, target] {
        assert_eq!(object::release::<Resource>(object), 0);
    }
}

#[test]
fn the_first_release_names_all_bytes_and_a_resource_is_found_only_while_alive() {
    let this = committed(buffer(4096, 0));
    let resource = object::cast::<Resource>(this).unwrap();
    let (span, serial) = (resource.span(), resource.serial());
    assert_eq!(resource.release(), vec![span]);
    // Our own block is not write-watched: named whole again, and counted.
    assert_eq!(resource.release(), vec![span]);
    assert!(crate::memory::with(|shared| shared.tally.unproven) >= span.len);
    let held = find(serial).unwrap();
    assert_eq!(object::release::<Resource>(this), 1);
    assert!(find(serial).is_some());
    drop(held);
    assert!(find(serial).is_none());
}

#[test]
fn two_owners_of_the_same_placed_bytes_are_refused_at_every_use() {
    let desc = HeapDesc { size: 1 << 20, properties: HeapProperties { kind: 1, ..Default::default() }, ..HeapDesc::default() };
    let mut heap = std::ptr::null();
    assert_eq!(create_heap(std::ptr::null(), &desc, &iid::HEAP, &mut heap), S_OK);
    let place = |offset: u64, flags: u32, out: &mut This| {
        create_placed(std::ptr::null(), heap, offset, &buffer(64 << 10, flags), 0, std::ptr::null(), &iid::RESOURCE, out)
    };
    let (mut filled, mut same, mut written, mut outside) = (std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null());
    assert_eq!(place(0, 0, &mut filled), S_OK);
    assert_eq!(place(0, 0, &mut same), S_OK, "two CPU-filled views of the same bytes share them");
    let mut shared = std::ptr::null();
    assert_eq!(place(0, 4, &mut shared), S_OK, "a buffer shaders may write shares its heap with CPU-filled ones");
    assert_eq!(object::cast::<Resource>(shared).unwrap().owner(), Owner::Both);
    assert!(object::cast::<Resource>(shared).unwrap().usable().is_ok());
    // A render target over them exists, and no command may use it.
    let target = ResourceDesc {
        dimension: 3,
        width: 16,
        height: 16,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        flags: 1,
        ..ResourceDesc::default()
    };
    let mut aliased = std::ptr::null();
    let hr = create_placed(std::ptr::null(), heap, 0, &target, 0, std::ptr::null(), &iid::RESOURCE, &mut aliased);
    assert_eq!(hr, S_OK);
    assert!(object::cast::<Resource>(aliased).unwrap().usable().unwrap_err().contains("two owners"));
    assert_eq!(place(1 << 20, 0, &mut outside), E_INVALIDARG, "past the end of the heap");
    assert_eq!(place(64 << 10, 4, &mut written), S_OK);
    for object in [filled, same, written, shared, aliased] {
        object::release::<Resource>(object);
    }
    object::release::<Heap>(heap);
}

#[test]
fn custom_heap_properties_come_back_through_the_hidden_argument() {
    type Custom = extern "system" fn(*mut HeapProperties, This, u32, u32) -> *mut HeapProperties;
    let device = crate::device::device();
    let mut out = HeapProperties::default();
    let back = slot::<Custom>(device, 0xd0)(&mut out, device, 1, 1);
    assert_eq!(back, &raw mut out);
    // The default heap: custom, not CPU-visible, the one pool, this node.
    assert_eq!(out, HeapProperties { kind: 4, cpu_pages: 1, pool: 1, creation_nodes: 1, visible_nodes: 1 });
    slot::<Custom>(device, 0xd0)(&mut out, device, 0, 2);
    assert_eq!((out.cpu_pages, out.pool, out.creation_nodes), (3, 1, 1), "upload: write-back");
    assert!(slot::<Custom>(device, 0xd0)(std::ptr::null_mut(), device, 1, 1).is_null());
}

/// The title's buffer over its 32-bit heap (first Windows run).
#[test]
fn a_shared_buffer_over_read_only_pages_is_made_and_its_writes_there_are_refused() {
    let size = 0xae0_0000u64;
    let heap = HeapDesc { size, properties: HeapProperties { kind: 1, ..Default::default() }, ..HeapDesc::default() };
    let (mut holder, mut out) = (std::ptr::null(), std::ptr::null());
    assert_eq!(create_heap(std::ptr::null(), &heap, &iid::HEAP, &mut holder), S_OK);
    let start = object::cast::<Heap>(holder).unwrap().span.start;
    memory::note_protection(start, size, 0x1);
    memory::note_protection(start, 0x1b0_0000, 0x1004);
    let hr = create_placed(std::ptr::null(), holder, 0, &buffer(size, 4), 0, std::ptr::null(), &iid::RESOURCE, &mut out);
    assert_eq!(hr, S_OK);
    let resource = object::cast::<Resource>(out).unwrap();
    assert_eq!((resource.owner(), resource.usable()), (Owner::Both, Ok(())));
    let refused = memory::card_write_refused(Span::new(start + 0x100, 0x100));
    assert!(refused.unwrap().contains("a card write to"));
    assert_eq!(memory::card_write_refused(Span::new(start + 0x1b0_0000, 0x100)), None);
    object::release::<Resource>(out);
    object::release::<Heap>(holder);
}

#[test]
fn allocation_info_and_footprints_answer_as_the_title_expects() {
    let descs = [buffer(100, 0), buffer(70_000, 0)];
    let mut info = AllocationInfo::default();
    let returned = allocation_info(&mut info, std::ptr::null(), 0, 2, descs.as_ptr());
    assert_eq!(returned, &raw mut info);
    assert_eq!(info, AllocationInfo { size: 3 * (64 << 10), alignment: 64 << 10 });
    let texture = ResourceDesc {
        dimension: 3,
        width: 100,
        height: 50,
        depth_or_array_size: 1,
        mip_levels: 2,
        format: 28,
        sample_count: 1,
        ..ResourceDesc::default()
    };
    let mut layouts = [PlacedFootprint::default(); 2];
    let (mut rows, mut sizes, mut total) = ([0u32; 2], [0u64; 2], 0u64);
    copyable_footprints(std::ptr::null(), &texture, 0, 2, 0, layouts.as_mut_ptr(), rows.as_mut_ptr(), sizes.as_mut_ptr(), &mut total);
    assert_eq!((layouts[0].row_pitch, rows[0], sizes[0]), (512, 50, 400));
    assert_eq!((layouts[1].offset, layouts[1].width, layouts[1].height), (25_600, 50, 25));
    assert_eq!(total, 25_600 + 256 * 25);
}
