//! Bytes kept for the run that are read when a pipeline is made and hardly
//! ever again: the title's shader containers and our translations of them.
//!
//! On the heap they are private memory among what is used all the time:
//! 25,801 containers are 198 MB (2026-11-29). Here they lie in a file of our
//! own, mapped: none of the PC's commit, and memory the system takes back
//! without writing to a page file. The file is temporary (its contents reach
//! the disk only when the memory is wanted) and goes with the process.
//! `VICTORY_SHADERS_COLD` (1 or 0; else as the memory profile says: on with
//! under 40 GiB of RAM). Where no file can be made the heap holds them.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Bytes that are never let go while the process runs, or one's own.
#[derive(Clone)]
pub struct Cold(Kept);

#[derive(Clone)]
enum Kept {
    Heap(Arc<[u8]>),
    #[cfg_attr(not(windows), allow(dead_code))]
    File(&'static [u8]),
}

/// Bytes kept in the file, and on the heap, since the start.
pub(crate) static BYTES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

impl Cold {
    pub fn keep(bytes: &[u8]) -> Cold {
        #[cfg(windows)]
        if on()
            && let Some(at) = file::put(&file::FILES, bytes)
        {
            BYTES[0].fetch_add(bytes.len() as u64, Ordering::Relaxed);
            return Cold(Kept::File(at));
        }
        BYTES[1].fetch_add(bytes.len() as u64, Ordering::Relaxed);
        Cold(Kept::Heap(bytes.into()))
    }

    /// Whether the bytes lie in the file.
    #[cfg(test)]
    fn in_file(&self) -> bool {
        matches!(self.0, Kept::File(_))
    }
}

impl std::ops::Deref for Cold {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match &self.0 {
            Kept::Heap(bytes) => bytes,
            Kept::File(bytes) => bytes,
        }
    }
}

impl From<Vec<u8>> for Cold {
    fn from(bytes: Vec<u8>) -> Cold {
        Cold::keep(&bytes)
    }
}

impl PartialEq for Cold {
    fn eq(&self, other: &Cold) -> bool {
        **self == **other
    }
}

impl std::fmt::Debug for Cold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} cold bytes", self.len())
    }
}

#[cfg(windows)]
fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::memprofile::on_or("VICTORY_SHADERS_COLD", crate::memprofile::keeps().cold_shaders))
}

