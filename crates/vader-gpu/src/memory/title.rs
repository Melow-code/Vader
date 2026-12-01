//! Reading title memory and asking the kernel which pages were written.
//! One of the crate's `unsafe` modules.
//!
//! # Why this is sound
//!
//! Title memory is the title's: it may unmap or remap a range while we
//! read it (its streaming moves pages on its own threads). So on Windows
//! bytes are read through the kernel (`ReadProcessMemory` on our own
//! process), which fails instead of faulting when a page is gone; a failed
//! read is an `Err` the caller reports. Nothing here keeps a pointer into
//! title memory: every read copies into a buffer we own.
//!
//! Off Windows (the tests) a "title address" is the address of a buffer
//! the test owns and keeps alive across the call, and is read directly.
#![allow(unsafe_code)]

use super::Span;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("title memory {span:?} could not be read (unmapped while it was named by a command?)")]
pub struct Unreadable {
    pub span: Span,
}

/// Makes views of the range real memory, where the runtime keeps them in
/// its books alone; whether it made any.
pub type MakeReal = fn(usize, usize) -> bool;
static MAKE_REAL: std::sync::OnceLock<MakeReal> = std::sync::OnceLock::new();

/// The runtime can keep the title's views of physical pages in its books
/// until the title's CPU touches them (`victory-hle`'s soft views). The
/// kernel does not know such a view: a read of it fails, and this is asked
/// before the read is made again. Named by the runtime before the device
/// exists.
pub fn use_make_real(make_real: MakeReal) {
    let _ = MAKE_REAL.set(make_real);
}

/// Copies `span` of title memory into `into` (whose length is the span's).
pub fn read(span: Span, into: &mut [u8]) -> Result<(), Unreadable> {
    if span.len as usize != into.len() || span.start == 0 {
        return Err(Unreadable { span });
    }
    if into.is_empty() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let mut whole = || {
            let mut done = 0usize;
            // SAFETY: the destination is our own buffer of `into.len()`
            // bytes; the kernel checks the source and fails if it is not
            // readable.
            let ok = unsafe {
                ReadProcessMemory(
                    GetCurrentProcess(),
                    span.start as *const _,
                    into.as_mut_ptr().cast(),
                    into.len(),
                    &mut done,
                )
            };
            ok != 0 && done == into.len()
        };
        let made_real = || MAKE_REAL.get().is_some_and(|make| make(span.start as usize, span.len as usize));
        if whole() || (made_real() && whole()) {
            return Ok(());
        }
        Err(Unreadable { span })
    }
    #[cfg(not(windows))]
    {
        // SAFETY: off Windows only tests call this, with the address of a
        // live buffer of at least `span.len` bytes (module notes).
        let source = unsafe { std::slice::from_raw_parts(span.start as *const u8, into.len()) };
        into.copy_from_slice(source);
        Ok(())
    }
}

/// The readable bytes of `span`, up to the first page that is not: for
/// memory whose end the title does not say (a root view has an address and
/// no size).
pub fn read_prefix(span: Span) -> Vec<u8> {
    if let Ok(all) = read_vec(span) {
        return all;
    }
    let page = super::release::PAGE;
    let mut out = Vec::new();
    let mut at = span.start;
    while at < span.end() {
        let end = ((at / page + 1) * page).min(span.end());
        match read_vec(Span::new(at, end - at)) {
            Ok(bytes) => out.extend(bytes),
            Err(_) => break,
        }
        at = end;
    }
    out
}

/// `span` of title memory as a new buffer.
pub fn read_vec(span: Span) -> Result<Vec<u8>, Unreadable> {
    let len = usize::try_from(span.len).map_err(|_| Unreadable { span })?;
    let mut bytes = vec![0; len];
    read(span, &mut bytes)?;
    Ok(bytes)
}

/// Writes a value the title waits for into its memory (a bottom-of-pipe
/// write, a query result). `false` if the address is null.
pub fn write(address: u64, bytes: &[u8]) -> bool {
    if address == 0 {
        return false;
    }
    // SAFETY: the title named this address in a command as the place to
    // write `bytes.len()` bytes, and keeps it mapped until the command has
    // run: that is the command's contract on the console.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len()) };
    true
}

/// Copies bytes between two places of title memory as a list asked,
/// through a buffer of ours and the kernel: either end may be a view that
/// is not real yet or is gone.
pub fn copy_checked(to: Span, from: Span) -> Result<(), Unreadable> {
    let bytes = read_vec(from)?;
    if to.start == 0 || to.len != from.len {
        return Err(Unreadable { span: to });
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::WriteProcessMemory;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let whole = || {
            let mut done = 0usize;
            // SAFETY: the source is our own buffer; the kernel checks the
            // destination and fails if it is not writable. It is title
            // memory the title named in a copy command.
            let ok = unsafe {
                WriteProcessMemory(GetCurrentProcess(), to.start as *const _, bytes.as_ptr().cast(), bytes.len(), &mut done)
            };
            ok != 0 && done == bytes.len()
        };
        let made_real = || MAKE_REAL.get().is_some_and(|make| make(to.start as usize, to.len as usize));
        if whole() || (made_real() && whole()) { Ok(()) } else { Err(Unreadable { span: to }) }
    }
    #[cfg(not(windows))]
    {
        write(to.start, &bytes);
        Ok(())
    }
}

