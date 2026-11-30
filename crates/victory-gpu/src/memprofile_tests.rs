use super::*;

#[test]
fn the_switch_is_auto_off_or_a_pc() {
    assert_eq!(Asked::parse(""), Some(Asked::Auto));
    assert_eq!(Asked::parse(" Auto "), Some(Asked::Auto));
    assert_eq!(Asked::parse("off"), Some(Asked::Off));
    assert_eq!(Asked::parse("16"), Some(Asked::As(16 * GIB, None)));
    assert_eq!(Asked::parse("16/8"), Some(Asked::As(16 * GIB, Some(8 * GIB))));
    for wrong in ["x", "16/", "/8", "16/x", "2", "-1", "16/8/4"] {
        assert_eq!(Asked::parse(wrong), None, "{wrong}");
    }
}

/// What Windows reports of 16, 32 and 64 GB, and of cards of 8, 11 and 24.
#[test]
fn the_classes_are_of_what_windows_reports() {
    for (mb, ram) in [(16_249, Ram::Small), (24_000, Ram::Small), (32_662, Ram::Middle), (65_300, Ram::Large)] {
        assert_eq!(Ram::of(mb * MIB), ram, "{mb}");
    }
    for (mb, card) in [(7_957, Card::Small), (11_027, Card::Middle), (12_053, Card::Middle), (16_103, Card::Large), (24_156, Card::Large)] {
        assert_eq!(Card::of(mb * MIB), card, "{mb}");
    }
    // Not known: nothing is sized down.
    assert_eq!(Asked::Auto.classes(0, 0), (Ram::Large, Card::Large));
    assert_eq!(Asked::Off.classes(8 * GIB, 8 * GIB), (Ram::Large, Card::Large));
    assert_eq!(Asked::As(16 * GIB, None).classes(64 * GIB, 24 * GIB), (Ram::Small, Card::Large));
    assert_eq!(Asked::As(16 * GIB, Some(8 * GIB)).classes(64 * GIB, 24 * GIB), (Ram::Small, Card::Small));
}

#[test]
fn off_is_as_it_was() {
    let k = Keeps::off();
    assert_eq!((k.places_over_mb, k.physical_floor_mb, k.spare_blocks), (0, 0, 64));
    assert_eq!(Keeps { places_over_mb: 1024, physical_floor_mb: 1536, staging_most_mb: 8192, ..k }, Keeps::of(Ram::Large, Card::Large));
}

#[test]
fn a_large_pc_keeps_what_it_kept() {
    let k = Keeps::of(Ram::Large, Card::Large);
    assert_eq!((k.upload_pool_mb, k.buffers_ahead, k.send_mb, k.send_card_mb, k.exact_pool_mb), (1024, 4096, 768, 256, 320));
    assert_eq!((k.staging_blocks, k.scratch_mb, k.buffer_pool, k.windows_bar_mb), (8, 1024, true, 0));
    assert!(!k.cold_shaders && !k.tight_blocks && !k.pageable_mirrors && !k.trim_lists && !k.slot_evict);
    assert_eq!((k.targets_percent, k.spare_blocks), (100, 64));
}

#[test]
fn small_textures_lie_close_on_the_cards_that_hold_them_right() {
    assert!(small_placement_on(Card::Small, NVIDIA) && small_placement_on(Card::Middle, NVIDIA));
    assert!(!small_placement_on(Card::Large, NVIDIA));
    for vendor in [0x1002, 0x8086, 0] {
        assert!(!small_placement_on(Card::Small, vendor), "{vendor:#x}");
    }
}

/// Less of either never keeps more of it.
#[test]
fn a_smaller_pc_keeps_no_more() {
    let cards = [Card::Large, Card::Middle, Card::Small];
    for card in cards {
        for (more, less) in [(Ram::Large, Ram::Middle), (Ram::Middle, Ram::Small)] {
            let (m, l) = (Keeps::of(more, card), Keeps::of(less, card));
            assert!(l.upload_pool_mb <= m.upload_pool_mb && l.buffers_ahead <= m.buffers_ahead && l.send_mb <= m.send_mb);
            assert!(l.exact_pool_mb <= m.exact_pool_mb && l.staging_blocks <= m.staging_blocks && l.scratch_mb <= m.scratch_mb);
            assert!(l.staging_blocks >= 1, "uploads go on");
        }
    }
    for ram in [Ram::Large, Ram::Middle, Ram::Small] {
        // Nothing for the PC's sake on a card with no room.
        assert_eq!(Keeps::of(ram, Card::Small).windows_bar_mb, 0);
        assert!(Keeps::of(ram, Card::Small).slot_evict);
        assert!(Keeps::of(ram, Card::Small).places_over_mb < Keeps::of(ram, Card::Large).places_over_mb);
    }
}

