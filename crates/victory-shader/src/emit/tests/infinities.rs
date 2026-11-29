//! The scrub of the colours a pixel program writes (`VICTORY_NAN_SCRUB`).
use super::*;

fn white(scrub: bool, hold: bool) -> Vec<u8> {
    let was = lower::TEST_NAN_SCRUB.replace(Some((scrub, hold)));
    let shader = review_geom::white();
    lower::TEST_NAN_SCRUB.set(was);
    shader.unwrap().dxil
}

/// Off, the infinity's switch changes nothing (the translations cached
/// without it are the same); with the scrub each is another module.
#[test]
fn the_infinitys_switch_changes_the_scrub_alone() {
    assert_eq!(white(false, true), white(false, false));
    assert_ne!(white(true, false), white(false, false));
    assert_ne!(white(true, true), white(true, false));
    assert_ne!(white(true, true), white(false, false));
}
