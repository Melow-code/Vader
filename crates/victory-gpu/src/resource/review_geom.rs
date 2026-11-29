//! Review of d0a0a129 + b1b5726c (what is made with its view) and, end to
//! end on the card, of 2736d8c1 (the prelude upload's check at submission).
use super::*;
use crate::object::slot;

pub(super) fn desc(dimension: u32, (w, h, d): (u64, u32, u16), format: u32, mips: u16, samples: u32, flags: u32) -> ResourceDesc {
    ResourceDesc {
        dimension,
        alignment: 0,
        width: w,
        height: h,
        depth_or_array_size: d,
        mip_levels: mips,
        format,
        sample_count: samples,
        sample_quality: 0,
        layout: 0,
        flags,
    }
}

/// [`made_with_view`] is exactly "all levels, layers and samples together
/// take `most` bytes or fewer", for every shape there is (1D, 2D arrays,
/// 3D, full chains, block-compressed), at the byte.
#[test]
fn made_with_view_is_the_whole_chains_bytes() {
    let sum = |d: &ResourceDesc| -> Option<u128> {
        let (bytes, block) = element(d.format)?;
        let three = d.dimension == TEXTURE_3D;
        let layers = u128::from(d.depth_or_array_size.max(1));
        let mut total = 0u128;
        for mip in 0..mip_count(d) {
            let level = |n: u64| (n >> mip).max(1).div_ceil(block) as u128;
            let deep = if three { (layers >> mip).max(1) } else { layers };
            total += level(d.width) * level(u64::from(d.height)) * u128::from(bytes) * deep * u128::from(d.sample_count.max(1));
        }
        Some(total)
    };
    let mut asked = 0;
    for dimension in [2, 3, TEXTURE_3D] {
        for w in [1u64, 3, 64, 255, 256, 1000, 16384] {
            for h in [1u32, 5, 64, 4096] {
                for d in [0u16, 1, 6, 64] {
                    for format in [57, 41, 10, 2, 71, 77, 98, 61] {
                        for mips in [0u16, 1, 2, 9, 15] {
                            for samples in [0, 1, 4] {
                                let t = desc(dimension, (w, h, d), format, mips, samples, 4);
                                let Some(all) = sum(&t) else { continue };
                                let Ok(all) = u64::try_from(all) else { continue };
                                assert!(made_with_view(&t, all), "{t:?}");
                                assert!(!made_with_view(&t, all - 1), "{t:?}");
                                asked += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(asked > 10_000);
    // Nonsense a title may leave in a description neither panics nor passes.
    for mips in [65u16, 200, u16::MAX] {
        assert!(!made_with_view(&desc(3, (256, 256, 1), 57, mips, 1, 4), u64::MAX));
    }
    assert!(!made_with_view(&desc(3, (u64::MAX, u32::MAX, u16::MAX), 2, 1, u32::MAX, 4), 1 << 20));
    assert!(!made_with_view(&desc(3, (64, 64, 1), 0xdead, 1, 1, 4), 1 << 20));
}

pub(super) const CHILD: &str = "VICTORY_REVIEW_CHILD";

/// Runs the ignored test `name` of this module in a process of its own with
/// the game's setting for uploads (a setting is read once a process).
fn child(name: &str, recheck: Option<&str>) -> (bool, String) {
    let mut run = std::process::Command::new(std::env::current_exe().unwrap());
    run.args(["--exact", &format!("resource::review_geom::{name}"), "--ignored", "--nocapture"])
        .env(CHILD, "1")
        .env("VICTORY_PRELUDE_UPLOADS", "1")
        .env_remove("VICTORY_PRELUDE_RECHECK");
    if let Some(v) = recheck {
        run.env("VICTORY_PRELUDE_RECHECK", v);
    }
    let out = run.output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(text.contains("1 passed") || text.contains("1 failed"), "the child ran no test:\n{text}");
    (out.status.success(), text)
}

pub(super) const TITLE: u8 = 0x55;
pub(super) const COPIED: u8 = 0xC3;

#[repr(C)]
pub(super) struct Location {
    pub(super) resource: This,
    pub(super) kind: u32,
    pub(super) footprint: PlacedFootprint,
}

pub(super) struct Rig {
    pub(super) image: This,
    pub(super) source: This,
    pub(super) queue: This,
}

impl Rig {
    /// An 8x8 texture the title fills with [`TITLE`], and a buffer of
    /// [`COPIED`] to copy from.
    pub(super) fn new() -> Rig {
        let null = std::ptr::null();
        let properties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };
        let (mut image, mut source, mut queue) = (null, null, null);
        let make = |d: &ResourceDesc, out: &mut This| {
            assert_eq!(create_committed(null, &properties, 0, d, 0, null.cast(), &RESOURCE_IIDS[0], out), S_OK);
        };
        make(&desc(3, (8, 8, 1), 28, 1, 1, 0), &mut image);
        let mut b = desc(BUFFER, (4096, 1, 1), 0, 1, 1, 0);
        b.layout = 1;
        make(&b, &mut source);
        let (_, at, bytes) = title_texture(image).expect("the texture's title memory");
        let (data, len) = buffer_bytes(source).unwrap();
        // SAFETY: both memories are live and that long.
        unsafe {
            std::ptr::write_bytes(at as *mut u8, TITLE, bytes);
            std::ptr::write_bytes(data, COPIED, len as usize);
        }
        let iid = object::guid(0x0ec870a6, 0x5d7e, 0x4c22, [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed]);
        assert_eq!(crate::queue::create(null, [0u32; 4].as_ptr().cast(), &iid, &mut queue), S_OK);
        Rig { image, source, queue }
    }

    pub(super) fn list(&self) -> This {
        let null = std::ptr::null();
        let allocator_iid = object::guid(0x6102dee4, 0xaf59, 0x4b09, [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24]);
        let list_iid = object::guid(0x5b160d0f, 0xac1b, 0x4185, [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55]);
        let (mut allocator, mut list) = (null, null);
        assert_eq!(crate::list::create_allocator(null, 0, &allocator_iid, &mut allocator), S_OK);
        assert_eq!(crate::list::create_list(null, 0, 0, allocator, null, &list_iid, &mut list), S_OK);
        list
    }

    /// What a draw that samples the texture records.
    fn sample(&self, list: This) {
        let host = crate::list::host_list(list).unwrap();
        crate::texture::upload(host, self.image, host_resource(self.image).unwrap());
    }

    /// The title's own copy of the top left `size` x `size` texels.
    pub(super) fn copy(&self, list: This, size: u32) {
        let rows = PlacedFootprint { offset: 0, format: 28, width: size, height: size, depth: 1, row_pitch: 256 };
        let to = Location { resource: self.image, kind: 0, footprint: PlacedFootprint { offset: 0, ..rows } };
        let from = Location { resource: self.source, kind: 1, footprint: rows };
        type Copy = extern "system" fn(This, *const Location, u32, u32, u32, *const Location, *const u8);
        slot::<Copy>(list, 0x80)(list, &to, 0, 0, 0, &from, std::ptr::null());
    }

    pub(super) fn submit(&self, list: This) {
        slot::<extern "system" fn(This) -> HRESULT>(list, 0x48)(list);
        slot::<extern "system" fn(This, u32, *const This)>(self.queue, 0x50)(self.queue, 1, &list);
    }

    /// The texture's texels on the card, one byte each.
    pub(super) fn read(&self) -> Vec<u8> {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::Interface;
        let host = crate::host::host().unwrap();
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 2048,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut back: Option<ID3D12Resource> = None;
        // SAFETY: plain creation of a readback buffer.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back)
                .unwrap();
        }
        let back = back.unwrap();
        let image = host_resource(self.image).unwrap();
        let list = host.new_list().unwrap();
        let before = host_transition(self.image, 0x800).map(|(_, before)| before);
        let rows = PlacedFootprint { offset: 0, format: 28, width: 8, height: 8, depth: 1, row_pitch: 256 };
        let to = Location { resource: back.as_raw().cast_const().cast(), kind: 1, footprint: rows };
        let from = Location {
            resource: image.as_raw().cast_const().cast(),
            kind: 0,
            footprint: PlacedFootprint { offset: 0, ..rows },
        };
        // SAFETY: an open list, live resources, locations in the host layout.
        unsafe {
            if let Some(before) = before {
                list.list.ResourceBarrier(&[crate::host::transition(
                    image,
                    D3D12_RESOURCE_STATES(before as i32),
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
            }
            list.list.CopyTextureRegion((&raw const to).cast(), 0, 0, 0, (&raw const from).cast(), None);
        }
        list.close();
        host.execute(&[&list]);
        let mut mapped = std::ptr::null_mut();
        // SAFETY: the copy has run; the buffer is 2,048 bytes.
        let bytes = unsafe {
            back.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 2048 }), Some(&mut mapped)).unwrap();
            std::slice::from_raw_parts(mapped.cast::<u8>(), 2048)
        };
        (0..64).map(|i| bytes[(i / 8) * 256 + (i % 8) * 4]).collect()
    }

    /// The copied corner holds the copy, the rest what `rest` says.
    pub(super) fn check(&self, size: usize, rest: u8) {
        let got = self.read();
        for (i, &b) in got.iter().enumerate() {
            let copied = i % 8 < size && i / 8 < size;
            assert_eq!(b, if copied { COPIED } else { rest }, "texel ({}, {}) of {got:x?}", i % 8, i / 8);
        }
    }
}

pub(super) fn here() -> bool {
    std::env::var_os(CHILD).is_some() && crate::host::host().is_some()
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn late_sampler_child() {
    if !here() {
        return;
    }
    // A list that samples is recorded, then one that copies another texture
    // over the whole of it; submitted the other way round.
    let rig = Rig::new();
    let (samples, copies) = (rig.list(), rig.list());
    rig.sample(samples);
    let null = std::ptr::null();
    let properties = HeapProperties { kind: 1, cpu_pages: 0, pool: 0, creation_nodes: 0, visible_nodes: 0 };
    let mut other = null;
    assert_eq!(
        create_committed(null, &properties, 0, &desc(3, (8, 8, 1), 28, 1, 1, 0), 0, null.cast(), &RESOURCE_IIDS[0], &mut other),
        S_OK
    );
    let (_, at, bytes) = title_texture(other).unwrap();
    // SAFETY: the texture's live title memory.
    unsafe { std::ptr::write_bytes(at as *mut u8, COPIED, bytes) };
    slot::<extern "system" fn(This, This, This)>(copies, 0x88)(copies, rig.image, other);
    rig.submit(copies);
    rig.submit(samples);
    rig.check(8, 0);
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn same_list_child() {
    if !here() {
        return;
    }
    // One list samples the texture (its first upload) and then copies over a
    // part of it, in that order.
    let rig = Rig::new();
    let list = rig.list();
    rig.sample(list);
    rig.copy(list, 4);
    rig.submit(list);
    rig.check(4, TITLE);
}

#[test]
#[ignore = "run by its parent, in a process of its own"]
fn in_order_child() {
    if !here() {
        return;
    }
    // Two lists, submitted in the order they were recorded: the one that
    // samples, then the one that copies over a part.
    let rig = Rig::new();
    let (samples, copies) = (rig.list(), rig.list());
    rig.sample(samples);
    rig.copy(copies, 4);
    rig.submit(samples);
    rig.check(0, TITLE);
    rig.submit(copies);
    rig.check(4, TITLE);
}

/// 2736d8c1 does what it says: title memory does not come over a copy that
/// ran first, and without the check it does.
#[test]
fn a_copy_that_ran_is_not_written_over() {
    let (ok, text) = child("late_sampler_child", None);
    assert!(ok, "{text}");
    if crate::host::host().is_some() {
        let (ok, _) = child("late_sampler_child", Some("0"));
        assert!(!ok, "without the check the upload comes over the copy");
    }
}

/// With the game's settings the uploads that belong before the copy are made: a list samples the texture, then copies over a part of it.
#[test]
fn an_upload_before_a_partial_copy_of_its_list_is_made() {
    let (ok, text) = child("same_list_child", Some("0"));
    assert!(ok, "without the check: {text}");
    let (ok, text) = child("same_list_child", None);
    assert!(ok, "{text}");
}

/// The same with the copy in a later list, recorded before the first was
/// submitted.
#[test]
fn an_upload_before_a_later_lists_copy_is_made() {
    let (ok, text) = child("in_order_child", Some("0"));
    assert!(ok, "without the check: {text}");
    let (ok, text) = child("in_order_child", None);
    assert!(ok, "{text}");
}
