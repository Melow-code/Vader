//! What a program is told of a view that shows nothing, by the modules it
//! gives: no card needed (`size_tests` runs it on one).
use super::*;
use crate::native::{ComputeIo, ResourceType, RootParam, UsedResource};

/// Reads the size of entry 1 of the view heap from its descriptor's dwords
/// and stores width and height.
fn size_program() -> Vec<u8> {
    const WORDS: &[u32] = &[
        0xBE82_0300, // s_mov_b32 s2, s0
        0xBE83_0380, // s_mov_b32 s3, 0
        0xF408_0501, // s_load_dwordx4 s[20:23], s[2:3], 64
        0xFA00_0040,
        0xBE86_0301, // s_mov_b32 s6, s1
        0xBE87_0380, // s_mov_b32 s7, 0
        0xBE8C_03A0, // s_mov_b32 s12, 32
        0xF40C_0203, // s_load_dwordx8 s[8:15], s[6:7], s12
        0x1800_0000,
        0x9004_9E09, // s_lshr_b32 s4, s9, 30
        0x8F05_820A, // s_lshl_b32 s5, s10, 2
        0x8804_0504, // s_or_b32 s4, s4, s5
        0x8704_FF04, // s_and_b32 s4, s4, 0xffff
        0x0000_FFFF,
        0x9385_FF0A, // s_bfe_u32 s5, s10, 0x10000e
        0x0010_000E,
        0x8104_8104, // s_add_i32 s4, s4, 1
        0x8105_8105, // s_add_i32 s5, s5, 1
        0x7E08_0204, // v_mov_b32 v4, s4
        0x7E0A_0205, // v_mov_b32 v5, s5
        0xE070_0000, // buffer_store_dword v4, off, s[20:23], 0
        0x8005_0400,
        0xE070_0004, // buffer_store_dword v5, off, s[20:23], 0 offset:4
        0x8005_0500,
        0xBF81_0000, // s_endpgm
    ];
    let param = |root, user_data| RootParam { root, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data, slot: 0 };
    let range = |kind, table_offset_dwords, dwords| UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords,
        lower_bound: 0,
        stride: 0,
        dwords,
        user_data: 0,
        slot: 0,
    };
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 32,
        layout: vec![param(RootType::Table, 0), param(RootType::ResourceHeap, 1)],
        used: vec![range(ResourceType::Srv, 0, 8), range(ResourceType::Uav, 16, 4)],
        io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1, threads: [1, 1, 1] }),
        code: WORDS.iter().flat_map(|w| w.to_le_bytes()).collect(),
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

/// The floor under a view's counts is in the translation, and
/// `VICTORY_NULL_VIEW_SIZE=0` leaves it out.
#[test]
fn a_views_counts_have_a_floor_of_one() {
    let with = |on| {
        let was = lower::TEST_NULL_VIEW_SIZE.replace(Some(on));
        let dxil = size_program();
        lower::TEST_NULL_VIEW_SIZE.set(was);
        dxil
    };
    let (floor, plain) = (with(true), with(false));
    assert_ne!(floor, plain, "a null view's counts less one fill every bit");
    assert_eq!(with(true), floor);
    assert_eq!(with(false), plain);
}
