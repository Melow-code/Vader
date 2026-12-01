use super::*;
use crate::abi::layout::{HeapProperties, ResourceDesc};
use crate::abi::object::{S_OK, slot};

fn heap(kind: u32, count: u32, flags: u32) -> This {
    let desc = DescriptorHeapDesc { kind, count, flags, nodes: 0 };
    // The plain description, followed by zeroes: no memory of the title's.
    let padded = [desc, DescriptorHeapDesc::default()];
    let mut out = std::ptr::null();
    assert_eq!(create_heap(std::ptr::null(), padded.as_ptr(), &iid::DESCRIPTOR_HEAP, &mut out), S_OK);
    out
}

fn texture(flags: u32) -> This {
    let heap = HeapProperties { kind: 1, ..HeapProperties::default() };
    let desc = ResourceDesc {
        dimension: 3,
        width: 64,
        height: 64,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: 28,
        sample_count: 1,
        flags,
        ..ResourceDesc::default()
    };
    let mut out = std::ptr::null();
    let hr = resource::create_committed(std::ptr::null(), &heap, 0, &desc, 0, std::ptr::null(), &iid::RESOURCE, &mut out);
    assert_eq!(hr, S_OK);
    out
}

#[test]
fn views_are_written_copied_as_bytes_and_decoded_at_release() {
    let this = heap(VIEWS, 64, 1);
    let views = object::cast::<Heap>(this).unwrap();
    let start = slot::<extern "system" fn(This) -> u64>(this, 0x48)(this);
    assert_eq!(start, slot::<extern "system" fn(This) -> u64>(this, 0x50)(this), "one memory: one start");
    // The first release of a heap names every slot.
    assert_eq!(views.release(), vec![0..64]);
    assert!(views.release().is_empty());
    let shown = texture(0);
    let serial = object::cast::<Resource>(shown).unwrap().serial();
    create_srv(std::ptr::null(), shown, std::ptr::null(), start + 3 * 32);
    create_cbv(std::ptr::null(), &[0x1000, 0xd, 256, 0], start + 10 * 32);
    // The title copies slot 3 to slots 20 and 21 itself, through the device.
    copy_simple(std::ptr::null(), 1, start + 20 * 32, start + 3 * 32, VIEWS);
    let (to, from, sizes) = ([start + 21 * 32], [start + 3 * 32], [1u32]);
    copy(std::ptr::null(), 1, to.as_ptr(), sizes.as_ptr(), 1, from.as_ptr(), sizes.as_ptr(), VIEWS);
    assert_eq!(views.release(), vec![3..4, 10..11, 20..22]);
    let expected = View::Shader { resource: serial, desc: None };
    assert_eq!(views.view_at(3), Some(expected));
    assert_eq!(views.view_at(21), Some(expected));
    assert_eq!(views.view_at(10), Some(View::Constants { address: 0xd_0000_1000, size: 256 }));
    assert_eq!(views.view_at(4), None, "an empty slot");
    assert_eq!(views.index_of(start + 21 * 32 + 5), Some(21));
    assert_eq!(views.index_of(start + 64 * 32), None);
    // The texture is released: the slots that named it show nothing.
    assert_eq!(object::release::<Resource>(shown), 0);
    assert_eq!(views.view_at(3), None);
    assert_eq!(views.view_at(10), Some(View::Constants { address: 0xd_0000_1000, size: 256 }));
    assert_eq!(object::release::<Heap>(this), 0);
}

#[test]
fn a_target_view_is_read_at_the_handle_with_its_resource_held() {
    let this = heap(2, 4, 0);
    let start = object::cast::<Heap>(this).unwrap().start();
    assert_eq!(increment_size(std::ptr::null(), 2), 128);
    let target = texture(1);
    create_rtv(std::ptr::null(), target, &[29, 4, 0, 0, 0, 0], start + 128);
    let view = target_at(start + 128).unwrap();
    assert_eq!((view.format, view.mip, view.slice), (29, 0, 0));
    assert_eq!(view.resource.this(), target);
    assert!(target_at(start).is_err(), "an empty slot");
    // The title releases the texture; the view a command read keeps it.
    assert_eq!(object::release::<Resource>(target), 1);
    assert!(target_at(start + 128).is_ok());
    drop(view);
    assert_eq!(target_at(start + 128).unwrap_err(), "the handle holds no target view of ours");
    object::release::<Heap>(this);
}

#[test]
fn a_heap_can_lie_in_memory_the_title_brings() {
    #[repr(C)]
    struct Extended(DescriptorHeapDesc, HeapPlacement);
    let mut slots = vec![0u8; 16 * 32];
    let extended = Extended(
        DescriptorHeapDesc { kind: VIEWS, count: 16, flags: 1, nodes: 0 },
        HeapPlacement { address: slots.as_mut_ptr() as u64, size: 16 * 32 },
    );
    let mut out = std::ptr::null();
    assert_eq!(create_heap(std::ptr::null(), &raw const extended.0, &iid::DESCRIPTOR_HEAP, &mut out), S_OK);
    let placed = object::cast::<Heap>(out).unwrap();
    assert_eq!(placed.start(), slots.as_ptr() as u64);
    create_sampler(std::ptr::null(), &[0x15; 13], placed.start());
    assert!(Record::decode(&slots[..32]).is_some(), "the record is in the title's own bytes");
    object::release::<Heap>(out);
}
