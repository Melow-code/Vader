//! From what the title says to an owner.
//!
//! The protection bits are the console's, public in the GDK's `winnt.h`
//! and listed in `victory-hle/src/modules/xmem.rs`: `0x1000` card reads,
//! `0x2000` card reads and writes, `0x4000`/`0x8000` card executes
//! (command and argument memory; read-only for shaders), `0x10000` card
//! executes and writes, `0x400` write-combined (the CPU writes and does
//! not read back), `0x800` no card access. The low byte is Windows' own.
//!
//! The title asks for most of its graphics memory as "card reads and
//! writes" (about 10 GB of it, `docs/title-frame.md` 3.1), so protections
//! alone only say what is *allowed*. Who really writes is said per
//! resource: a render target, a depth buffer or an unordered-access
//! texture is written by the card; anything else is filled by the CPU.
//!
//! An unordered-access *buffer* is neither: the title places one over the
//! whole of its 32-bit heap (174 MB), of which the first 27 MB are pages it
//! asked for as read-only for the card (first Windows run, 2026-12-01). Its
//! CPU fills most of that buffer and shaders write other parts of it, so
//! its bytes have an owner *per page* ([`Owner::Both`]). For the same
//! reason a protection refuses nothing when a resource is made: it refuses
//! a card write to a page stated read-only, when the write is recorded
//! ([`super::ledger::Ledger::card_write_refused`]).

/// What each processor may do with a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Access {
    pub cpu_read: bool,
    pub cpu_write: bool,
    pub card_read: bool,
    pub card_write: bool,
}

const CPU_READONLY: u32 = 0x02;
const CPU_READWRITE: u32 = 0x04;
const CPU_EXECUTE_READ: u32 = 0x20;
const CPU_EXECUTE_READWRITE: u32 = 0x40;
const WRITE_COMBINED: u32 = 0x400;
const CARD_READONLY: u32 = 0x1000;
const CARD_READWRITE: u32 = 0x2000;
const CARD_EXECUTE: u32 = 0x4000;
const CARD_EXECUTE_READ: u32 = 0x8000;
const CARD_EXECUTE_READWRITE: u32 = 0x1_0000;

/// The access a console protection value states.
pub fn access(protect: u32) -> Access {
    let cpu_write = protect & (CPU_READWRITE | CPU_EXECUTE_READWRITE) != 0;
    let cpu_any = cpu_write || protect & (CPU_READONLY | CPU_EXECUTE_READ) != 0;
    let card_write = protect & (CARD_READWRITE | CARD_EXECUTE_READWRITE) != 0;
    let card_read = card_write || protect & (CARD_READONLY | CARD_EXECUTE | CARD_EXECUTE_READ) != 0;
    Access {
        // Write-combined memory is written and not read back by the CPU.
        cpu_read: cpu_any && protect & WRITE_COMBINED == 0,
        cpu_write,
        card_read,
        card_write,
    }
}

/// What the card does with a resource, from its creation flags (PC's
/// values: 1 render target, 2 depth, 4 unordered access).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// The CPU fills it; the card reads it.
    Filled,
    /// The card writes it.
    Written,
}

pub fn use_of(resource_flags: u32) -> Use {
    const WRITTEN: u32 = 1 | 2 | 4;
    if resource_flags & WRITTEN != 0 { Use::Written } else { Use::Filled }
}

/// The one owner of a resource's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    /// Title memory holds the bytes; the card gets copies at release
    /// points.
    Title,
    /// Card memory holds the bytes; title memory holds nothing of them.
    Card,
    /// A buffer both processors write, each in parts of it: a page belongs
    /// to title memory until a card write to it is recorded. Reads of pages
    /// no card write named are reads of title memory.
    Both,
}

/// The owner of a resource used as `used`; `buffer`: it is a buffer.
pub fn owner(used: Use, buffer: bool) -> Owner {
    match (used, buffer) {
        (Use::Filled, _) => Owner::Title,
        (Use::Written, true) => Owner::Both,
        (Use::Written, false) => Owner::Card,
    }
}

impl Owner {
    /// Whether claims of both owners may share bytes. The pages of shared
    /// buffers have owners of their own, so CPU-filled resources may lie in
    /// them; a texture the card owns shares with nothing else.
    pub fn shares_with(self, other: Owner) -> bool {
        (self == Owner::Card) == (other == Owner::Card)
    }
}

impl Access {
    /// The title said that the card may read these pages and not write
    /// them (nothing said of the card is not that).
    pub fn read_only_for_the_card(self) -> bool {
        self.card_read && !self.card_write
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The protections of the title's own start-up log (`t011-a.log`).
    #[test]
    fn the_titles_protections_read_as_documented() {
        let rw = access(0x2404);
        assert!(rw.cpu_write && !rw.cpu_read && rw.card_read && rw.card_write, "write-combined, card RW");
        let coherent = access(0x22004);
        assert!(coherent.cpu_read && coherent.cpu_write && coherent.card_write);
        let read_only = access(0x1004);
        assert!(read_only.cpu_write && read_only.card_read && !read_only.card_write);
        let commands = access(0x8404);
        assert!(commands.card_read && !commands.card_write, "execute-read is read-only for shaders");
        let cpu_only = access(0x4);
        assert!(cpu_only.cpu_write && !cpu_only.card_read && !cpu_only.card_write);
        assert_eq!(access(0x801), Access::default(), "a reservation: nobody");
    }

    #[test]
    fn the_use_and_the_kind_pick_the_owner() {
        assert_eq!(use_of(0), Use::Filled);
        assert_eq!(use_of(1), Use::Written);
        assert_eq!(use_of(4 | 8), Use::Written);
        assert_eq!(owner(Use::Filled, true), Owner::Title);
        assert_eq!(owner(Use::Filled, false), Owner::Title);
        assert_eq!(owner(Use::Written, false), Owner::Card);
        assert_eq!(owner(Use::Written, true), Owner::Both, "a buffer shaders may write is not the card's alone");
    }

    #[test]
    fn shared_buffers_share_with_what_the_cpu_fills_and_not_with_targets() {
        assert!(Owner::Both.shares_with(Owner::Title) && Owner::Title.shares_with(Owner::Both));
        assert!(Owner::Both.shares_with(Owner::Both) && Owner::Card.shares_with(Owner::Card));
        assert!(!Owner::Both.shares_with(Owner::Card) && !Owner::Card.shares_with(Owner::Title));
    }

    #[test]
    fn read_only_for_the_card_is_said_not_assumed() {
        assert!(access(0x1004).read_only_for_the_card());
        assert!(access(0x8404).read_only_for_the_card());
        assert!(!access(0x2404).read_only_for_the_card());
        assert!(!access(0x1).read_only_for_the_card(), "a reservation says nothing of the card");
        assert!(!access(0x4).read_only_for_the_card());
    }
}
