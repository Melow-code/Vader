//! What the render targets of a world took of the card, by how the title is
//! run, kept from one run to the next.
//!
//! The texture queue leaves room for targets not made yet
//! (`crate::resource::targets_room_kept`). How much is not known before the
//! world is there: 3,072 MB were kept for all, and the targets hold 390 MB
//! (Series S, 720p) to 3,100 (1440p). On 2026-11-29, Series X at 1440p with
//! DLSS quality, 1,000 MB were kept for targets that did not come while
//! 11,857 slots waited for textures. The most a world's targets held is
//! written down once they have stood still for a minute, and is what the
//! next run keeps. `VICTORY_TARGETS_BOOK=0`: nothing is read or written.

use std::path::{Path, PathBuf};

const FILE: &str = "targets.txt";
const MIB: u64 = 1 << 20;

/// How long the targets have stood still before they are written down.
pub const STILL_MS: u64 = 60_000;
/// And the textures the title fills hold at least this: less is a menu.
pub const WORLD_TEXTURES: u64 = 2048 * MIB;

/// Kept for targets of which nothing is known, at most.
pub const UNKNOWN: u64 = 3072 * MIB;
/// And of which an earlier run wrote something down (4K).
pub const KNOWN_MOST: u64 = 6144 * MIB;

/// What is kept for targets in all, and from what they hold on a world's are
/// taken to be there: `known` their most in an earlier run, else `percent` of
/// the card's own memory (`card`; 0: not known).
pub fn kept_for(known: Option<u64>, card: u64, percent: u64) -> (u64, u64) {
    match known {
        // (A sixteenth more: another scene. They are taken to be there from
        // what nothing known says on, or three quarters of a smaller world's:
        // the most an earlier run held may be a moment's between two
        // resolutions, another card's or a damaged line, and what this run's
        // targets never come to would be kept from the textures for the run.)
        Some(known) => {
            let half = if card == 0 { u64::MAX } else { card / 2 };
            ((known + (known / 16).max(64 * MIB)).min(KNOWN_MOST).min(half), (known / 4 * 3).min(UNKNOWN / 4))
        }
        None => {
            let most = if card == 0 { UNKNOWN } else { UNKNOWN.min(card / 100 * percent) };
            (most, (UNKNOWN / 4).min(most / 2))
        }
    }
}

/// Whether targets that held `peak` at most are written down over `known`.
pub fn learns(known: Option<u64>, peak: u64, still_ms: u64, textures: u64) -> bool {
    still_ms >= STILL_MS
        && textures >= WORLD_TEXTURES
        && peak >= 128 * MIB
        && known.is_none_or(|known| peak >= known + 32 * MIB)
}

/// The value of `key` in the book's text.
pub fn read(text: &str, key: &str) -> Option<u64> {
    let (_, mb) = text.lines().filter_map(|l| l.rsplit_once('=')).find(|(k, _)| *k == key)?;
    let mb = mb.trim().parse::<u64>().ok().filter(|mb| (128..=16_384).contains(mb))?;
    Some(mb * MIB)
}

/// The book's text with `key` at `bytes`.
pub fn write(text: &str, key: &str, bytes: u64) -> String {
    let mut out: String =
        text.lines().filter(|l| l.rsplit_once('=').is_some_and(|(k, _)| k != key)).map(|l| format!("{l}\n")).collect();
    out += &format!("{key}={}\n", bytes / MIB);
    out
}

/// How the title is run, as far as its targets' sizes go.
pub fn key(console: &str, var: impl Fn(&str) -> Option<String>) -> String {
    let mut key = console.to_owned();
    for name in ["VICTORY_NATIVE_1440P", "VICTORY_RENDER_1080P", "VICTORY_DLSS", "VICTORY_DLSS_MODE", "VICTORY_FRAMEGEN"] {
        key += &format!(" {}", var(name).unwrap_or_default().replace(['=', '\n', ' '], "_"));
    }
    key
}

/// The book in `dir`.
pub struct Book {
    path: PathBuf,
    key: String,
    known: Option<u64>,
}

impl Book {
    pub fn open(dir: &Path, key: String) -> Book {
        let path = dir.join(FILE);
        let known = std::fs::read_to_string(&path).ok().and_then(|text| read(&text, &key));
        Book { path, key, known }
    }

    pub fn known(&self) -> Option<u64> {
        self.known
    }

    /// Writes `peak` down if it is to be ([`learns`]).
    pub fn note(&mut self, peak: u64, still_ms: u64, textures: u64) -> std::io::Result<bool> {
        if !learns(self.known, peak, still_ms, textures) {
            return Ok(false);
        }
        let text = std::fs::read_to_string(&self.path).unwrap_or_default();
        let new = self.path.with_extension("new");
        std::fs::write(&new, write(&text, &self.key, peak))?;
        std::fs::rename(&new, &self.path)?;
        self.known = Some(peak);
        Ok(true)
    }
}

#[cfg(windows)]
mod run {
    use super::*;
    use std::sync::{Mutex, OnceLock};

