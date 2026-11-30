//! What the layer may keep of the PC's memory and of the card's, chosen by
//! how much of each there is.
//!
//! The caches and pools were sized one by one, on PCs with 32 GB and more
//! and cards of 11 to 24 GB, by constants. On 32 GB with Series X the
//! process had 21.7 GB in memory and 2.8 GB of the PC was free; 16 GB PCs
//! filled the 8 GB Windows lets a card share in some 95 s of world load and
//! died on a host command list (`0x8007000E`, issue #1520 of VIctory-NVIDIA;
//! the sizes of [`Ram::Small`] are unueberlegt's change for it, 158d3177).
//! [`Ram`] and [`Card`] are the classes, [`Keeps`] what each is given.
//!
//! `VICTORY_MEMORY_PROFILE`:
//! - unset or `auto`: by this PC's memory and the host device's card;
//! - `<ram>` or `<ram>/<card>` in GB (`16`, `16/8`, `32/11`): as on a PC like
//!   that. The PC's free memory is then counted as that PC's would be
//!   ([`as_if_free`]), so a PC with more can be tried as a smaller one
//!   (the card's budget: `VICTORY_VRAM_BUDGET_MB`);
//! - `off`: every size as on a large PC with a large card, and none of what
//!   came with the profile ([`Keeps::off`]).
//!
//! A switch of its own decides over the profile, as before.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const GIB: u64 = 1 << 30;
const MIB: u64 = 1 << 20;

/// The PC's memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ram {
    /// Under 24 GiB.
    Small,
    /// Under 40 GiB.
    Middle,
    Large,
}

/// The card's own memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    /// Under 9 GiB.
    Small,
    /// Under 13 GiB.
    Middle,
    Large,
}

impl Ram {
    /// `bytes` 0: not known, taken as large (nothing is sized down then).
    pub const fn of(bytes: u64) -> Ram {
        match bytes {
            0 => Ram::Large,
            b if b < 24 * GIB => Ram::Small,
            b if b < 40 * GIB => Ram::Middle,
            _ => Ram::Large,
        }
    }
}

impl Card {
    /// `bytes` 0: not known, taken as large.
    pub const fn of(bytes: u64) -> Card {
        match bytes {
            0 => Card::Large,
            b if b < 9 * GIB => Card::Small,
            b if b < 13 * GIB => Card::Middle,
            _ => Card::Large,
        }
    }
}

/// What a switch asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Asked {
    #[default]
    Auto,
    Off,
    /// As on a PC with so much memory, and a card with so much, in bytes.
    As(u64, Option<u64>),
}

impl Asked {
    /// `None`: not a value of the switch.
    pub fn parse(text: &str) -> Option<Asked> {
        let text = text.trim();
        match text.to_ascii_lowercase().as_str() {
            "" | "auto" => return Some(Asked::Auto),
            "off" | "0" => return Some(Asked::Off),
            _ => {}
        }
        let gb = |t: &str| t.trim().parse::<u64>().ok().filter(|gb| (4..=1024).contains(gb)).map(|gb| gb * GIB);
        match text.split_once('/') {
            Some((ram, card)) => Some(Asked::As(gb(ram)?, Some(gb(card)?))),
            None => Some(Asked::As(gb(text)?, None)),
        }
    }

    /// The classes, with this PC's memory and its card's.
    pub fn classes(self, ram: u64, card: u64) -> (Ram, Card) {
        match self {
            Asked::Auto => (Ram::of(ram), Card::of(card)),
            Asked::Off => (Ram::Large, Card::Large),
            Asked::As(r, c) => (Ram::of(r), Card::of(c.unwrap_or(card))),
        }
    }
}

