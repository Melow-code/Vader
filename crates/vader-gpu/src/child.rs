//! Objects the title makes at start-up and uses later: query heaps, command
//! signatures, page pools, and the two creation calls nobody serves.
//!
//! Forced by the title: it makes them all in its first second and stops if
//! one is missing, long before it uses any. So they are made and remembered
//! here, as the old runtime does (`victory-gpu`'s `query.rs`,
//! `signature.rs`, `resource.rs` page pools); what uses them (queries
//! resolved, indirect execution, page moves) is refused by name at its call.

use std::sync::Mutex;

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{AllocationInfo, ResourceDesc};
use crate::abi::object::{self, E_INVALIDARG, E_NOTIMPL, Header, Hresult, Kind, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::census;
use crate::resource::footprint;

/// Occlusion, timestamp or statistics slots, as PC describes them: kind,
/// count, node mask.
#[repr(C)]
pub struct QueryHeap {
    header: Header,
    desc: [u32; 3],
}

impl Kind for QueryHeap {
    const KIND: census::Kind = census::Kind::QueryHeap;
    fn has_table(table: *const Slot) -> bool {
        [QUERY_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::QUERY_HEAP, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

/// Device method `CreateQueryHeap(desc, iid, out)`.
pub extern "system" fn create_query_heap(_: This, desc: *const [u32; 3], wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(census::Kind::Device, 39);
    let Some(desc) = read::value(desc) else {
        return E_INVALIDARG;
    };
    tracing::info!(kind = desc[0], count = desc[1], "the title creates a query heap (its queries are not answered)");
    object::hand_out(Box::new(QueryHeap { header: Header::new(&QUERY_FUNCTIONS), desc }), wanted, out)
}

extern "system" fn query_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<QueryHeap>(this, wanted, out)
}
extern "system" fn query_release(this: This) -> u32 {
    object::release::<QueryHeap>(this)
}

static QUERY_FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::QueryHeap as usize }, 24>();
    f[0] = query_query as Slot;
    f[2] = query_release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    Table(f)
};

/// The record layout of indirect execution: stride, and each argument as a
/// type and up to three fields.
#[repr(C)]
pub struct Signature {
    header: Header,
    stride: u32,
    arguments: Vec<[u32; 4]>,
}

impl Kind for Signature {
    const KIND: census::Kind = census::Kind::CommandSignature;
    fn has_table(table: *const Slot) -> bool {
        [SIGNATURE_FUNCTIONS.0.as_ptr()].contains(&table)
    }
    fn iids() -> &'static [Iid] {
        &[iid::COMMAND_SIGNATURE, iid::PAGEABLE, iid::CHILD, iid::OBJECT]
    }
}

impl Signature {
    pub fn stride(&self) -> u32 {
        self.stride
    }
    pub fn arguments(&self) -> &[[u32; 4]] {
        &self.arguments
    }
}

/// Device method `CreateCommandSignature(desc, root signature, iid, out)`.
/// PC's description: stride, argument count, arguments, node mask.
pub extern "system" fn create_signature(
    _: This,
    desc: *const [u64; 3],
    _root: This,
    wanted: *const Iid,
    out: *mut This,
) -> Hresult {
    census::called(census::Kind::Device, 41);
    let Some([stride_count, at, _]) = read::value(desc) else {
        return E_INVALIDARG;
    };
    let (stride, count) = (stride_count as u32, (stride_count >> 32) as u32);
    if at == 0 && count > 0 {
        return E_INVALIDARG;
    }
    let arguments = read::array(at as *const [u32; 4], count.min(64));
    object::hand_out(Box::new(Signature { header: Header::new(&SIGNATURE_FUNCTIONS), stride, arguments }), wanted, out)
}

extern "system" fn signature_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::query::<Signature>(this, wanted, out)
}
extern "system" fn signature_release(this: This) -> u32 {
    object::release::<Signature>(this)
}

static SIGNATURE_FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ census::Kind::CommandSignature as usize }, 24>();
    f[0] = signature_query as Slot;
    f[2] = signature_release as Slot;
    f[6] = object::set_name as Slot;
    f[7] = crate::device::parent as Slot;
    Table(f)
};

/// Registered page pools (64 KiB pages the title maps into tiled resources
/// by index): first address and page count. A handle is an index plus one.
static PAGE_POOLS: Mutex<Vec<Option<(u64, u32)>>> = Mutex::new(Vec::new());

/// Device method `RegisterPagePoolX(address, page count, handle out)`.
pub extern "system" fn register_page_pool(_: This, address: u64, pages: u32, out: *mut u64) -> Hresult {
    census::called(census::Kind::Device, 74);
    if out.is_null() || pages == 0 || !address.is_multiple_of(64 << 10) {
        return E_INVALIDARG;
    }
    tracing::info!(address = format_args!("{address:#x}"), pages, "the title registers a page pool (page moves are not served)");
    let mut pools = PAGE_POOLS.lock().unwrap_or_else(|e| e.into_inner());
    pools.push(Some((address, pages)));
    read::put(out, pools.len() as u64);
    S_OK
}

/// Device method `UnregisterPagePoolX(handle)`.
pub extern "system" fn unregister_page_pool(_: This, handle: u64) -> Hresult {
    census::called(census::Kind::Device, 75);
    let mut pools = PAGE_POOLS.lock().unwrap_or_else(|e| e.into_inner());
    let pool = usize::try_from(handle.wrapping_sub(1)).ok().and_then(|i| pools.get_mut(i));
    match pool {
        Some(pool @ Some(_)) => {
            *pool = None;
            S_OK
        }
        _ => E_INVALIDARG,
    }
}

