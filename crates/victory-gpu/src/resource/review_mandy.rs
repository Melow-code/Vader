//! Review of 7bfc94354 (copies cut to their destination), 57aa0a2e4 (aliased
//! views) and c9da076ad (no room), each end to end on the card; and of the
//! idle sweep's cursor (6b9f6c215).
use super::review_geom::desc;
use super::*;
use crate::object::slot;
use windows::Win32::Graphics::Direct3D12::*;

const PROPERTIES: HeapProperties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };

#[repr(C)]
#[derive(Clone, Copy)]
struct Location {
    resource: This,
    kind: u32,
    footprint: PlacedFootprint,
}

fn subresource(resource: This, sub: u64) -> Location {
    let footprint = PlacedFootprint { offset: sub, format: 0, width: 0, height: 0, depth: 0, row_pitch: 0 };
    Location { resource, kind: 0, footprint }
}

type Copy = extern "system" fn(This, *const Location, u32, u32, u32, *const Location, *const u32);

/// A texture (or buffer) of the title's.
fn made(d: &ResourceDesc, state: u32) -> This {
    let mut image = std::ptr::null();
    let null = std::ptr::null();
    assert_eq!(create_committed(null, &PROPERTIES, 0, d, state, null.cast(), &RESOURCE_IIDS[0], &mut image), S_OK);
    image
}

/// The texels (or blocks) of subresource `sub` of title texture `this` on the
/// card, row by row without the rows' padding.
fn on_the_card(this: This, sub: u32) -> Vec<u8> {
    let host = crate::host::host().unwrap();
    let texture = host_resource(this).unwrap();
    let mut rows = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let (mut count, mut row, mut total) = (0u32, 0u64, 0u64);
    // SAFETY: a live texture; outputs for one subresource.
    unsafe {
        let d = texture.GetDesc();
        host.device.GetCopyableFootprints(&d, sub, 1, 0, Some(&mut rows), Some(&mut count), Some(&mut row), Some(&mut total));
    }
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let wide = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut back: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        host.device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &wide, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
            .unwrap();
    }
    let back = back.unwrap();
    let list = host.new_list().unwrap();
    crate::list::ensure_state(&list, this, D3D12_RESOURCE_STATE_COPY_SOURCE.0 as u32);
    // SAFETY: an open list and live resources.
    unsafe {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&back),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: rows },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: sub },
        };
        list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
    }
    list.close();
    host.execute(&[&list]);
    let mut mapped = std::ptr::null_mut();
    // SAFETY: the copy finished; `total` bytes.
    let all = unsafe {
        back.Map(0, None, Some(&mut mapped)).unwrap();
        std::slice::from_raw_parts(mapped.cast::<u8>(), total as usize)
    };
    (0..count as usize)
        .flat_map(|y| {
            let at = y * rows.Footprint.RowPitch as usize;
            all[at..at + row as usize].to_vec()
        })
        .collect()
}