/// What is kept at most, and how near the edge the layer goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keeps {
    /// Copy sources kept, of each of two kinds (`VICTORY_UPLOAD_POOL_MB`).
    pub upload_pool_mb: u64,
    /// 64 KiB buffers made ahead (`VICTORY_BUFFERS_AHEAD`).
    pub buffers_ahead: u64,
    /// Memory submissions send from, kept in the PC's memory and on the card.
    pub send_mb: u64,
    pub send_card_mb: u64,
    /// `VICTORY_EXACT_POOL_MB`.
    pub exact_pool_mb: u64,
    /// Empty 64 MiB blocks of texture staging.
    pub staging_blocks: usize,
    /// Staging of textures nobody waits for, in use at once.
    pub staging_most_mb: u64,
    /// Empty 64 MiB blocks of textures, while the card has room.
    pub spare_blocks: usize,
    /// List scratch nobody holds.
    pub scratch_mb: u64,
    /// Whether small buffers the CPU maps are cut from blocks
    /// (`VICTORY_BUFFER_POOL`).
    pub buffer_pool: bool,
    /// Title memory windows in card memory the CPU maps
    /// (`VICTORY_WINDOWS_BAR_MB`).
    pub windows_bar_mb: u64,
    /// The CPU's side of buffers on the card lies in pageable memory
    /// (`VICTORY_CARD_CPU_HEAP`).
    pub pageable_mirrors: bool,
    /// Command allocators and list scratch are trimmed
    /// (`VICTORY_ALLOCATOR_TRIM`), list budgets packed (`VICTORY_BUDGET_PACK`).
    pub trim_lists: bool,
    /// Idle textures leave a full card although slots show them
    /// (`VICTORY_SLOT_EVICT`).
    pub slot_evict: bool,
    /// Textures are placed in the holes of the blocks once those hold this
    /// much (`VICTORY_TEXTURE_PLACES`); 0: never.
    pub places_over_mb: u64,
    /// The most of the card's budget kept for render targets not made yet
    /// while nothing is known of this resolution's, in percent.
    pub targets_percent: u64,
    /// Textures are cut from the narrowest range they fit in, and of idle ones
    /// those in the emptiest blocks go first (`VICTORY_POOL_TIGHT`).
    pub tight_blocks: bool,
    /// Shaders lie in a file of our own, mapped (`VICTORY_SHADERS_COLD`).
    pub cold_shaders: bool,
    /// Physical memory under which uploads nobody waits for are rationed; 0:
    /// never.
    pub physical_floor_mb: u64,
}

impl Keeps {
    /// As before there was a profile: no places in holes, no line of the PC's
    /// free memory, no bound on staging.
    pub const fn off() -> Keeps {
        Keeps { places_over_mb: 0, physical_floor_mb: 0, staging_most_mb: 1 << 20, ..Keeps::of(Ram::Large, Card::Large) }
    }

    pub const fn of(ram: Ram, card: Card) -> Keeps {
        let (upload_pool_mb, buffers_ahead, send_mb, exact_pool_mb, staging_blocks, scratch_mb) = match ram {
            Ram::Small => (128, 512, 128, 64, 2, 64),
            Ram::Middle => (256, 1024, 256, 128, 4, 128),
            Ram::Large => (1024, 4096, 768, 320, 8, 1024),
        };
        let small = matches!(ram, Ram::Small);
        let short = !matches!(ram, Ram::Large);
        Keeps {
            upload_pool_mb,
            buffers_ahead,
            send_mb,
            send_card_mb: if small || matches!(card, Card::Small) { 64 } else { 256 },
            exact_pool_mb,
            staging_blocks,
            staging_most_mb: match ram {
                Ram::Small => 384,
                Ram::Middle => 1024,
                Ram::Large => 8192,
            },
            spare_blocks: match card {
                Card::Small => 4,
                Card::Middle => 12,
                Card::Large => if short { 16 } else { 64 },
            },
            scratch_mb,
            buffer_pool: !small,
            // Windows on the card spare the PC's memory. They take the card's:
            // none of a small one's, whose textures would wait for them.
            windows_bar_mb: match (ram, card) {
                (Ram::Small, Card::Large) => 3072,
                (Ram::Small, Card::Middle) => 1024,
                _ => 0,
            },
            pageable_mirrors: short,
            trim_lists: short || matches!(card, Card::Small),
            slot_evict: matches!(card, Card::Small),
            places_over_mb: match card {
                Card::Small => 192,
                Card::Middle => 384,
                Card::Large => 1024,
            },
            targets_percent: match card {
                Card::Small => 30,
                Card::Middle => 40,
                Card::Large => 100,
            },
            tight_blocks: !matches!(card, Card::Large),
            cold_shaders: short,
            physical_floor_mb: match ram {
                Ram::Small => 768,
                Ram::Middle => 1024,
                Ram::Large => 1536,
            },
        }
    }
}

/// The bytes free on a PC of `as_ram` bytes that has in use what this one has
/// (`total` bytes, `free` of them free): what `as_if` says.
pub const fn as_if_free(total: u64, free: u64, as_ram: u64) -> u64 {
    if as_ram >= total { free } else { free.saturating_sub(total - as_ram) }
}

/// The card's own memory, once the host device is made.
static CARD: AtomicU64 = AtomicU64::new(0);

/// Its maker (PCI).
static VENDOR: AtomicU64 = AtomicU64::new(0);

const NVIDIA: u32 = 0x10de;

