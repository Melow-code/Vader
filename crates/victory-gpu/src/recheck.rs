//! What the looks at uploaded textures picked by index go by, apart from the
//! card: no host GPU needed, so it is tested without one.
//!
//! The title writes a texture's view and may fill, or write again, the
//! texture's memory afterwards with nothing to tell of it. So an uploaded
//! texture's memory is looked at again a few times (`crate::draw`), by a
//! fingerprint; only one found changed is uploaded again.

use std::sync::OnceLock;

/// The memory an upload was made from and its fingerprint, for the looks
/// after it: `before` is the one taken before anything read that memory for
/// the upload, `read` where the upload reads (address, bytes).
///
/// Taken once the upload had read it, as before, the fingerprint was of what
/// came in between too: a texture whose last bytes landed while it was read
/// was uploaded without them, and every look after found the memory just as
/// its fingerprint said, so it stayed so until something wrote the slot. (The
/// more a frame streams and the longer its reads take, the more textures.)
/// Taken before, at worst a look uploads a texture once for nothing. Of other
/// memory than was looked at before (a staging buffer of more levels than
/// this view's) it is taken now, as before: no fingerprint at all would have
/// such a texture uploaded at every look.
///
/// `VICTORY_PRINT_AFTER=1`: taken after (`now` takes it), as before.
pub(crate) fn print_before(
    before: Option<(u64, u64, u64)>,
    read: (u64, u64),
    after: bool,
    now: impl FnOnce(u64, u64) -> u64,
) -> (u64, u64, u64) {
    let (at, len) = read;
    match before {
        Some((a, n, print)) if (a, n) == read && !after => (at, len, print),
        _ => (at, len, now(at, len)),
    }
}

/// `VICTORY_PRINT_AFTER=1` ([`print_before`]).
pub(crate) fn print_after() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PRINT_AFTER").is_some_and(|v| v == "1"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A texture whose last bytes land while it is uploaded is found changed
    /// by the first look; by a fingerprint taken after, it never was.
    #[test]
    fn what_lands_while_a_texture_is_read_is_seen() {
        let print = |memory: &[u8]| memory.iter().fold(0u64, |p, &b| p.wrapping_mul(0x100_0000_01b3) ^ u64::from(b)) | 1;
        let mut memory = vec![0u8; 64];
        let read = (0x1000, memory.len() as u64);
        let before = Some((read.0, read.1, print(&memory)));
        let uploaded = memory.clone();
        memory[40] = 8; // lands now
        let found = |after| {
            let (_, _, kept) = print_before(before, read, after, |_, _| print(&memory));
            print(&memory) != kept
        };
        assert_ne!(uploaded, memory);
        assert!(found(false), "the texture keeps what it was uploaded with");
        assert!(!found(true), "(as before)");
    }

    /// Of the memory looked at before, that look's; of any other, one taken
    /// now (no texture is uploaded again and again for want of one).
    #[test]
    fn a_print_of_other_memory_is_taken_now() {
        let now = |at: u64, len: u64| at * 1000 + len;
        assert_eq!(print_before(Some((16, 8, 99)), (16, 8), false, |_, _| unreachable!()), (16, 8, 99));
        assert_eq!(print_before(Some((16, 8, 99)), (16, 4), false, now), (16, 4, 16_004));
        assert_eq!(print_before(None, (16, 4), false, now), (16, 4, 16_004));
        assert_eq!(print_before(Some((16, 8, 99)), (16, 8), true, now), (16, 8, 16_008));
    }
}
