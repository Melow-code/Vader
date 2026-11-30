//! Title memory for tests, at addresses no other test is ever given.
//!
//! What the watch, the views' record and the copies know of memory they know
//! by its address, and the runtime's addresses stay the title's: a view it
//! unmaps leaves a placeholder, which nothing else is put in while the change
//! is under way. Windows gives an address a test lets go to the next test
//! that asks, at once and on another thread: a block of a change that was not
//! over yet (`Guards::changing`) was then told as written to a test whose
//! memory it had become, and one or two tests in three runs of `watch::` failed
//! (block 0x1be0b31, mapped 1 ms after its unmapping, the change still open).
//! So a view goes into a placeholder of its own and leaves it behind, and
//! sections are not closed: their handles are names too.

use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, MEM_PRESERVE_PLACEHOLDER, MEM_REPLACE_PLACEHOLDER, MEM_RESERVE, MEM_RESERVE_PLACEHOLDER,
    MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile3, PAGE_NOACCESS, PAGE_READWRITE, UnmapViewOfFile2, VirtualAlloc2,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// A pagefile section; never closed.
pub(crate) fn section(len: usize) -> HANDLE {
    // SAFETY: a section of our own.
    let section = unsafe { CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (len >> 32) as u32, len as u32, std::ptr::null()) };
    assert!(!section.is_null(), "{}", std::io::Error::last_os_error());
    section
}

/// Bytes `[offset, offset + len)` of `section`, read-write, at an address of
/// the test's own; [`unview`] ends it.
pub(crate) fn view(section: HANDLE, offset: usize, len: usize) -> usize {
    // SAFETY: a fresh placeholder, and the view in its place.
    unsafe {
        let hole = VirtualAlloc2(
            GetCurrentProcess(),
            std::ptr::null(),
            len,
            MEM_RESERVE | MEM_RESERVE_PLACEHOLDER,
            PAGE_NOACCESS,
            std::ptr::null_mut(),
            0,
        );
        assert!(!hole.is_null(), "{}", std::io::Error::last_os_error());
        let view = MapViewOfFile3(
            section,
            GetCurrentProcess(),
            hole,
            offset as u64,
            len,
            MEM_REPLACE_PLACEHOLDER,
            PAGE_READWRITE,
            std::ptr::null_mut(),
            0,
        );
        assert_eq!(view.Value, hole, "{}", std::io::Error::last_os_error());
        hole as usize
    }
}

/// Unmaps a view of [`view`]'s (or any that replaced a placeholder); its
/// address stays reserved, as the runtime leaves it.
pub(crate) fn unview(at: usize) {
    // SAFETY: the caller's view.
    let done = unsafe {
        UnmapViewOfFile2(GetCurrentProcess(), MEMORY_MAPPED_VIEW_ADDRESS { Value: at as *mut _ }, MEM_PRESERVE_PLACEHOLDER)
    };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
}

/// The contents of private memory; its address stays reserved.
pub(crate) fn decommit(at: usize, len: usize) {
    use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};
    // SAFETY: the caller's memory.
    let done = unsafe { VirtualFree(at as *mut _, len, MEM_DECOMMIT) };
    assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
}

/// Whether this process is the one the calling test has to itself: what it
/// looks at (the card's use, the free places in the shared blocks, whether a
/// change of mapping is under way) is the whole process', and other tests
/// would be in it. Else the test is run in such a process, has to pass there,
/// and the caller has nothing left to do. Called as [`alone!`].
pub(crate) fn alone_as(path: &str) -> bool {
    const CHILD: &str = "VICTORY_TEST_ALONE";
    let name = path.split_once("::").map_or(path, |p| p.1);
    if std::env::var(CHILD).is_ok_and(|v| v == name) {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture", "--include-ignored"])
        .env(CHILD, name)
        .output()
        .expect("this test's own process");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("1 passed"), "{name} in a process of its own: {}\n{text}", out.status);
    eprint!("{text}");
    false
}

/// `if !alone!(name_of_the_test) { return; }` ([`alone_as`]).
macro_rules! alone {
    ($test:ident) => {
        crate::testmem::alone_as(concat!(module_path!(), "::", stringify!($test)))
    };
}
pub(crate) use alone;