/// The host device is on a card with so much memory of its own, of a maker.
pub(crate) fn card_is(bytes: u64, vendor: u32) {
    CARD.store(bytes, Ordering::Relaxed);
    VENDOR.store(u64::from(vendor), Ordering::Relaxed);
    let (ram, card) = classes();
    tracing::info!(
        ram_mb = total_ram() / MIB,
        card_mb = bytes / MIB,
        "memory profile (VICTORY_MEMORY_PROFILE=auto, off, <ram GB> or <ram GB>/<card GB>): ram {ram:?}, card {card:?}: {:?}",
        keeps()
    );
    #[cfg(windows)]
    crate::memwatch::start();
}

/// Whether textures of 64 KiB and less lie at multiples of 4 KiB in their
/// block (`VICTORY_POOL_SMALL`; else so).
///
/// On an 8 GB card (RTX 4070 Laptop, Series S) 13,363 of 15,836 textures held
/// 64 KiB each and 13,748 would hold 222 MB in place of 907. The faults that
/// made 64 KiB the rule were an RX 7900 XTX's: other makers keep it, and so
/// do cards with room for it.
pub(crate) fn small_placement() -> bool {
    small_placement_on(classes().1, VENDOR.load(Ordering::Relaxed) as u32)
}

fn small_placement_on(card: Card, vendor: u32) -> bool {
    vendor == NVIDIA && card != Card::Large
}

fn asked() -> Asked {
    static ASKED: OnceLock<Asked> = OnceLock::new();
    *ASKED.get_or_init(|| {
        let Some(text) = std::env::var("VICTORY_MEMORY_PROFILE").ok() else { return Asked::Auto };
        Asked::parse(&text).unwrap_or_else(|| {
            tracing::warn!(text, "VICTORY_MEMORY_PROFILE not understood: auto");
            Asked::Auto
        })
    })
}

/// The PC's memory as Windows has it.
fn real_ram() -> u64 {
    #[cfg(windows)]
    {
        static TOTAL: OnceLock<u64> = OnceLock::new();
        *TOTAL.get_or_init(|| crate::residency::real_status().map_or(0, |s| s.ullTotalPhys))
    }
    #[cfg(not(windows))]
    0
}

/// The PC's memory the layer goes by.
pub(crate) fn total_ram() -> u64 {
    match asked() {
        Asked::As(ram, _) => ram.min(real_ram()),
        _ => real_ram(),
    }
}

/// The physical memory free the layer goes by, of `free` bytes.
pub(crate) fn free_ram(free: u64) -> u64 {
    as_if_free(real_ram(), free, total_ram())
}

/// The card's own memory the layer goes by; 0: not known.
pub(crate) fn card_bytes() -> u64 {
    let real = CARD.load(Ordering::Relaxed);
    match asked() {
        Asked::As(_, Some(card)) => card.min(real),
        Asked::Off => 0,
        _ => real,
    }
}

pub(crate) fn classes() -> (Ram, Card) {
    asked().classes(real_ram(), CARD.load(Ordering::Relaxed))
}

pub(crate) fn keeps() -> Keeps {
    let (ram, card) = classes();
    if off() { Keeps::off() } else { Keeps::of(ram, card) }
}

/// `VICTORY_MEMORY_PROFILE=off`.
pub(crate) fn off() -> bool {
    asked() == Asked::Off
}

/// Exact views kept, in MB (`VICTORY_EXACT_POOL_MB`).
pub(crate) fn exact_pool_mb(limited: bool) -> u64 {
    exact_pool_as(asked(), limited, keeps().exact_pool_mb)
}

fn exact_pool_as(asked: Asked, limited: bool, profile: u64) -> u64 {
    if asked == Asked::Off && limited { 256 } else { profile }
}

/// Whether the PC is at its edge, where the profile minds it.
pub(crate) fn edge() -> bool {
    edge_counts(asked(), crate::memwatch::now())
}

fn edge_counts(asked: Asked, state: crate::memwatch::State) -> bool {
    asked != Asked::Off && state == crate::memwatch::State::Edge
}

/// A switch that is on or off as `name` says, else as the profile does: `0`
/// off, anything else on.
pub(crate) fn on_or(name: &str, profile: bool) -> bool {
    std::env::var(name).map_or(profile, |v| on_as(&v, profile))
}

fn on_as(value: &str, profile: bool) -> bool {
    match value.trim() {
        "" | "auto" => profile,
        v => v != "0",
    }
}

/// A number as `name` says, else the profile's.
pub(crate) fn number_or(name: &str, profile: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(profile)
}

#[cfg(test)]
#[path = "memprofile_tests.rs"]
mod tests;
