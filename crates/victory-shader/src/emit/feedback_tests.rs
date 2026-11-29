//! The early depth test of pixel programs that mark the texture slots they
//! read ([`super::feedback_slot`]): asked for exactly where it gives what
//! the late one does.

use super::container::SigElement;
use super::shader::FEEDBACK_HERE;
use super::*;
use crate::native::{NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};

/// A texel of the table's texture into v2 to v5.
const LOAD: [u32; 8] = [
    0xBE82_0300, // s_mov_b32 s2, s0
    0xBE83_0380, // s_mov_b32 s3, 0
    0xF40C_0201,
    0xFA00_0000, // s_load_dwordx8 s[8:15], s[2:3], 0
    0x7E00_0280, // v_mov_b32 v0, 0
    0x7E02_0280, // v_mov_b32 v1, 0
    0xF000_0F08,
    0x0002_0200, // image_load v[2:5], v[0:1], s[8:15] dmask:0xf 2D
];
/// The texel into the table's unordered view.
const STORE: [u32; 4] = [
    0xF40C_0401,
    0xFA00_0020, // s_load_dwordx8 s[16:23], s[2:3], 0x20
    0xF020_0F08,
    0x0004_0200, // image_store v[2:5], v[0:1], s[16:23] dmask:0xf 2D
];
/// Lanes whose red is not above 0 are killed.
const KILL: [u32; 1] = [0x7C22_0480]; // v_cmpx_lt_f32 0, v2
/// Red as the depth.
const DEPTH: [u32; 2] = [0xF800_0081, 0x0000_0002]; // exp mrtz v2, off, off, off
const END: [u32; 3] = [
    0xF800_180F,
    0x0504_0302, // exp mrt0 v2, v3, v4, v5 done vm
    0xBF81_0000,
];

fn element(name: &str, kind: u8, row: Option<u8>, cols: u8) -> SigElement {
    SigElement {
        name: name.into(),
        index: 0,
        kind,
        comp: 9,
        interp: 0,
        row: row.map(Into::into),
        col: 0,
        cols,
        usage: (1 << cols) - 1,
        half: false,
    }
}

/// The DXIL of a pixel program, with the marks in heap slot `marks`.
fn pixel(words: &[&[u32]], depth: bool, marks: Option<u32>) -> Vec<u8> {
    let used = |kind, table_offset_dwords| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords,
        lower_bound: 0,
        stride: 0,
        dwords: 8,
        user_data: 0,
        slot: 0,
    };
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 8,
        layout: vec![RootParam {
            root: RootType::Table,
            table_offset_dwords: 0,
            sgprs: 1,
            base_register: 0,
            user_data: 0,
            slot: 0,
        }],
        used: vec![used(ResourceType::Srv, 0), used(ResourceType::Uav, 8)],
        io: StageIo::Ps {
            inputs: vec![],
            input_addr: 0,
            db_shader_control: u32::from(depth),
            patches: vec![],
        },
        code: words.concat().iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let mut outputs = vec![element("SV_Target", 16, Some(0), 4)];
    if depth {
        outputs.push(element("SV_Depth", 17, None, 1));
    }
    let osg1 = container::signature(&outputs, false);
    let bytes = crate::dxbc::build(&[(FourCC::OSG1, &osg1)]);
    let c = Container::parse(&bytes).unwrap();
    let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    FEEDBACK_HERE.set(marks);
    let out = emit(&c, &native, &p, &st, &io, &res);
    FEEDBACK_HERE.set(None);
    let out = out.unwrap();
    #[cfg(windows)]
    if let Ok(mut v) =
        super::validator::Validator::load(super::validator::Validator::default_path().as_deref())
    {
        v.validate(&mut out.dxil.clone()).unwrap();
    }
    out.dxil
}

/// `f` under [`late_depth`].
fn late<T>(f: impl FnOnce() -> T) -> T {
    let _late = late_depth();
    f()
}

/// Whether the marks bring the early test: that alone is what
/// [`late_depth`] takes away.
fn early(words: &[&[u32]], depth: bool) -> bool {
    let marked = pixel(words, depth, Some(999_999));
    assert_ne!(marked, pixel(words, depth, None), "it marks");
    marked != late(|| pixel(words, depth, Some(999_999)))
}

#[test]
fn a_program_that_only_marks_is_tested_for_depth_early() {
    assert!(early(&[&LOAD, &END], false));
}

#[test]
fn a_program_whose_own_effect_the_late_test_decides_keeps_it() {
    assert!(!early(&[&LOAD, &STORE, &END], false), "another unordered view");
    assert!(!early(&[&LOAD, &KILL, &END], false), "a discard");
    assert!(!early(&[&LOAD, &DEPTH, &END], true), "a depth output");
}

#[test]
fn without_feedback_the_depth_test_is_left_as_it_was() {
    for words in [&[&LOAD[..], &END] as &[&[u32]], &[&LOAD, &STORE, &END], &[&LOAD, &KILL, &END]] {
        let off = pixel(words, false, None);
        assert_eq!(off, late(|| pixel(words, false, None)));
        assert!(!is_late_depth(), "over");
        let _ = pixel(words, false, Some(999_999));
        assert_eq!(off, pixel(words, false, None));
    }
}
