//! Review of work/vader-base2: a pixel program linked against a mesh program
//! (`VICTORY_MESH_LINK=1`) for draws under the sample mask.
use super::review_geom::{asks, white};
use super::*;

/// The signature the translation was given, by its DXIL.
fn takes_position(dxil: &[u8]) -> bool {
    let c = Container::parse(dxil).unwrap();
    signature(c.part(FourCC::ISG1).unwrap().data).unwrap().iter().any(|e| e.kind == 3)
}

/// It keeps the mask's test and the position that test reads; and linking
/// leaves nothing behind for the thread's next programs.
#[test]
fn a_linked_pixel_program_is_masked_too() {
    let plain = white().unwrap();
    let masked = with_pixel_mask(white).unwrap();
    let linked = super::super::mesh_link::scoped(Vec::new(), white).unwrap();
    assert!(!asks(&linked) && !takes_position(&linked.dxil), "unmasked: nothing read is left");
    let both = with_pixel_mask(|| super::super::mesh_link::scoped(Vec::new(), white)).unwrap();
    assert!(asks(&both) && takes_position(&both.dxil));
    assert_eq!(
        both.user_data.iter().map(|u| (u.index, u.slot, u.root, u.dword)).collect::<Vec<_>>(),
        masked.user_data.iter().map(|u| (u.index, u.slot, u.root, u.dword)).collect::<Vec<_>>(),
        "the root signature is made from the masked one's, which is not linked"
    );
    assert_eq!(white().unwrap().dxil, plain.dxil);
}
