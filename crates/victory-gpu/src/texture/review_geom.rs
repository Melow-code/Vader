//! Review of 87ec50c2: with the switch off the old path is the old path.

/// `cfg!(test)` turns the switch on in tests, so no test of this crate ever
/// runs the game's default: here its effect is undone by hand.
#[test]
fn nothing_is_held_back_without_a_note() {
    let texture = 0x7e57_0000_1000usize;
    assert!(!super::host_wrote(texture));
    assert!(!super::copy_holds_back(texture, false) && !super::copy_holds_back(texture, true));
    super::HOST_WRITTEN.lock().unwrap().get_or_insert_with(Default::default).insert(texture);
    assert!(super::copy_holds_back(texture, false) && super::copy_holds_back(texture, true));
    super::forget(texture);
    assert!(!super::copy_holds_back(texture, false));
}
