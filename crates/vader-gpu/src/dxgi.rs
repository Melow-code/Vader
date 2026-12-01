//! The DXGI side of the device: adapter, factory, output.
//!
//! Forced by the title: before it draws it walks from the device to its
//! adapter and output and reads the adapter's memory sizes and the
//! display's modes, to pick its resolution and budgets. It was built for
//! the console, so the answers describe the console: an AMD adapter with
//! the console's memory split, one 3840x2160 mode at 60 Hz. The table
//! slots and the structures are `victory-gpu/src/dxgi.rs`'s findings.
//!
//! The four objects are static, like the device.

use crate::abi::iid::{self, Iid};
use crate::abi::layout::{AdapterDescription, Mode};
use crate::abi::object::{self, E_INVALIDARG, Header, Hresult, MORE_DATA, NOT_FOUND, S_OK, Slot, Table, This};
use crate::abi::read;
use crate::census::{self, Kind};

static DEVICE: Header = Header::new(&DEVICE_FUNCTIONS);
static ADAPTER: Header = Header::new(&ADAPTER_FUNCTIONS);
static FACTORY: Header = Header::new(&FACTORY_FUNCTIONS);
static OUTPUT: Header = Header::new(&OUTPUT_FUNCTIONS);

pub fn device() -> This {
    &DEVICE
}

/// The memory the console gives a title: GPU-optimal and standard bytes.
/// Set by the runtime from the console model it runs as; Series X unless
/// told (`victory-gpu`'s `console` holds the same figures).
static MEMORY: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();

pub fn use_title_memory(gpu_optimal: u64, standard: u64) {
    let _ = MEMORY.set((gpu_optimal, standard));
}

fn answers(wanted: *const Iid, known: &[Iid]) -> bool {
    read::value(wanted).is_some_and(|w| iid::answers(&w, known))
}

fn not_found(out: *mut This) -> Hresult {
    read::put(out.cast::<u64>(), 0);
    NOT_FOUND
}

/// The DXGI device also answers for the D3D12 device.
extern "system" fn device_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    if crate::device::is_device(wanted) && !answers(wanted, &[]) {
        return object::hand_static(Some(crate::device::device()), out);
    }
    object::hand_static(answers(wanted, &iid::DXGI_DEVICES).then_some(this), out)
}
extern "system" fn device_parent(_: This, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(Kind::DxgiDevice, 6);
    object::hand_static(answers(wanted, &iid::ADAPTERS).then_some(&raw const ADAPTER), out)
}
extern "system" fn device_adapter(_: This, out: *mut This) -> Hresult {
    census::called(Kind::DxgiDevice, 7);
    object::hand_static(Some(&ADAPTER), out)
}
extern "system" fn adapter_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::hand_static(answers(wanted, &iid::ADAPTERS).then_some(this), out)
}
extern "system" fn adapter_parent(_: This, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(Kind::Adapter, 6);
    object::hand_static(answers(wanted, &iid::FACTORIES).then_some(&raw const FACTORY), out)
}
extern "system" fn adapter_outputs(_: This, index: u32, out: *mut This) -> Hresult {
    census::called(Kind::Adapter, 7);
    if index != 0 {
        return not_found(out);
    }
    object::hand_static(Some(&OUTPUT), out)
}
extern "system" fn adapter_description(_: This, out: *mut AdapterDescription) -> Hresult {
    census::called(Kind::Adapter, 8);
    const AMD: u32 = 0x1002;
    let mut name = [0; 128];
    for (slot, unit) in name.iter_mut().zip("Vader console GPU".encode_utf16()) {
        *slot = unit;
    }
    let (gpu_optimal, standard) = MEMORY.get().copied().unwrap_or((10 << 30, 7 << 29));
    let description = AdapterDescription {
        name,
        vendor: AMD,
        device: 0,
        subsystem: 0,
        revision: 0,
        dedicated_video_memory: gpu_optimal,
        dedicated_system_memory: 0,
        shared_system_memory: standard,
        luid: [1, 0],
    };
    if read::put(out, description) { S_OK } else { E_INVALIDARG }
}
extern "system" fn factory_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::hand_static(answers(wanted, &iid::FACTORIES).then_some(this), out)
}
extern "system" fn factory_adapters(_: This, index: u32, out: *mut This) -> Hresult {
    census::called(Kind::Factory, 7);
    if index != 0 {
        return not_found(out);
    }
    object::hand_static(Some(&ADAPTER), out)
}
extern "system" fn output_query(this: This, wanted: *const Iid, out: *mut This) -> Hresult {
    object::hand_static(answers(wanted, &[iid::OUTPUT]).then_some(this), out)
}
extern "system" fn output_parent(_: This, wanted: *const Iid, out: *mut This) -> Hresult {
    census::called(Kind::Output, 6);
    object::hand_static(answers(wanted, &iid::ADAPTERS).then_some(&raw const ADAPTER), out)
}

/// The console's one display mode. `VICTORY_DISPLAY_MODE=WxH` reports
/// another size, as a console on a smaller television does; the launcher
/// already sets it for the old runtime, and the title must see the same.
fn display_size() -> (u32, u32) {
    static SIZE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *SIZE.get_or_init(|| parse_size(std::env::var("VICTORY_DISPLAY_MODE").ok().as_deref()))
}