#[test]
fn a_pc_stands_in_for_a_smaller_one() {
    // 32 GB with 9 free is 16 GB with none; with 20 free, 4.
    assert_eq!(as_if_free(32 * GIB, 9 * GIB, 16 * GIB), 0);
    assert_eq!(as_if_free(32 * GIB, 20 * GIB, 16 * GIB), 4 * GIB);
    assert_eq!(as_if_free(16 * GIB, 5 * GIB, 32 * GIB), 5 * GIB);
    assert_eq!(as_if_free(16 * GIB, 5 * GIB, 16 * GIB), 5 * GIB);
}

#[test]
fn a_switch_decides_over_the_profile() {
    assert!(on_as("1", false) && on_as("auto", true) && on_as("", true));
    assert!(!on_as("0", true) && !on_as("auto", false));
}

/// A MODEL, not a measurement: what the PC's memory would have to hold, from
/// the sizes a log or a comment measured and the caps of the code.
/// `title`: the title's memory, all of it in use. `mirrors`: the CPU's sides
/// of buffers on the card. `rest`: our heap, the pipelines, the driver.
struct Model {
    title_mb: u64,
    mirrors_mb: u64,
    /// Shared with the card beside what the profile caps and the mirrors.
    other_shared_mb: u64,
    rest_mb: u64,
}

impl Model {
    /// What `k` lets our caches hold, every one full.
    fn caches(&self, k: Keeps) -> u64 {
        2 * k.upload_pool_mb + k.buffers_ahead / 16 * u64::from(!k.pageable_mirrors) + k.send_mb + k.exact_pool_mb
            + 64 * k.staging_blocks as u64
    }

    /// Memory shared with the card: what Windows lets be half of RAM.
    fn shared(&self, k: Keeps) -> u64 {
        self.caches(k) + self.other_shared_mb + if k.pageable_mirrors { 0 } else { self.mirrors_mb }
    }

    /// Everything that wants to lie in memory.
    fn all(&self, k: Keeps) -> u64 {
        self.title_mb + self.caches(k) + self.other_shared_mb + self.mirrors_mb + self.rest_mb
    }
}

/// Series S, logs of 2026-11-29: 2,700 MB of heaps, 3,977 of pages, 251 of
/// audio; mirrors 1,820; 4.8 to 6.7 GB shared with the card at the world's
/// start. Series X: 10,700 and audio; mirrors 2,110 (2026-11-29).
const SERIES_S: Model = Model { title_mb: 6_930, mirrors_mb: 1_820, other_shared_mb: 900, rest_mb: 2_500 };
const SERIES_X: Model = Model { title_mb: 10_950, mirrors_mb: 2_110, other_shared_mb: 900, rest_mb: 3_200 };

#[test]
fn model_the_caps_explain_what_was_measured() {
    let before = Keeps::of(Ram::Large, Card::Large);
    let shared = SERIES_S.shared(before);
    // With every cache full the model says 6.7 GB: the most the logs show.
    assert!((6_400..=7_200).contains(&shared), "{shared}");
    let all = SERIES_X.all(before);
    assert!((19_500..=22_500).contains(&all), "Series X, 21.7 GB measured in memory: {all}");
}

#[test]
fn model_what_a_16_gb_pc_is_asked_for() {
    let small = Keeps::of(Ram::Small, Card::Small);
    let free = 16_249 - 3_000; // (Windows and what else runs.)
    let s = SERIES_S.all(small);
    assert!(s <= free, "Series S: {s} of {free}");
    // Under half of what Windows lets be shared on 16 GB.
    assert!(SERIES_S.shared(small) < 8_192 / 2);
    // Series X does not fit, whatever of ours goes: the title's memory and
    // what the driver holds alone pass it. Windows pages the rest.
    let x = SERIES_X.all(small);
    assert!(x > free + 3_000, "Series X: {x} of {free}");
    assert!(SERIES_X.title_mb + SERIES_X.rest_mb > free);
    // What the caps alone give back.
    let gone = SERIES_S.caches(Keeps::of(Ram::Large, Card::Large)) - SERIES_S.caches(small);
    assert!((3_000..=3_700).contains(&gone), "{gone}");
}

/// 0.1.0 kept 256 MB of exact views on PCs of 32 GiB and less.
#[test]
fn off_keeps_the_exact_views_it_kept() {
    assert_eq!(exact_pool_as(Asked::Off, true, 320), 256);
    assert_eq!(exact_pool_as(Asked::Off, false, 320), 320);
    assert_eq!(exact_pool_as(Asked::Auto, true, 128), 128);
}

/// The PC at its edge gates and frees nothing with the profile off.
#[test]
fn off_knows_no_edge() {
    use crate::memwatch::State;
    assert!(!edge_counts(Asked::Off, State::Edge));
    assert!(edge_counts(Asked::Auto, State::Edge) && edge_counts(Asked::As(16 * GIB, None), State::Edge));
    assert!(!edge_counts(Asked::Auto, State::Short));
}
