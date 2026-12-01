//! The host's own unsafe API, behind safe functions. One of the crate's
//! `unsafe` modules, with [`super::d3d`].
//!
//! # Why this is sound
//!
//! Each function here makes one Windows call with arguments it builds or
//! checks itself: handles the title passed for exactly that use (an event
//! to set), out-structures of our own, and for the root signature
//! serializer the title's own arguments handed on unchanged to the
//! function that defines their meaning (`d3d12.dll`'s, which the console's
//! serializer mirrors). Nothing is kept.
#![allow(unsafe_code, clippy::not_unsafe_ptr_arg_deref)]

use std::sync::OnceLock;

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA};

use crate::abi::iid::Iid;
use crate::abi::object::{E_NOTIMPL, Hresult};

/// Sets an event the title passed to a fence for this.
pub fn set_event(event: usize) {
    // SAFETY: the title gave this handle to `SetEventOnCompletion`.
    unsafe { windows_sys::Win32::System::Threading::SetEvent(event as _) };
}

pub fn performance_counter() -> u64 {
    let mut ticks = 0i64;
    // SAFETY: a valid out pointer.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut ticks) };
    ticks as u64
}

/// The return addresses above the caller of this, innermost first.
pub fn return_addresses() -> Vec<u64> {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut(); 16];
    // SAFETY: room for as many addresses as we ask for; no hash wanted.
    let found = unsafe { RtlCaptureStackBackTrace(1, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    frames[..usize::from(found)].iter().map(|&f| f as u64).collect()
}

/// The lowest and highest user-space addresses.
pub fn user_space() -> (u64, u64) {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    // SAFETY: plain data, filled in by the call.
    let mut info: SYSTEM_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer.
    unsafe { GetSystemInfo(&mut info) };
    (info.lpMinimumApplicationAddress as u64, info.lpMaximumApplicationAddress as u64)
}

/// A function of the system's `d3d12.dll`, by name.
fn d3d12_export(cache: &OnceLock<usize>, name: &std::ffi::CStr) -> Option<usize> {
    let address = *cache.get_or_init(|| {
        // SAFETY: a NUL-terminated name; System32 only.
        let module = unsafe { LoadLibraryExA(c"d3d12.dll".as_ptr().cast(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return 0;
        }
        // SAFETY: a loaded module and a NUL-terminated name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }.map_or(0, |f| f as usize)
    });
    (address != 0).then_some(address)
}

type Serialize = unsafe extern "system" fn(*const [u64; 5], u32, *mut u64, *mut u64) -> Hresult;
type SerializeVersioned = unsafe extern "system" fn(*const [u64; 6], *mut u64, *mut u64) -> Hresult;
type Deserialize = unsafe extern "system" fn(*const u8, usize, *const Iid, *mut u64) -> Hresult;

/// The description with the console's flag bits (24 and up) dropped. The
/// flags are the low half of the description's last word.
fn without_console_flags<const N: usize>(mut desc: [u64; N]) -> [u64; N] {
    desc[N - 1] &= !u64::from(crate::root::CONSOLE_FLAGS);
    desc
}

pub fn serialize_root(desc: *const [u64; 5], version: u32, blob: *mut u64, error: *mut u64) -> Hresult {
    static FUNCTION: OnceLock<usize> = OnceLock::new();
    let (Some(address), Some(desc)) = (d3d12_export(&FUNCTION, c"D3D12SerializeRootSignature"), crate::abi::read::value(desc))
    else {
        return E_NOTIMPL;
    };
    let desc = without_console_flags(desc);
    // SAFETY: the export has this signature and defines what the title's
    // arguments mean; the description is our copy of the title's.
    unsafe { std::mem::transmute::<usize, Serialize>(address)(&desc, version, blob, error) }
}

pub fn serialize_versioned_root(desc: *const [u64; 6], blob: *mut u64, error: *mut u64) -> Hresult {
    static FUNCTION: OnceLock<usize> = OnceLock::new();
    let (Some(address), Some(desc)) =
        (d3d12_export(&FUNCTION, c"D3D12SerializeVersionedRootSignature"), crate::abi::read::value(desc))
    else {
        return E_NOTIMPL;
    };
    let desc = without_console_flags(desc);
    // SAFETY: as [`serialize_root`].
    unsafe { std::mem::transmute::<usize, SerializeVersioned>(address)(&desc, blob, error) }
}

pub fn deserialize_root(blob: *const u8, size: usize, wanted: *const Iid, out: *mut u64) -> Hresult {
    static FUNCTION: OnceLock<usize> = OnceLock::new();
    let Some(address) = d3d12_export(&FUNCTION, c"D3D12CreateRootSignatureDeserializer") else {
        return E_NOTIMPL;
    };
    // SAFETY: the export has this signature; the caller checked the
    // pointers are not null, and the blob is one this export's twin made.
    unsafe { std::mem::transmute::<usize, Deserialize>(address)(blob, size, wanted, out) }
}

/// The visible window of this process with the largest client area: the
/// title's. (`victory-gpu` found that the first visible window is not
/// enough: under a pseudoconsole the process owns a 0x0 window too.)
pub fn title_window() -> Option<(isize, u32, u32)> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible};
    unsafe extern "system" fn visit(window: HWND, found: LPARAM) -> i32 {
        let mut process = 0;
        // SAFETY: a window handle from the enumeration; `found` is the
        // address of the vector below, alive for the whole enumeration.
        unsafe {
            GetWindowThreadProcessId(window, &mut process);
            let mut area: RECT = std::mem::zeroed();
            if process == windows_sys::Win32::System::Threading::GetCurrentProcessId()
                && IsWindowVisible(window) != 0
                && GetClientRect(window, &mut area) != 0
                && area.right > area.left
                && area.bottom > area.top
            {
                let size = ((area.right - area.left) as u32, (area.bottom - area.top) as u32);
                (*(found as *mut Vec<(isize, u32, u32)>)).push((window as isize, size.0, size.1));
            }
        }
        1
    }
    let mut found: Vec<(isize, u32, u32)> = Vec::new();
    // SAFETY: the callback only pushes to `found`, which outlives the call.
    unsafe { EnumWindows(Some(visit), &raw mut found as LPARAM) };
    found.into_iter().max_by_key(|&(_, width, height)| u64::from(width) * u64::from(height))
}
