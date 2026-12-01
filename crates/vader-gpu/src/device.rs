//! The device: the object the title creates first, and the table of every
//! call it can make on it.
//!
//! Forced by the title: its code calls device methods by table offset and
//! tests a byte of the object (0x18) before it inlines a call, so the
//! object has the console's layout and a table with a slot for every
//! offset a title might call. The table starts as PC's device interface
//! and goes on with the console's own methods; which slot is what was
//! established by `victory-gpu/src/device.rs`. A slot nothing is written
//! for reports itself through the census.
//!
//! There is one device per process, as on the console.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{FeatureLevels, VirtualMemory};
use crate::abi::object::{self, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, Header, Hresult, S_FALSE, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::{census, child, descriptor, dxgi, fence, frame, list, pipeline, queue, resource, root};

/// The interface version the layouts were checked against (2.4, which
/// the title passes).
pub const CHECKED_VERSION: u32 = 0x0002_0004;
/// Feature level 12_2, what the console hardware supports.
const HIGHEST_FEATURE_LEVEL: u32 = 0xc200;
/// What D3D returns when none of the requested levels is supported.
const UNSUPPORTED: Hresult = 0x887A_0004_u32 as i32;

#[repr(C)]
pub struct Device {
    header: Header,
    /// GPU address of a null constant buffer; none.
    null_constant_buffer: u64,
    /// Byte 0 not zero: calls the title would inline come to the table.
    out_of_line: [u32; 16],
}
const _: () = assert!(size_of::<Device>() == 0x58);

static DEVICE: Device = Device {
    header: Header::new(&FUNCTIONS),
    null_constant_buffer: 0,
    out_of_line: [1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
};

/// The device interface id as data: titles import its address.
pub static IID: Iid = iid::DEVICE;

pub fn device() -> This {
    (&raw const DEVICE).cast()
}

/// Whether `wanted` names the device at any of its levels.
pub fn is_device(wanted: *const Iid) -> bool {
    read::value(wanted).is_some_and(|w| w == iid::UNKNOWN || w == iid::DEVICE || iid::DEVICE_LEVELS.contains(&w))
}

/// Set when the title creates the device as `ID3D12Device11`: its lists
/// and queues then have the newer table layouts.
static NEWER: AtomicBool = AtomicBool::new(false);

pub fn newer() -> bool {
    NEWER.load(Ordering::Relaxed)
}

/// `d3d12_xs!D3D12XboxCreateDevice(adapter, parameters, iid, out)`. The
/// parameters start with the interface version. The host device is made
/// here: a title whose device cannot draw must not be told it has one.
pub extern "system" fn create(_adapter: *const u8, parameters: *const u32, wanted: *const Iid, out: *mut This) -> Hresult {
    let (Some(version), Some(asked)) = (read::value(parameters), read::value(wanted)) else {
        return E_INVALIDARG;
    };
    tracing::info!(version = format_args!("{version:#x}"), "vader-gpu: the title creates its device (VADER_RENDERER=1)");
    if version != CHECKED_VERSION {
        tracing::warn!(version = format_args!("{version:#x}"), "layouts were checked against {CHECKED_VERSION:#x} only");
    }
    if !is_device(wanted) {
        return object::hand_static(None, out).max(E_NOINTERFACE);
    }
    if out.is_null() {
        return S_FALSE;
    }
    NEWER.store(asked == iid::DEVICE_NEWER, Ordering::Relaxed);
    #[cfg(windows)]
    if let Err(why) = crate::host::start() {
        tracing::error!(%why, "vader-gpu: no host device; the title gets none");
        return object::E_FAIL;
    }
    object::hand_static(Some(device()), out)
}

/// `d3d12_xs!D3D12ConfigureVirtualMemoryX`: the inputs size console
/// structures we do not have; the range out is all of user space, since
/// the title's GPU addresses are CPU addresses.
pub extern "system" fn configure_virtual_memory(config: *mut VirtualMemory) -> Hresult {
    let Some(mut memory) = read::value(config.cast_const()) else {
        return E_INVALIDARG;
    };
    #[cfg(windows)]
    let (lowest, highest) = crate::host::raw::user_space();
    #[cfg(not(windows))]
    let (lowest, highest) = (0x1_0000, 0x7fff_fffe_ffff);
    (memory.lowest, memory.highest) = (lowest, highest);
    read::put(config, memory);
    S_OK
}

/// The device, or its DXGI side.
extern "system" fn query_interface(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    let found = if is_device(wanted) {
        Some(this)
    } else if read::value(wanted).is_some_and(|w| iid::DXGI_DEVICES.contains(&w)) {
        Some(dxgi::device())
    } else {
        None
    };
    object::hand_static(found, out)
}

/// Every child's `GetDevice`.
pub extern "system" fn parent(_: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::hand_static(is_device(wanted).then_some(device()), out)
}

extern "system" fn node_count(_: This) -> u32 {
    census::called(census::Kind::Device, 7);
    1
}

/// Feature query 0 as the console's GPU answers it (`victory-gpu`'s
/// `OPTIONS`; the console's layout has one field more than PC's).
const OPTIONS: [u32; 16] = [1, 1, 2, 3, 3, 1, 1, 1, 3, 40, 0, 0, 0, 0, 1, 2];

/// `CheckFeatureSupport(feature, data, size)`: the five queries the old
/// runtime answers, with its answers. They describe the console, not the
/// host: the title was built for that machine.
extern "system" fn check_feature_support(_: This, feature: u32, data: *mut u8, size: u32) -> Hresult {
    census::called(census::Kind::Device, 13);
    let expected = match feature {
        0 => 64,
        1 | 4 => 16,
        2 => size_of::<FeatureLevels>(),
        3 => 12,
        _ => {
            census::unsupported_use(census::Kind::Device, 13, format_args!("feature query {feature} of {size} bytes"));
            return E_NOTIMPL;
        }
    };
    if data.is_null() || size as usize != expected {
        return E_INVALIDARG;
    }
    match feature {
        0 => {
            read::put(data.cast(), OPTIONS);
        }
        1 => {
            let Some([node, ..]) = read::value(data.cast_const().cast::<[u32; 4]>()) else {
                return E_INVALIDARG;
            };
            if node != 0 {
                return E_INVALIDARG;
            }
            // Not tile-based; unified, cache-coherent memory.
            read::put(data.cast(), [0u32, 0, 1, 1]);
        }
        2 => {
            let Some(mut levels) = read::value(data.cast_const().cast::<FeatureLevels>()) else {
                return E_INVALIDARG;
            };
            let requested = read::array(levels.requested as *const u32, levels.count.min(16));
            match requested.into_iter().filter(|&l| l <= HIGHEST_FEATURE_LEVEL).max() {
                Some(level) => levels.highest = level,
                None => return UNSUPPORTED,
            }
            read::put(data.cast(), levels);
        }
        3 => {
            let format = read::value(data.cast_const().cast::<u32>()).unwrap_or(0);
            // Every use of every format, as the console's GPU has them.
            read::put(data.cast(), [format, 0x7fff_ffff, 0xffff]);
        }
        _ => {
            let Some([format, samples, flags, _]) = read::value(data.cast_const().cast::<[u32; 4]>()) else {
                return E_INVALIDARG;
            };
            read::put(data.cast(), [format, samples, flags, u32::from(matches!(samples, 1 | 2 | 4 | 8))]);
        }
    }
    S_OK
}

extern "system" fn removed_reason(_: This) -> Hresult {
    census::called(census::Kind::Device, 37);
    #[cfg(windows)]
    {
        crate::host::removed_reason()
    }
    #[cfg(not(windows))]
    {
        S_OK
    }
}

/// The debug layer's error filter: there is no debug layer to filter.
extern "system" fn ignore() -> Hresult {
    census::called(census::Kind::Device, 69);
    S_OK
}

static FUNCTIONS: Table<160> = {
    let mut f = object::table::<{ census::Kind::Device as usize }, 160>();
    f[0] = query_interface as Slot;
    f[2] = object::release_static as Slot;
    f[6] = object::set_name as Slot;
    f[7] = node_count as Slot;
    f[8] = queue::create as Slot;
    f[9] = list::create_allocator as Slot;
    f[10] = pipeline::create_graphics as Slot;
    f[11] = pipeline::create_compute as Slot;
    f[12] = list::create_list as Slot;
    f[13] = check_feature_support as Slot;
    f[14] = descriptor::create_heap as Slot;
    f[15] = descriptor::increment_size as Slot;
    f[16] = root::create as Slot;
    f[17] = descriptor::create_cbv as Slot;
    f[18] = descriptor::create_srv as Slot;
    f[19] = descriptor::create_uav as Slot;
    f[20] = descriptor::create_rtv as Slot;
    f[21] = descriptor::create_dsv as Slot;
    f[22] = descriptor::create_sampler as Slot;
    f[23] = descriptor::copy as Slot;
    f[24] = descriptor::copy_simple as Slot;
    f[25] = resource::allocation_info as Slot;
    f[26] = resource::custom_heap_properties as Slot;
    f[27] = resource::create_committed as Slot;
    f[28] = resource::create_heap as Slot;
    f[29] = resource::create_placed as Slot;
    f[36] = fence::create as Slot;
    f[37] = removed_reason as Slot;
    f[38] = resource::copyable_footprints as Slot;
    f[39] = child::create_query_heap as Slot;
    f[41] = child::create_signature as Slot;
    f[48] = queue::create_x as Slot;
    f[57] = child::create_from_library::<57> as Slot;
    f[61] = descriptor::create_sampler_x as Slot;
    f[62] = pipeline::create_compute_x as Slot;
    f[67] = child::create_from_library::<67> as Slot;
    f[69] = ignore as Slot;
    f[70] = descriptor::create_placed_view::<70> as Slot;
    f[71] = descriptor::create_placed_view::<71> as Slot;
    f[73] = list::create_list_x as Slot;
    f[74] = child::register_page_pool as Slot;
    f[75] = child::unregister_page_pool as Slot;
    f[76] = resource::create_committed as Slot;
    f[78] = frame::set_interval as Slot;
    f[79] = frame::schedule as Slot;
    f[80] = frame::wait as Slot;
    f[81] = frame::statistics as Slot;
    f[86] = pipeline::create_stream as Slot;
    f[108] = child::allocation_info2 as Slot;
    f[127] = resource::create_committed3 as Slot;
    f[133] = resource::create_at_address as Slot;
    Table(f)
};

#[cfg(test)]
mod tests;