/// Device methods 0x1c8 and 0x218: pipelines out of the console's own
/// pipeline library (25,450 graphics and 2,689 compute ones at start-up,
/// `t011-a.log` 20:51:08). Nobody serves them; the title makes what it
/// needs another way, if it is given a null pipeline.
pub extern "system" fn create_from_library<const SLOT: usize>(
    _: This,
    desc: usize,
    wanted: usize,
    out: *mut u64,
) -> Hresult {
    census::unsupported(census::Kind::Device, SLOT, [desc, wanted, out as usize], "the console's pipeline library; the title goes on without");
    read::put(out, 0u64);
    E_NOTIMPL
}

/// `D3D12_RESOURCE_DESC1`: the plain description, then a sampler feedback
/// region (three words and a pad: 72 bytes).
type Desc1 = [u64; 9];
const _: () = assert!(size_of::<Desc1>() == size_of::<ResourceDesc>() + 16);

/// Device method `GetResourceAllocationInfo2`, as
/// [`crate::resource::allocation_info`] for the newer descriptions, also
/// telling where each resource goes: offset, alignment, size.
pub extern "system" fn allocation_info2(
    out: *mut AllocationInfo,
    _: This,
    _visible: u32,
    count: u32,
    descs: *const Desc1,
    each: *mut [u64; 3],
) -> *mut AllocationInfo {
    census::called(census::Kind::Device, 108);
    let mut total = AllocationInfo { size: 0, alignment: 64 << 10 };
    for i in 0..count as usize {
        let Some(desc) = read::value(descs.wrapping_add(i).cast::<ResourceDesc>()) else {
            break;
        };
        match footprint::of(&desc) {
            Ok(info) => {
                let offset = total.size.next_multiple_of(info.alignment);
                read::put_at(each, i, [offset, info.alignment, info.size]);
                total = AllocationInfo { size: offset + info.size, alignment: total.alignment.max(info.alignment) };
            }
            Err(why) => {
                census::unsupported_use(census::Kind::Device, 108, format_args!("{desc:?}: {why}"));
                read::put_at(each, i, [u64::MAX, 0, u64::MAX]);
                total = AllocationInfo { size: u64::MAX, alignment: 0 };
                break;
            }
        }
    }
    read::put(out, total);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_heaps_and_signatures_are_made_and_remembered() {
        let mut out = std::ptr::null();
        assert_eq!(create_query_heap(std::ptr::null(), &[1, 64, 0], &iid::QUERY_HEAP, &mut out), S_OK);
        assert_eq!(object::cast::<QueryHeap>(out).unwrap().desc, [1, 64, 0]);
        assert_eq!(object::release::<QueryHeap>(out), 0);
        let arguments = [[2u32, 0, 0, 0], [6, 0, 0, 0]];
        let desc = [12 | 2 << 32, arguments.as_ptr() as u64, 0];
        assert_eq!(create_signature(std::ptr::null(), &desc, std::ptr::null(), &iid::COMMAND_SIGNATURE, &mut out), S_OK);
        let signature = object::cast::<Signature>(out).unwrap();
        assert_eq!((signature.stride(), signature.arguments()), (12, &arguments[..]));
        assert_eq!(object::release::<Signature>(out), 0);
        let empty = [12 | 2 << 32, 0, 0];
        assert_eq!(
            create_signature(std::ptr::null(), &empty, std::ptr::null(), &iid::COMMAND_SIGNATURE, &mut out),
            E_INVALIDARG
        );
    }

    #[test]
    fn page_pools_have_handles_that_end() {
        let mut handle = 0;
        assert_eq!(register_page_pool(std::ptr::null(), 0xe_2261_0000, 10, &mut handle), S_OK);
        assert!(handle > 0);
        assert_eq!(unregister_page_pool(std::ptr::null(), handle), S_OK);
        assert_eq!(unregister_page_pool(std::ptr::null(), handle), E_INVALIDARG);
        assert_eq!(register_page_pool(std::ptr::null(), 1, 10, &mut handle), E_INVALIDARG);
    }

    #[test]
    fn a_library_pipeline_is_refused_with_a_null_pointer() {
        let mut out = 7u64;
        assert_eq!(create_from_library::<57>(std::ptr::null(), 0, 0, &mut out), E_NOTIMPL);
        assert_eq!(out, 0);
    }

    #[test]
    fn newer_descriptions_are_placed_one_behind_the_other() {
        let buffer = |width: u64| -> Desc1 {
            // Dimension 1 (buffer), width, one row, one element.
            [1, 0, width, 1 | 1 << 32 | 1 << 48, 0, 0, 0, 0, 0]
        };
        let descs = [buffer(100), buffer(70_000)];
        let (mut total, mut each) = (AllocationInfo::default(), [[0u64; 3]; 2]);
        allocation_info2(&mut total, std::ptr::null(), 0, 2, descs.as_ptr(), each.as_mut_ptr());
        assert_eq!(total, AllocationInfo { size: 3 * (64 << 10), alignment: 64 << 10 });
        assert_eq!(each, [[0, 64 << 10, 64 << 10], [64 << 10, 64 << 10, 128 << 10]]);
    }
}
