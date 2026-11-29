//! Review of 87ec50c2: with the switch off the old path is the old path.

/// Nothing is held back of a texture no copy was noted for, as in the game.
#[test]
fn nothing_is_held_back_without_a_note() {
    let texture = 0x7e57_0000_1000usize;
    assert!(!super::host_wrote(texture));
    assert!(!super::copy_holds_back(texture, false) && !super::copy_holds_back(texture, true));
    super::host_write(texture).recorded.store(true, std::sync::atomic::Ordering::Release);
    assert!(super::copy_holds_back(texture, false) && super::copy_holds_back(texture, true));
    super::forget(texture);
    assert!(!super::copy_holds_back(texture, false));
}
