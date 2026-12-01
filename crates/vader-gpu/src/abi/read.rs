//! Taking values out of pointers the title passed, and writing its
//! out-parameters. One of the crate's `unsafe` modules.
//!
//! # Why this is sound
//!
//! Every pointer read here is an argument of a call the title made on a
//! documented interface. The interface's contract, which the title's
//! compiled code follows on the console, is that such a pointer is either
//! null or valid for its documented type until the call returns. We read
//! only inside the call, only [`Plain`] types (integers and floats in a
//! `repr(C)` layout, for which every bit pattern is a value), and copy what
//! we read: nothing borrowed from the title outlives the call. Null is
//! always answered, never dereferenced.
// The functions here take raw pointers from the title and are safe to
// call with any of them for the reasons above; marking each `unsafe` would
// only move the same argument to every entry point.
#![allow(unsafe_code, clippy::not_unsafe_ptr_arg_deref)]

use super::layout::Plain;

/// The value a call points at, or `None` for null.
pub fn value<T: Plain>(pointer: *const T) -> Option<T> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: non-null, and valid for `T` by the call's contract (module
    // notes); `T` is plain, so any bytes are a value. Unaligned: the title
    // packs some descriptions into streams.
    Some(unsafe { pointer.read_unaligned() })
}

/// `count` values a call points at; empty for null or zero.
pub fn array<T: Plain>(pointer: *const T, count: u32) -> Vec<T> {
    if pointer.is_null() {
        return Vec::new();
    }
    // SAFETY: as [`value`], for each of the `count` elements the call's
    // contract says are there.
    (0..count as usize).map(|i| unsafe { pointer.add(i).read_unaligned() }).collect()
}

/// `len` bytes a call points at (shader code, a stream); empty for null.
pub fn bytes(pointer: *const u8, len: usize) -> Vec<u8> {
    if pointer.is_null() || len == 0 {
        return Vec::new();
    }
    // SAFETY: the call's contract says `len` bytes are there (module notes).
    unsafe { std::slice::from_raw_parts(pointer, len) }.to_vec()
}

/// Writes an out-parameter; `false` if the title passed null.
pub fn put<T: Plain>(out: *mut T, value: T) -> bool {
    if out.is_null() {
        return false;
    }
    // SAFETY: non-null, and room for a `T` by the call's contract.
    unsafe { out.write_unaligned(value) };
    true
}

/// Writes element `index` of an out-array the title sized itself.
pub fn put_at<T: Plain>(out: *mut T, index: usize, value: T) -> bool {
    if out.is_null() {
        return false;
    }
    // SAFETY: the caller checked `index` against the count the title gave.
    unsafe { out.add(index).write_unaligned(value) };
    true
}

/// A NUL-terminated UTF-16 name, at most 256 units of it.
pub fn name(pointer: *const u16) -> String {
    if pointer.is_null() {
        return String::new();
    }
    let mut units = Vec::new();
    for i in 0..256 {
        // SAFETY: a name is NUL-terminated; reading stops at the NUL.
        let unit = unsafe { pointer.add(i).read_unaligned() };
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    String::from_utf16_lossy(&units)
}

/// A NUL-terminated ASCII name (a semantic name), at most 64 bytes of it.
pub fn c_name(pointer: *const u8) -> String {
    if pointer.is_null() {
        return String::new();
    }
    let mut text = String::new();
    for i in 0..64 {
        // SAFETY: a name is NUL-terminated; reading stops at the NUL.
        let byte = unsafe { pointer.add(i).read() };
        if byte == 0 {
            break;
        }
        text.push(char::from(byte));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_is_answered_not_read() {
        assert_eq!(value::<u32>(std::ptr::null()), None);
        assert!(array::<u64>(std::ptr::null(), 4).is_empty());
        assert!(bytes(std::ptr::null(), 9).is_empty());
        assert!(!put::<u32>(std::ptr::null_mut(), 1));
        assert_eq!(name(std::ptr::null()), "");
    }

    #[test]
    fn values_and_arrays_are_copied_out() {
        let words = [1u32, 2, 3];
        assert_eq!(value(words.as_ptr()), Some(1));
        assert_eq!(array(words.as_ptr(), 3), vec![1, 2, 3]);
        let mut out = 0u64;
        assert!(put(&raw mut out, 7));
        assert_eq!(out, 7);
        let text: Vec<u16> = "list 3\0".encode_utf16().collect();
        assert_eq!(name(text.as_ptr()), "list 3");
    }

    #[test]
    fn an_unaligned_value_is_read_whole() {
        let raw = [0u8, 0x78, 0x56, 0x34, 0x12, 0, 0, 0, 0];
        // SAFETY (test): one byte into the array, four bytes are there.
        let at = unsafe { raw.as_ptr().add(1) }.cast::<u32>();
        assert_eq!(value(at), Some(0x1234_5678));
    }
}