/// The title's bake in small: a 4x4 scratch of 64-bit texels copied whole,
/// with no box, into each level of a 16x16 BC1 texture. Every level holds the
/// scratch's blocks that fit it, and the list runs.
#[test]
fn a_whole_scratch_fills_every_level_of_a_compressed_texture() {
    let Some(host) = crate::host::host() else { return };
    let null = std::ptr::null();
    const COPY_DEST: u32 = 0x400;
    let bc1 = made(&desc(3, (16, 16, 1), 71, 5, 1, 0), COPY_DEST);
    let scratch = made(&desc(3, (4, 4, 1), 17, 1, 1, 4), COPY_DEST);
    let source = made(&ResourceDesc { layout: 1, ..desc(BUFFER, (1024, 1, 1), 0, 1, 1, 0) }, 0);
    let (data, _) = buffer_bytes(source).unwrap();
    let block = |x: usize, y: usize| 0x1111_2222_0000_0000u64 + (y * 16 + x) as u64 + 1;
    for y in 0..4 {
        for x in 0..4 {
            // SAFETY: inside the buffer's 1024 bytes.
            unsafe { data.add(y * 256 + x * 8).cast::<u64>().write_unaligned(block(x, y)) };
        }
    }
    let id = crate::object::guid;
    let queue_iid = id(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);
    let allocator_iid = id(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
    let list_iid = id(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]);
    let (mut queue, mut allocator, mut list) = (null, null, null);
    let queue_desc = [0u32; 4];
    assert_eq!(crate::queue::create(null, queue_desc.as_ptr().cast(), &queue_iid, &mut queue), S_OK);
    assert_eq!(crate::list::create_allocator(null, 0, &allocator_iid, &mut allocator), S_OK);
    assert_eq!(crate::list::create_list(null, 0, 0, allocator, null, &list_iid, &mut list), S_OK);
    let copy = slot::<Copy>(list, 0x80);
    let rows = PlacedFootprint { offset: 0, format: 17, width: 4, height: 4, depth: 1, row_pitch: 256 };
    let from = Location { resource: source, kind: 1, footprint: rows };
    copy(list, &subresource(scratch, 0), 0, 0, 0, &from, null.cast());
    for level in 0..5 {
        copy(list, &subresource(bc1, level), 0, 0, 0, &subresource(scratch, 0), null.cast());
    }
    slot::<extern "system" fn(This) -> HRESULT>(list, 0x48)(list);
    slot::<extern "system" fn(This, u32, *const This)>(queue, 0x50)(queue, 1, &list);
    for (level, side) in [(0u32, 4usize), (1, 2), (2, 1), (3, 1), (4, 1)] {
        let got = on_the_card(bc1, level);
        let want: Vec<u8> = (0..side).flat_map(|y| (0..side).flat_map(move |x| block(x, y).to_le_bytes())).collect();
        assert_eq!(got, want, "level {level}");
    }
    // SAFETY: a plain query.
    assert!(unsafe { host.device.GetDeviceRemovedReason() }.is_ok());
}

