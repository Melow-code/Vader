//! Review of 35dda373: the second translation of a pixel program, and what
//! it must not leave behind.
use super::*;

/// White to mrt0.
const WHITE: [u32; 7] = [
    0x7E00_02F2, 0x7E02_02F2, 0x7E04_02F2, 0x7E06_02F2, 0xF800_180F, 0x0302_0100, 0xBF81_0000,
];

pub(super) fn white() -> Result<HostShader, ShaderError> {
    let out = SigElement {
        name: "SV_Target".into(), index: 0, kind: 16, comp: 9, interp: 0,
        row: Some(0), col: 0, cols: 4, usage: 15, half: false,
    };
    let native = emit_native(&WHITE, 1 << 1);
    let isg1 = container::signature(&[], true);
    let osg1 = container::signature(std::slice::from_ref(&out), false);
    let bytes = crate::dxbc::build(&[(FourCC::ISG1, &isg1), (FourCC::OSG1, &osg1)]);
    let c = Container::parse(&bytes).unwrap();
    let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    emit(&c, &native, &p, &st, &io, &res)
}

pub(super) fn asks(s: &HostShader) -> bool {
    s.user_data.iter().any(|u| u.root == RootType::Other(USER_PIXEL_MASK))
}

/// The plain translation is the same bytes before and after a masked one,
/// nested ones end where they began, and an error ends one too.
#[test]
fn a_masked_translation_leaves_the_plain_one_as_it_was() {
    let before = white().unwrap();
    assert!(!asks(&before));
    let masked = with_pixel_mask(white).unwrap();
    assert!(asks(&masked));
    assert_ne!(masked.dxil, before.dxil);
    assert_eq!(white().unwrap().dxil, before.dxil);
    with_pixel_mask(|| {
        let _ = with_pixel_mask(|| Err::<(), ()>(()));
        assert!(asks(&white().unwrap()));
    });
    assert_eq!(white().unwrap().dxil, before.dxil);
    // Other threads translate plain ones meanwhile.
    with_pixel_mask(|| {
        let there = std::thread::spawn(|| white().unwrap().dxil).join().unwrap();
        assert_eq!(there, before.dxil);
    });
}

/// A masked translation that panics (the pipeline workers catch those and
/// go on) does not make the thread's next plain one masked.
#[test]
fn a_masked_translation_that_panics_leaves_the_thread_plain() {
    std::thread::spawn(|| {
        let before = white().unwrap();
        let caught = std::panic::catch_unwind(|| with_pixel_mask(|| panic!("on purpose")));
        assert!(caught.is_err());
        let after = white().unwrap();
        assert!(!asks(&after), "the thread translates every pixel program masked from here on");
        assert_eq!(after.dxil, before.dxil);
    })
    .join()
    .unwrap();
}