pub fn parse_size(spec: Option<&str>) -> (u32, u32) {
    let asked = spec.and_then(|v| {
        let (w, h) = v.trim().split_once(['x', 'X'])?;
        Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
    });
    match asked {
        Some((w, h)) if (640..=7680).contains(&w) && (360..=4320).contains(&h) => (w, h),
        _ => (3840, 2160),
    }
}

/// The mode list `(format, flags, count, modes)`: one mode at 60 Hz. As
/// DXGI: a null array asks for the count; a short one is told so.
extern "system" fn modes(_: This, _format: u32, _flags: u32, count: *mut u32, out: *mut Mode) -> Hresult {
    census::called(Kind::Output, 21);
    let Some(room) = read::value(count.cast_const()) else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        read::put(count, 1);
        return S_OK;
    }
    if room == 0 {
        return MORE_DATA;
    }
    let (width, height) = display_size();
    read::put(out, Mode { width, height, refresh: [60, 1], format: 0, scanlines: 1, scaling: 0, flags: 0 });
    read::put(count, 1);
    S_OK
}

static DEVICE_FUNCTIONS: Table<32> = {
    let mut f = object::table::<{ Kind::DxgiDevice as usize }, 32>();
    f[0] = device_query as Slot;
    f[2] = object::release_static as Slot;
    f[6] = device_parent as Slot;
    f[7] = device_adapter as Slot;
    Table(f)
};
static ADAPTER_FUNCTIONS: Table<24> = {
    let mut f = object::table::<{ Kind::Adapter as usize }, 24>();
    f[0] = adapter_query as Slot;
    f[2] = object::release_static as Slot;
    f[6] = adapter_parent as Slot;
    f[7] = adapter_outputs as Slot;
    f[8] = adapter_description as Slot;
    Table(f)
};
static FACTORY_FUNCTIONS: Table<32> = {
    let mut f = object::table::<{ Kind::Factory as usize }, 32>();
    f[0] = factory_query as Slot;
    f[2] = object::release_static as Slot;
    f[7] = factory_adapters as Slot;
    f[12] = factory_adapters as Slot;
    Table(f)
};
static OUTPUT_FUNCTIONS: Table<32> = {
    let mut f = object::table::<{ Kind::Output as usize }, 32>();
    f[0] = output_query as Slot;
    f[2] = object::release_static as Slot;
    f[6] = output_parent as Slot;
    f[21] = modes as Slot;
    Table(f)
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::object::slot;

    #[test]
    fn the_title_walks_from_the_device_to_its_one_display_mode() {
        let d3d = crate::device::device();
        type Query = extern "system" fn(This, *const Iid, *mut This) -> Hresult;
        let mut dxgi = std::ptr::null();
        assert_eq!(slot::<Query>(d3d, 0)(d3d, &iid::DXGI_DEVICES[0], &mut dxgi), S_OK);
        assert_eq!(dxgi, device());
        let mut adapter = std::ptr::null();
        assert_eq!(slot::<extern "system" fn(This, *mut This) -> Hresult>(dxgi, 0x38)(dxgi, &mut adapter), S_OK);
        let mut output = std::ptr::null();
        let outputs = slot::<extern "system" fn(This, u32, *mut This) -> Hresult>(adapter, 0x38);
        assert_eq!(outputs(adapter, 1, &mut output), NOT_FOUND);
        assert!(output.is_null());
        assert_eq!(outputs(adapter, 0, &mut output), S_OK);
        let list = slot::<extern "system" fn(This, u32, u32, *mut u32, *mut Mode) -> Hresult>(output, 0xa8);
        let mut count = 0;
        assert_eq!(list(output, 28, 0, &mut count, std::ptr::null_mut()), S_OK);
        assert_eq!(count, 1);
        let mut mode = Mode::default();
        assert_eq!(list(output, 28, 0, &mut count, &mut mode), S_OK);
        assert_eq!((mode.refresh, mode.scanlines), ([60, 1], 1));
        count = 0;
        assert_eq!(list(output, 28, 0, &mut count, &mut mode), MORE_DATA);
        // The DXGI device hands the D3D12 device back.
        let mut back = std::ptr::null();
        assert_eq!(slot::<Query>(dxgi, 0)(dxgi, &iid::DEVICE_NEWER, &mut back), S_OK);
        assert_eq!(back, d3d);
    }

    #[test]
    fn the_adapter_is_the_consoles() {
        let mut description = AdapterDescription {
            name: [1; 128],
            vendor: 0,
            device: 0,
            subsystem: 0,
            revision: 0,
            dedicated_video_memory: 0,
            dedicated_system_memory: 0,
            shared_system_memory: 0,
            luid: [0; 2],
        };
        assert_eq!(adapter_description(&ADAPTER, &mut description), S_OK);
        assert_eq!(description.vendor, 0x1002);
        assert!(description.dedicated_video_memory >= 1 << 30);
        assert_eq!(adapter_description(&ADAPTER, std::ptr::null_mut()), E_INVALIDARG);
    }

    #[test]
    fn the_display_size_variable_is_read_or_the_default_kept() {
        assert_eq!(parse_size(None), (3840, 2160));
        assert_eq!(parse_size(Some("1920x1080")), (1920, 1080));
        assert_eq!(parse_size(Some(" 2560 X 1440 ")), (2560, 1440));
        assert_eq!(parse_size(Some("10x10")), (3840, 2160));
        assert_eq!(parse_size(Some("wide")), (3840, 2160));
    }
}