/// A 64-bit (or, not `wide`, 32-bit) value in title memory that a list
/// waits for, as it is now; `None` if it cannot be read.
pub fn peek(address: u64, wide: bool) -> Option<u64> {
    let mut bytes = [0u8; 8];
    let len = if wide { 8 } else { 4 };
    read(Span::new(address, len), &mut bytes[..len as usize]).ok()?;
    Some(u64::from_le_bytes(bytes))
}

/// The pages of `span` the kernel says were written since it was last
/// asked about them, as page addresses; the kernel forgets them as it
/// answers. `None`: this memory is not write-watched.
pub fn written_pages(span: Span) -> Option<Vec<u64>> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Memory::GetWriteWatch;
        const RESET: u32 = 1;
        let page = super::release::PAGE;
        let first = span.start / page * page;
        let len = span.end().div_ceil(page) * page - first;
        let mut found = vec![std::ptr::null_mut::<core::ffi::c_void>(); (len / page) as usize];
        let mut count = found.len();
        let mut granularity = 0u32;
        // SAFETY: `found` has room for `count` addresses; the kernel only
        // reads its own tables for the range and fails if the range is not
        // one write-watched allocation.
        let failed = unsafe {
            GetWriteWatch(RESET, first as *const _, len as usize, found.as_mut_ptr(), &mut count, &mut granularity)
        };
        if failed != 0 {
            return None;
        }
        Some(found[..count].iter().map(|&p| p as u64).collect())
    }
    #[cfg(not(windows))]
    {
        let _ = span;
        None
    }
}

/// Memory of ours that the title addresses: a resource's bytes when the
/// title named no allocator, a descriptor heap's records.
///
/// Sound because the block is allocated with the layout it is freed with,
/// is never moved, and is only handed out as an address: the title writes
/// it through that address while we read it through [`read`], which copies.
pub struct Block {
    at: std::ptr::NonNull<u8>,
    layout: std::alloc::Layout,
}

// SAFETY: a block is plain owned memory, reached only through its address.
unsafe impl Send for Block {}
// SAFETY: as above; nothing is read through `&Block`.
unsafe impl Sync for Block {}

impl Block {
    /// `size` zeroed bytes aligned to `alignment` (a power of two).
    pub fn zeroed(size: u64, alignment: u64) -> Option<Block> {
        let size = usize::try_from(size).ok().filter(|&s| s > 0)?;
        let layout = std::alloc::Layout::from_size_align(size, usize::try_from(alignment).ok()?).ok()?;
        // SAFETY: the layout's size is not zero.
        let at = std::ptr::NonNull::new(unsafe { std::alloc::alloc_zeroed(layout) })?;
        Some(Block { at, layout })
    }

    pub fn span(&self) -> Span {
        Span::new(self.at.as_ptr() as u64, self.layout.size() as u64)
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: allocated in `zeroed` with this layout, freed once.
        unsafe { std::alloc::dealloc(self.at.as_ptr(), self.layout) };
    }
}

/// Copies `len` bytes between two places in title memory that may overlap
/// (the title's copy of descriptor records between heap slots).
pub fn copy(to: u64, from: u64, len: u64) -> bool {
    if to == 0 || from == 0 {
        return false;
    }
    // SAFETY: both are descriptor slots of heaps the title made, `len`
    // bytes long by the heap type's record size: the call's contract.
    unsafe { std::ptr::copy(from as *const u8, to as *mut u8, len as usize) };
    true
}

/// Zeroes memory an allocator just handed us for a resource.
pub fn zero(span: Span) {
    if span.start != 0 {
        // SAFETY: the title's allocator returned `span.len` bytes at
        // `span.start` for us to use.
        unsafe { std::ptr::write_bytes(span.start as *mut u8, 0, span.len as usize) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_copied_out_and_a_null_or_wrong_sized_read_is_refused() {
        let title = [7u8, 8, 9, 10];
        let span = Span::new(title.as_ptr() as u64, 4);
        assert_eq!(read_vec(span), Ok(vec![7, 8, 9, 10]));
        let mut short = [0u8; 2];
        assert!(read(span, &mut short).is_err());
        assert!(read_vec(Span::new(0, 4)).is_err());
    }

    #[test]
    fn a_copy_goes_through_a_buffer_of_ours_and_may_overlap() {
        let mut title = [1u8, 2, 3, 4, 5, 6];
        let at = title.as_mut_ptr() as u64;
        copy_checked(Span::new(at + 2, 4), Span::new(at, 4)).unwrap();
        assert_eq!(title, [1, 2, 1, 2, 3, 4]);
        assert!(copy_checked(Span::new(0, 4), Span::new(at, 4)).is_err());
        assert!(copy_checked(Span::new(at, 2), Span::new(at, 4)).is_err());
        assert_eq!(read_prefix(Span::new(at, 6)), title);
    }

    #[test]
    fn a_waited_value_is_peeked_at_its_width_and_written_back() {
        let mut value = 0x1111_2222_3333_4444u64;
        let at = (&raw mut value) as u64;
        assert_eq!(peek(at, true), Some(0x1111_2222_3333_4444));
        assert_eq!(peek(at, false), Some(0x3333_4444));
        assert!(write(at, &9u64.to_le_bytes()));
        assert_eq!(value, 9);
        assert!(!write(0, &[1]));
    }
}