/// One list's copy says nothing of the next list's: the card may have written
/// the source in between, and nothing in the second list shows it. Two
/// sources of one view take turns.
#[test]
fn an_alias_is_copied_anew_in_each_list_and_for_each_source() {
    let Some(host) = crate::host::host() else { return };
    let null = std::ptr::null();
    let target = desc(3, (4, 4, 1), 42, 1, 1, 4);
    let (one, other) = (made(&target, 0), made(&target, 0));
    let mut view = null;
    assert_eq!(
        create_at_address(null, resource(one).data() as u64, &desc(3, (4, 4, 1), 67, 1, 1, 0), 0, null.cast(), &RESOURCE_IIDS[0], &mut view),
        S_OK
    );
    resource(view).host.placed.store(true, std::sync::atomic::Ordering::Relaxed);
    let fill = |this: This, texel: u32| {
        let (upload, data) = host.upload_buffer(1024).unwrap();
        // SAFETY: four rows of four texels in the mapped bytes.
        unsafe {
            for at in (0..4).flat_map(|row| (0..4).map(move |x| row * 256 + x * 4)) {
                data.add(at).cast::<u32>().write_unaligned(texel);
            }
        }
        let list = host.new_list().unwrap();
        crate::list::ensure_state(&list, this, D3D12_RESOURCE_STATE_COPY_DEST.0 as u32);
        let texture = host_resource(this).unwrap();
        // SAFETY: an open list and live resources.
        unsafe {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: texture.GetDesc().Format,
                            Width: 4,
                            Height: 4,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        list.close();
        host.execute(&[&list]);
    };
    let texel = || u32::from_le_bytes(on_the_card(view, 0)[..4].try_into().unwrap());
    let (a, b, c) = (0x8c02_0100u32, 0x8c02_0101, 0x8c02_0102);
    fill(one, a);
    fill(other, b);
    // An upload of the view, then the copy (57aa0a2e4).
    let list = host.new_list().unwrap();
    crate::texture::upload(&list, view, host_resource(view).unwrap());
    assert!(crate::texture::alias(&list, view, one));
    list.close();
    host.execute(&[&list]);
    assert_eq!(texel(), a, "the upload's bytes stayed");
    // The card writes the source; the next list names it for the first time.
    fill(one, c);
    list.reset();
    assert!(crate::texture::alias(&list, view, one));
    list.close();
    host.execute(&[&list]);
    assert_eq!(texel(), c, "a list before had copied it: not copied again");
    // Two sources in one list: the last one named is what is read.
    list.reset();
    assert!(crate::texture::alias(&list, view, one));
    assert!(crate::texture::alias(&list, view, other));
    list.close();
    host.execute(&[&list]);
    assert_eq!(texel(), b, "the second source");
    resource_release(view);
    resource_release(one);
    resource_release(other);
}

/// The cursor as [`let_go_idle`] moves it: every texture is looked at within
/// two rounds, whatever is released meanwhile, and a look is never empty
/// while there are textures.
#[test]
fn the_sweeps_cursor_never_stays_past_the_end() {
    let mut all: std::collections::BTreeSet<usize> = (1..=64).map(|i| i * 16).collect();
    let (part, mut cursor) = (16, 0);
    let mut seed = 7usize;
    for round in 0..400 {
        let looked: Vec<usize> = sweep_batch(&all, cursor, part, true).collect();
        assert!(!looked.is_empty() || all.is_empty(), "round {round}: nothing looked at from {cursor:#x}");
        assert!(looked.len() <= part && looked.windows(2).all(|w| w[0] < w[1]));
        for (n, at) in looked.iter().enumerate() {
            cursor = if n + 1 == part { at + 1 } else { 0 };
        }
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        // Released behind the cursor, or made.
        if seed & 1 == 0 {
            let gone: Vec<usize> = all.range(cursor..).copied().take(seed >> 8 & 15).collect();
            gone.iter().for_each(|at| drop(all.remove(at)));
        } else {
            all.extend((0..16).map(|i| ((seed >> 4 & 63) + i) * 16));
        }
    }
    // The whole-table looks and those of the longest idle are as they were.
    assert_eq!(sweep_batch(&all, 0, usize::MAX, true).count(), all.len());
    assert_eq!(sweep_batch(&all, 0, 0, true).count(), 0);
}

/// One asked for in vain several times waits longer each time, and is made on
/// the first use after that; then it counts anew.
#[test]
fn a_texture_asked_for_in_vain_waits_longer() {
    use std::sync::atomic::Ordering::Relaxed;
    assert_eq!([0, 1, 2, 3, 6, 7, u32::MAX].map(no_room_wait_ms), [1000, 1000, 2000, 4000, 32_000, 32_000, 32_000]);
    if crate::host::host().is_none() {
        return;
    }
    let this = made(&desc(3, (4, 4, 1), 28, 1, 1, 0), 0);
    let r = resource(this);
    *r.host.made.lock().unwrap() = None;
    r.host.no_room.store(crate::host::moment().max(1), Relaxed);
    r.host.no_room_times.store(2, Relaxed);
    std::thread::sleep(std::time::Duration::from_millis(1300));
    assert!(hosted(this, true).is_none(), "asked again after a second although it failed twice");
    assert!(waits_for_room(this));
    std::thread::sleep(std::time::Duration::from_millis(1700));
    assert!(hosted(this, true).is_some());
    assert_eq!((r.host.no_room.load(Relaxed), r.host.no_room_times.load(Relaxed)), (0, 0));
    resource_release(this);
}

/// Those that wait are not asked for within half a second of a failure.
#[test]
fn a_failure_pauses_every_ask_for_room() {
    assert!(!no_room_pause(0, 100));
    assert!(no_room_pause(1_000, 1_000) && no_room_pause(1_000, 1_499));
    assert!(!no_room_pause(1_000, 1_500));
}