    fn book() -> Option<&'static Mutex<Book>> {
        static BOOK: OnceLock<Option<Mutex<Book>>> = OnceLock::new();
        BOOK.get_or_init(|| {
            if crate::memprofile::off() || std::env::var_os("VICTORY_TARGETS_BOOK").is_some_and(|v| v == "0") {
                return None;
            }
            let dir = crate::pipeline::library_folder()?;
            let key = key(crate::console::current().name(), |name| std::env::var(name).ok());
            let book = Book::open(&dir, key);
            tracing::info!(
                known_mb = book.known().map(|b| b / MIB),
                key = book.key,
                "what a world's render targets held in earlier runs"
            );
            Some(Mutex::new(book))
        })
        .as_ref()
    }

    /// What the targets held at most in an earlier run like this one. Not
    /// what this run wrote: the rule of a run does not move.
    pub(crate) fn known() -> Option<u64> {
        static KNOWN: OnceLock<Option<u64>> = OnceLock::new();
        // (No folder yet: asked again.)
        if let Some(known) = KNOWN.get() {
            return *known;
        }
        let known = book()?.lock().unwrap_or_else(|e| e.into_inner()).known();
        *KNOWN.get_or_init(|| known)
    }

    /// The targets of this run, as the memory watch sees them.
    pub(crate) fn note() {
        known();
        let (peak, still) = crate::resource::targets_peak();
        let textures = crate::resource::KINDS[1].load(std::sync::atomic::Ordering::Relaxed) + crate::tiles::given_total();
        let Some(book) = book() else { return };
        match book.lock().unwrap_or_else(|e| e.into_inner()).note(peak, still, textures) {
            Ok(true) => tracing::info!(peak_mb = peak / MIB, "what this world's render targets hold is kept for the next run"),
            Ok(false) => {}
            Err(error) => {
                static SAID: std::sync::Once = std::sync::Once::new();
                SAID.call_once(|| tracing::warn!(%error, "what the render targets hold could not be written down"));
            }
        }
    }
}
#[cfg(windows)]
pub(crate) use run::{known, note};

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: u64 = 1 << 30;

    #[test]
    fn a_run_like_an_earlier_one_keeps_what_that_needed() {
        // 2026-11-29: 2,072 MB of targets, 1,000 more kept for nothing.
        let (most, world) = kept_for(Some(2072 * MIB), 11_027 * MIB, 40);
        assert_eq!(most / MIB, 2072 + 129);
        assert!(world > 652 * MIB, "a menu's are not a world's");
        // Series S at 720p: 390 MB.
        let (most, world) = kept_for(Some(390 * MIB), 8 * GIB, 30);
        assert_eq!((most / MIB, world / MIB), (454, 292));
    }

    /// Whatever the book says, the targets of a 1440p world (2,072 MB), of a
    /// room at 1706x960 (1,402 MB), settled, give the room back.
    #[test]
    fn no_line_of_the_book_keeps_the_room_for_good() {
        for mb in [128, 390, 2_072, 4_400, 9_000, 16_384] {
            for card in [0, 8 * GIB, 11_027 * MIB, 24 * GIB] {
                let (most, world) = kept_for(Some(mb * MIB), card, 40);
                assert!(world <= 1_402 * MIB, "{mb} {card}");
                assert!(most <= KNOWN_MOST && (card == 0 || most <= card / 2), "{mb} {card}: {most}");
            }
        }
    }

    #[test]
    fn a_first_run_keeps_no_more_than_the_card_has_for_it() {
        assert_eq!(kept_for(None, 0, 100), (UNKNOWN, 768 * MIB));
        assert_eq!(kept_for(None, 24 * GIB, 100), (UNKNOWN, 768 * MIB));
        assert_eq!(kept_for(None, 11_027 * MIB, 40), (UNKNOWN, 768 * MIB));
        let (most, world) = kept_for(None, 7_957 * MIB, 30);
        assert!(most < 2_400 * MIB && world == 768 * MIB, "{most} {world}");
        let (most, world) = kept_for(None, 4 * GIB, 30);
        assert!(most < 1_300 * MIB && world * 2 <= most, "{most} {world}");
    }

    #[test]
    fn only_a_world_that_stands_still_is_written_down() {
        let world = WORLD_TEXTURES;
        assert!(learns(None, 2072 * MIB, STILL_MS, world));
        assert!(!learns(None, 2072 * MIB, STILL_MS - 1, world));
        assert!(!learns(None, 652 * MIB, STILL_MS, world - 1));
        assert!(!learns(Some(2072 * MIB), 2080 * MIB, STILL_MS, world));
        assert!(learns(Some(2072 * MIB), 2400 * MIB, STILL_MS, world));
        assert!(!learns(Some(2072 * MIB), 900 * MIB, STILL_MS, world), "never down");
    }

    #[test]
    fn the_book_keeps_the_others_and_takes_no_nonsense() {
        let text = write("", "Xbox Series X 1", 2072 * MIB);
        let text = write(&text, "Xbox Series S ", 390 * MIB);
        assert_eq!(read(&text, "Xbox Series X 1"), Some(2072 * MIB));
        let text = write(&text, "Xbox Series X 1", 2400 * MIB);
        assert_eq!(read(&text, "Xbox Series X 1"), Some(2400 * MIB));
        assert_eq!(read(&text, "Xbox Series S "), Some(390 * MIB));
        assert_eq!(read(&text, "Xbox"), None);
        for wrong in ["a=x", "a=", "a=-1", "a=1", "a=99999999", "a"] {
            assert_eq!(read(wrong, "a"), None, "{wrong}");
        }
        let one = key("X", |n| (n == "VICTORY_DLSS_MODE").then(|| "qua=l\n ity".into()));
        assert!(!one.contains(['=', '\n']));
        assert_ne!(one, key("X", |_| None));
    }

    #[test]
    fn the_book_is_there_for_the_next_run() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = Book::open(dir.path(), "k".into());
        assert_eq!(book.known(), None);
        assert!(!book.note(2 * GIB, 0, 4 * GIB).unwrap());
        assert!(book.note(2 * GIB, STILL_MS, 4 * GIB).unwrap());
        assert!(!book.note(2 * GIB, STILL_MS, 4 * GIB).unwrap());
        assert_eq!(Book::open(dir.path(), "k".into()).known(), Some(2 * GIB));
        assert_eq!(Book::open(dir.path(), "other".into()).known(), None);
    }
}
