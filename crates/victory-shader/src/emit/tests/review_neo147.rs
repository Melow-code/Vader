//! Review of work/vader-neo147: the loop cap of the environment BRDF table's
//! programs ([`long_loops`]), from a whole console container on.
use std::cell::RefCell;

use super::super::container::{self, SigElement};
use super::super::{HostShader, ShaderError, link_pixel, translate, with_pixel_mask};
use super::*;
use crate::FourCC;
use crate::native::tests::{fssm, part, xbch};

/// Two loops of 3,000 iterations, one after the other.
const LOOPS: [u32; 15] = [
    0xBE84_0380, // s_mov_b32 s4, 0
    0x8004_8104, // L1: s_add_u32 s4, s4, 1
    0xBF0A_FF04, 3000, // s_cmp_lt_u32 s4, 3000
    0xBF85_FFFC, // s_cbranch_scc1 L1
    0xBE85_0380, // s_mov_b32 s5, 0
    0x8005_8105, // L2: s_add_u32 s5, s5, 1
    0xBF0A_FF05, 3000, // s_cmp_lt_u32 s5, 3000
    0xBF85_FFFC, // s_cbranch_scc1 L2
    0x7E00_0C04, // v_cvt_f32_u32 v0, s4
    0x7E02_0C05, // v_cvt_f32_u32 v1, s5
    0xF800_180F, 0x0100_0100, // exp mrt0 v0, v1, v0, v1 done vm
    0xBF81_0000,
];

fn console(stage: HwStage, words: &[u32], output: &str, kind: u8) -> Vec<u8> {
    let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let dxil = part(&[(0x0d, &xbch(&fssm(&[(stage, &code)])))]);
    let target = SigElement {
        name: output.into(),
        index: 0,
        kind,
        comp: 9,
        interp: 0,
        row: Some(0),
        col: 0,
        cols: 4,
        usage: 15,
        half: false,
    };
    let isg1 = container::signature(&[], true);
    let osg1 = container::signature(&[target], false);
    crate::dxbc::build(&[(FourCC::ISG1, &isg1), (FourCC::OSG1, &osg1), (FourCC::DXIL, &dxil)])
}

fn pixel() -> Vec<u8> {
    console(HwStage::Ps, &LOOPS, "SV_Target", 16)
}

thread_local! {
    static COMPARED: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
}

/// What the translation `f` makes compares with: its loops' own 3,000 and the export's infinity and the sample mask's 0 left out.
fn caps(f: impl FnOnce() -> Result<HostShader, ShaderError>) -> (Vec<i64>, Vec<u8>) {
    tests::INSPECT_OFFSETS.set(Some(|m| COMPARED.set(m.compared_with())));
    let dxil = f().expect("it translates").dxil;
    assert!(tests::INSPECT_OFFSETS.get().is_none());
    (COMPARED.take().into_iter().filter(|&n| n != 3000 && (1..1 << 20).contains(&n)).collect(), dxil)
}

const OTHER: &str = "0123456789abcdef";
/// A hash past a listed one's 16 digits, and one a digit off.
const NEAR: &str = "a467d848ace5810e";

#[test]
fn a_listed_pixel_programs_loops_run_4096_and_no_others_do() {
    if std::env::var_os("VICTORY_LONG_LOOPS").is_some() {
        return;
    }
    let c = pixel();
    for listed in LONG_LOOP_PROGRAMS {
        let (long, dxil) = caps(|| with_program(listed, || translate(&c)));
        assert_eq!(long, [4096, 4096], "{listed}");
        // Each of the form's ways: the linked program, under the sample mask, both.
        assert_eq!(caps(|| with_program(listed, || link_pixel(&c))).0, [4096, 4096], "{listed}");
        assert_eq!(caps(|| with_program(listed, || with_pixel_mask(|| translate(&c)))).0, [4096, 4096], "{listed}");
        for other in [OTHER, NEAR, ""] {
            let (short, plain) = caps(|| with_program(other, || translate(&c)));
            assert_eq!(short, [128, 128], "{other}");
            assert_ne!(plain, dxil);
        }
    }
    // Outside of any program, and after one: the name does not stay.
    assert_eq!(caps(|| translate(&c)).0, [128, 128]);
    // Another thread's program is not this one's.
    with_program(LONG_LOOP_PROGRAMS[0], || {
        std::thread::spawn(|| assert_eq!(caps(|| translate(&pixel())).0, [128, 128])).join().unwrap();
    });
}

/// The name makes no other stage's loops longer (a vertex program's stay at 256).
#[test]
fn a_listed_vertex_program_keeps_its_cap() {
    if std::env::var_os("VICTORY_LONG_LOOPS").is_some() {
        return;
    }
    let mut words = LOOPS;
    words[12] = 0xF800_08CF; // exp pos0 done
    let c = console(HwStage::Vs, &words, "SV_Position", 1);
    let (named, a) = caps(|| with_program(LONG_LOOP_PROGRAMS[0], || translate(&c)));
    let (plain, b) = caps(|| with_program(OTHER, || translate(&c)));
    assert_eq!((named, plain), (vec![256, 256], vec![256, 256]));
    assert_eq!(a, b);
}

/// `VICTORY_LONG_LOOPS`: `0` or empty none, a list its own programs alone.
#[test]
fn the_switch_names_the_programs() {
    const CHILD: &str = "REVIEW_NEO147_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let c = pixel();
        for hash in LONG_LOOP_PROGRAMS.iter().copied().chain([OTHER]) {
            println!("\ncap={}", caps(|| with_program(hash, || translate(&c))).0[0]);
        }
        return;
    }
    for (value, expected) in [
        (None, [4096, 4096, 4096, 128]),
        (Some("0"), [128; 4]),
        (Some(""), [128; 4]),
        (Some("0123456789ABCDEF"), [128, 128, 128, 4096]),
        (Some(" 8992ac65c3b6b5eb , 0123456789abcdef"), [128, 4096, 128, 4096]),
    ] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child.args(["review_neo147::the_switch_names_the_programs", "--nocapture", "--test-threads=1"]);
        child.env(CHILD, "1").env_remove("VICTORY_LONG_LOOPS");
        if let Some(v) = value {
            child.env("VICTORY_LONG_LOOPS", v);
        }
        let out = child.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let got: Vec<i64> = String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .filter_map(|l| l.strip_prefix("cap=").map(|n| n.trim().parse().unwrap()))
            .collect();
        assert_eq!(got, expected, "{value:?}");
    }
}

/// The container `victory-gpu`'s review test holds (`shader_cache/review_neo147.rs`).
#[test]
#[ignore]
fn print_the_container() {
    let c = pixel();
    println!("{}", c.iter().map(|b| format!("{b:02x}")).collect::<String>());
}
