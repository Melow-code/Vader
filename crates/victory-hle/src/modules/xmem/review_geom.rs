//! Review of 2eeb6bb1: title memory inside the by-address directory.
use super::*;
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, VirtualFree};

const MEM_TOP_DOWN: u32 = 0x10_0000;

/// The directory's last page stands for "past the end" (`victory-gpu`'s
/// `memory.rs` refuses it), so memory must end below it too.
const CAP: usize = ((1 << 21) - 1) << 16;

fn alloc(size: usize, kind: u32) -> *mut c_void {
    XMemVirtualAlloc(std::ptr::null_mut(), size, kind, 0, 4)
}

/// Reservations of every field, one after another, all lie inside.
#[test]
fn reservations_lie_inside_the_directory() {
    let mut held = Vec::new();
    for field in 0..8u64 {
        for size in [64 << 10, 16 * MIB, 4096 * MIB] {
            let p = XMemVirtualAlloc(std::ptr::null_mut(), size, MEM_RESERVE, field << 12, 4);
            assert!(!p.is_null(), "field {field} size {size:#x}");
            assert!(p as usize >= 1 << 32 && p as usize + size <= 1 << 37, "field {field} {p:p}");
            held.push(p);
        }
    }
    for p in held {
        // SAFETY: a reservation of ours.
        unsafe { VirtualFree(p, 0, MEM_RELEASE) };
    }
}

/// How much the title can reserve at all: its pools (tens of GiB) fit, and
/// what does not is a null, as on the console, not memory outside.
#[test]
fn reserving_until_it_is_full_never_goes_outside() {
    let mut held = Vec::new();
    loop {
        let p = alloc(4096 * MIB, MEM_RESERVE);
        if p.is_null() || held.len() > 40 {
            break;
        }
        assert!(p as usize + 4096 * MIB <= 1 << 37);
        held.push(p);
    }
    eprintln!("{} GiB could be reserved", held.len() * 4);
    let n = held.len();
    for p in held {
        // SAFETY: a reservation of ours.
        unsafe { VirtualFree(p, 0, MEM_RELEASE) };
    }
    assert!((16..=31).contains(&n), "{n}");
}

/// Memory asked for from the top does not land on the directory's last page,
/// which shaders read as nothing.
#[test]
#[ignore = "finding (minor): the last 64 KiB below 128 GiB are the directory's cap page"]
fn memory_from_the_top_stays_below_the_cap_page() {
    let p = alloc(64 << 10, MEM_RESERVE | MEM_COMMIT | MEM_TOP_DOWN);
    assert!(!p.is_null());
    let end = p as usize + (64 << 10);
    // SAFETY: a reservation of ours.
    unsafe { VirtualFree(p, 0, MEM_RELEASE) };
    assert!(end <= CAP, "ends at {end:#x}");
}