#[cfg(windows)]
mod file {
    use std::path::Path;
    use std::sync::Mutex;

    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE};

    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x100;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x400_0000;

    /// Bytes of a piece of the file mapped at once.
    pub(super) const PIECE: usize = 16 << 20;

    /// A piece of the file, where the next bytes go.
    pub(super) struct Piece {
        at: usize,
        used: usize,
    }

    /// The piece bytes go to now; `None`: none yet. And whether one failed
    /// (none is tried again).
    pub(super) struct Files(Option<Piece>, bool);

    pub(super) static FILES: Mutex<Files> = Mutex::new(Files(None, false));

    /// A piece of `PIECE` bytes of a file of our own, mapped for good.
    fn piece(dir: &Path) -> std::io::Result<Piece> {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        std::fs::create_dir_all(dir)?;
        let n = N.fetch_add(1, Ordering::Relaxed);
        if n == 0 {
            // (Left by a PC that went off: the process's end deletes them
            // else. One of a process that runs stays its own until then.)
            for old in std::fs::read_dir(dir)?.flatten() {
                let name = old.file_name();
                if name.to_str().is_some_and(|n| n.starts_with("cold-") && n.ends_with(".tmp")) {
                    let _ = std::fs::remove_file(old.path());
                }
            }
        }
        let path = dir.join(format!("cold-{}-{}.tmp", std::process::id(), n));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            // Others may delete it (the last handle's close does).
            .share_mode(7)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
            .attributes(FILE_ATTRIBUTE_TEMPORARY)
            .open(&path)?;
        // (The space on the disk is taken here, not at a write to the view.)
        file.set_len(PIECE as u64)?;
        // SAFETY: a file we hold open, all of it; the view is never unmapped.
        let at = unsafe {
            let mapping = CreateFileMappingW(file.as_raw_handle(), std::ptr::null(), PAGE_READWRITE, 0, 0, std::ptr::null());
            if mapping.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let at = MapViewOfFile(mapping, FILE_MAP_WRITE, 0, 0, 0);
            let error = std::io::Error::last_os_error();
            CloseHandle(mapping);
            if at.Value.is_null() {
                return Err(error);
            }
            at.Value as usize
        };
        // Open for the run: the file goes when the process does.
        std::mem::forget(file);
        Ok(Piece { at, used: 0 })
    }

    /// `bytes` in the file; `None`: it cannot be made, or they are many.
    pub(super) fn put(files: &Mutex<Files>, bytes: &[u8]) -> Option<&'static [u8]> {
        if bytes.is_empty() {
            return Some(&[]);
        }
        if bytes.len() > PIECE / 4 {
            return None;
        }
        let mut files = files.lock().unwrap_or_else(|e| e.into_inner());
        if files.1 {
            return None;
        }
        if files.0.as_ref().is_none_or(|p| p.used + bytes.len() > PIECE) {
            let dir = crate::pipeline::library_folder().unwrap_or_else(std::env::temp_dir);
            match piece(&dir) {
                Ok(p) => files.0 = Some(p),
                Err(error) => {
                    tracing::warn!(%error, "no file for shaders: kept on the heap");
                    files.1 = true;
                    return None;
                }
            }
        }
        let p = files.0.as_mut()?;
        let at = p.at + p.used;
        p.used = (p.used + bytes.len()).next_multiple_of(16);
        // SAFETY: inside the piece, which stays mapped; no one else has these
        // bytes, and nothing writes them after this.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), at as *mut u8, bytes.len());
            Some(std::slice::from_raw_parts(at as *const u8, bytes.len()))
        }
    }

    impl Files {
        #[cfg(test)]
        pub(super) const fn new(failed: bool) -> Files {
            Files(None, failed)
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn bytes(i: usize) -> Vec<u8> {
        (0..i * 37 % 60_000).map(|b| (b * 31 + i) as u8).collect()
    }

    #[test]
    fn what_is_kept_is_read_back_from_every_piece_by_every_thread() {
        static FILES: std::sync::Mutex<file::Files> = std::sync::Mutex::new(file::Files::new(false));
        let kept: Vec<_> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4)
                .map(|t| s.spawn(move || (0..800).map(|i| (t * 800 + i, file::put(&FILES, &bytes(t * 800 + i)).expect("kept"))).collect::<Vec<_>>()))
                .collect();
            threads.into_iter().flat_map(|t| t.join().unwrap()).collect()
        });
        let total: usize = kept.iter().map(|k| k.1.len()).sum();
        assert!(total > 3 * file::PIECE, "more than one piece: {total}");
        for (i, at) in &kept {
            assert_eq!(*at, &bytes(*i)[..], "{i}");
            assert!(at.is_empty() || (at.as_ptr() as usize).is_multiple_of(16));
        }
        let mut spans: Vec<_> = kept.iter().filter(|k| !k.1.is_empty()).map(|k| (k.1.as_ptr() as usize, k.1.len())).collect();
        spans.sort_unstable();
        assert!(spans.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0), "no two share bytes");
        // Not the process's commit: mapped, not private.
        use windows_sys::Win32::System::Memory::{MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQuery};
        // SAFETY: plain data the query fills in.
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        assert_ne!(unsafe { VirtualQuery(spans[0].0 as *const _, &mut info, size_of_val(&info)) }, 0);
        assert_eq!(info.Type, MEM_MAPPED);
    }

    #[test]
    fn without_a_file_the_heap_holds_them() {
        static FAILED: std::sync::Mutex<file::Files> = std::sync::Mutex::new(file::Files::new(true));
        assert!(file::put(&FAILED, &[1, 2, 3]).is_none());
        static FILES: std::sync::Mutex<file::Files> = std::sync::Mutex::new(file::Files::new(false));
        assert!(file::put(&FILES, &vec![0; file::PIECE / 4 + 1]).is_none(), "one too large");
        let cold = Cold(Kept::Heap([1, 2, 3].into()));
        assert!(!cold.in_file());
        assert_eq!(&*cold.clone(), [1, 2, 3]);
        assert_eq!(cold, Cold::from(vec![1, 2, 3]));
    }
}
