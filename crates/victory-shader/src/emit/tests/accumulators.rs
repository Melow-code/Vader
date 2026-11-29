//! The modifiers of an accumulator (`v_fmac_f32` in VOP3), by the modules
//! they give: no card needed (`valu_tests` runs them on one).
use super::*;
use crate::native::{ComputeIo, ResourceType, RootParam, UsedResource};

/// A compute program over the table at s0 and the numbers at s1..s3.
fn program(body: &[u32]) -> Vec<u8> {
    let param = |root, sgprs, user_data, slot| RootParam { root, table_offset_dwords: 0, sgprs, base_register: 0, user_data, slot };
    let mut words = vec![
        0xBE86_0300, // s_mov_b32 s6, s0
        0xBE87_0380, // s_mov_b32 s7, 0
        0xF408_0203, // s_load_dwordx4 s[8:11], s[6:7], 0
        0xFA00_0000,
        0x7E02_0201, // v_mov_b32 v1, s1
        0x7E04_0202, // v_mov_b32 v2, s2
        0x7E0A_0203, // v_mov_b32 v5, s3
    ];
    words.extend_from_slice(body);
    words.extend([
        0xE070_0000, // buffer_store_dword v5, off, s[8:11], 0
        0x8002_0500,
        0xBF81_0000,
    ]);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: vec![param(RootType::Table, 1, 0, 0), param(RootType::Constants, 3, 1, 1)],
        used: vec![UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: 0,
            lower_bound: 0,
            stride: 0,
            dwords: 4,
            user_data: 0,
            slot: 0,
        }],
        io: StageIo::Cs(ComputeIo { rsrc2: 4 << 1, threads: [1, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, &native).unwrap();
    lower::lower(&lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: Vec::new(),
        outputs: Vec::new(),
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .unwrap()
    .dxil
}

/// v_fmac_f32 v5, v1, v2 in VOP3 with these modifiers.
fn fmac(abs: u32, neg: u32) -> Vec<u8> {
    program(&[0xD52B_0005 | abs << 8, 0x0002_0501 | neg << 29])
}

/// Each of the accumulator's modifiers is in the translation, and the plain
/// form is the one without.
#[test]
fn a_fused_accumulate_has_its_accumulators_modifiers() {
    let plain = fmac(0, 0);
    assert_eq!(plain, fmac(0, 0));
    let all = [plain, fmac(0, 4), fmac(4, 0), fmac(4, 4)];
    for (i, one) in all.iter().enumerate() {
        for other in &all[..i] {
            assert_ne!(one, other, "modifiers {i} are lost");
        }
    }
    // (Those of the other operands were there before.)
    assert_ne!(fmac(1, 0), fmac(0, 0));
    assert_ne!(fmac(0, 2), fmac(0, 0));
}

/// Review: of the eight times eight modifiers of `v_fmac_f32` no two give the
/// same module (the multiplicands are told apart by their registers).
#[test]
fn review_mandy_no_two_modifiers_are_alike() {
    let all: Vec<Vec<u8>> = (0..64).map(|m| fmac(m & 7, m >> 3)).collect();
    for (i, one) in all.iter().enumerate() {
        for (j, other) in all[..i].iter().enumerate() {
            assert_ne!(one, other, "modifiers {i} and {j}");
        }
    }
}
