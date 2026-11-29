//! Review of work/neo-memory: the marks bindless usage feedback adds, in
//! every stage that is translated, and the four forms of a pixel program
//! (plain, sample-masked, with the late depth test, both).
use super::super::shader::FEEDBACK_HERE;
use super::*;
use crate::native::{ComputeIo, MeshIo, ResourceType, RootParam, UsedResource};
use crate::RootType;

const MARKS: u32 = 999_999;

/// `f` with the marks in heap slot `slot`; none after it, panic or not.
fn marked<T>(slot: Option<u32>, f: impl FnOnce() -> T) -> T {
    struct Undo;
    impl Drop for Undo {
        fn drop(&mut self) {
            FEEDBACK_HERE.set(None);
        }
    }
    FEEDBACK_HERE.set(slot);
    let _undo = Undo;
    f()
}

fn table() -> Vec<RootParam> {
    vec![RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 0, slot: 0 }]
}

fn used(kind: ResourceType, at: u32) -> UsedResource {
    UsedResource {
        kind,
        root: RootType::Table,
        table_offset_dwords: at,
        lower_bound: 0,
        stride: 0,
        dwords: 8,
        user_data: 0,
        slot: 0,
    }
}

fn element(name: &str, kind: u8, row: u32, cols: u8) -> SigElement {
    SigElement {
        name: name.into(),
        index: 0,
        kind,
        comp: 9,
        interp: 0,
        row: Some(row),
        col: 0,
        cols,
        usage: (1 << cols) - 1,
        half: false,
    }
}

/// The table at s0 in s[2:3].
const TABLE: [u32; 2] = [0xBE82_0300, 0xBE83_0380];
/// (What a hardware stage with other system registers than a pixel
/// program's has in s0 is its own: the programs below name s0 all the same,
/// the user data of every stage here.)
fn load(entry: u32) -> Vec<u32> {
    vec![
        0xF40C_0201,
        0xFA00_0000 | (entry * 32), // s_load_dwordx8 s[8:15], s[2:3], entry
        0xF000_0F08,
        0x0002_0200, // image_load v[2:5], v[0:1], s[8:15] dmask:0xf 2D
    ]
}
const ZERO: [u32; 2] = [0x7E00_0280, 0x7E02_0280]; // v0, v1 = 0
const KILL: u32 = 0x7C22_0480; // v_cmpx_lt_f32 0, v2
const STORE: [u32; 4] = [0xF40C_0401, 0xFA00_0020, 0xF020_0F08, 0x0004_0200];
const MRT0: [u32; 3] = [0xF800_180F, 0x0504_0302, 0xBF81_0000];

fn emitted(native: &NativeProgram, parts: &[(FourCC, Vec<u8>)]) -> HostShader {
    let parts: Vec<(FourCC, &[u8])> = parts.iter().map(|(k, v)| (*k, &v[..])).collect();
    let bytes = crate::dxbc::build(&parts);
    let c = Container::parse(&bytes).unwrap();
    let p = ir::build(&native.patched_code(), native.wave64, native.vgprs).unwrap();
    let st = structure::structure(&p).unwrap();
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
    let io = io::raise(&p, native).unwrap();
    let out = emit(&c, native, &p, &st, &io, &res).unwrap();
    validated(&out.dxil);
    out
}

fn validated(dxil: &[u8]) {
    let _ = dxil;
    #[cfg(windows)]
    match super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
        Ok(mut v) => v.validate(&mut dxil.to_vec()).unwrap_or_else(|e| panic!("the validator refuses it: {e}")),
        Err(_) => eprintln!("REVIEW-SKIP: no dxil.dll"),
    }
}

fn pixel_as(body: &[u32], wave64: bool, control: u32) -> HostShader {
    let mut words = [&TABLE[..], &ZERO[..]].concat();
    words.extend_from_slice(body);
    words.extend_from_slice(&MRT0);
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64,
        vgprs: 8,
        layout: table(),
        used: vec![used(ResourceType::Srv, 0), used(ResourceType::Uav, 8)],
        io: StageIo::Ps { inputs: vec![], input_addr: 0, db_shader_control: control, patches: vec![] },
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let osg1 = container::signature(&[element("SV_Target", 16, 0, 4)], false);
    emitted(&native, &[(FourCC::OSG1, osg1)])
}

fn pixel(body: &[u32]) -> Vec<u8> {
    pixel_as(body, false, 0).dxil
}

fn late<T>(f: impl FnOnce() -> T) -> T {
    let _late = late_depth();
    f()
}

/// The early test is what [`late_depth`] takes away, and nothing else.
fn early(body: &[u32]) -> bool {
    marked(Some(MARKS), || pixel(body) != late(|| pixel(body)))
}

/// Compute, in waves of 32 and 64, on hosts with waves of 32 (NVIDIA) and
/// 64: marks change the module, are the same each time, are gone after.
#[test]
fn compute_programs_mark_in_either_wave_on_either_host() {
    for wave64 in [false, true] {
        for host_wave in [32, 64] {
            super::super::lower::TEST_HOST_WAVE.set(Some(host_wave));
            let one = || {
                let mut words = [&TABLE[..], &ZERO[..]].concat();
                words.extend(load(0));
                words.extend(STORE);
                words.push(0xBF81_0000);
                let native = NativeProgram {
                    stage: HwStage::Cs,
                    wave64,
                    vgprs: 8,
                    layout: table(),
                    used: vec![used(ResourceType::Srv, 0), used(ResourceType::Uav, 8)],
                    io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1, threads: [64, 1, 1] }),
                    code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
                };
                emitted(&native, &[]).dxil
            };
            let off = one();
            let on = marked(Some(MARKS), one);
            assert_ne!(off, on, "wave64 {wave64}, host {host_wave}");
            assert_eq!(on, marked(Some(MARKS), one));
            assert_eq!(off, one());
            // Another slot, another program: the cache keys on it.
            assert_ne!(on, marked(Some(MARKS - 1), one));
            // The late form is the pixel programs' alone.
            assert_eq!(on, marked(Some(MARKS), || late(one)));
            super::super::lower::TEST_HOST_WAVE.set(None);
        }
    }
}

/// Pixel programs of wave64 as of wave32.
#[test]
fn pixel_programs_mark_in_either_wave() {
    for wave64 in [false, true] {
        let off = pixel_as(&load(0), wave64, 0);
        let on = marked(Some(MARKS), || pixel_as(&load(0), wave64, 0));
        assert_ne!(off.dxil, on.dxil);
        assert_eq!((&off.root_srvs, &off.root_uavs, &off.root_cbvs), (&on.root_srvs, &on.root_uavs, &on.root_cbvs));
        assert_eq!(off.user_data, on.user_data);
    }
}

/// A mesh program that reads a texture: a stage other than pixel and compute
/// that writes through a view picked from the heap.
#[test]
fn mesh_programs_mark() {
    let one = || {
        // (User data starts at s8 there: s_mov_b32 s2, s8.)
        let mut words = [&[0xBE82_0308, TABLE[1]], &ZERO[..]].concat();
        words.extend(load(0));
        words.extend([
            0x7E0C_02F0u32, // v_mov_b32 v6, 0.5
            0x7E0E_02F2,    // v_mov_b32 v7, 1.0
            0x7E12_02FF,    // v_mov_b32 v9, prim
            TRIANGLE,
            0xF800_0941, // exp prim v9 done
            0x0000_0009,
            0xF800_08CF, // exp pos0 v2, v3, v6, v7 done
            0x0706_0302,
            0xBF81_0000,
        ]);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: false,
            vgprs: 12,
            layout: table(),
            used: vec![used(ResourceType::Srv, 0)],
            io: StageIo::Ms(MeshIo {
                outputs: vec![],
                clip_cntl: 0,
                threads: 32,
                max_vertices: 32,
                max_primitives: 32,
                topology: 2,
                lds_bytes: 0,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let osg1 = container::signature(&[element("SV_Position", 3, 0, 4)], false);
        emitted(&native, &[(FourCC::OSG1, osg1)]).dxil
    };
    let off = one();
    let on = marked(Some(MARKS), one);
    assert_ne!(off, on);
    assert_eq!(on, marked(Some(MARKS), || late(one)), "no pixel program");
    assert_eq!(off, one());
}

/// A vertex program that reads a texture.
#[test]
fn vertex_programs_mark() {
    let one = || {
        let mut words = [&TABLE[..], &ZERO[..]].concat();
        words.extend(load(0));
        words.extend([
            0xF800_08CFu32, // exp pos0 v2, v3, v4, v5 done
            0x0504_0302,
            0xBF81_0000,
        ]);
        let native = NativeProgram {
            stage: HwStage::Vs,
            wave64: false,
            vgprs: 12,
            layout: table(),
            used: vec![used(ResourceType::Srv, 0)],
            io: StageIo::Vs { inputs: vec![], outputs: vec![] },
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let isg1 = container::signature(&[], true);
        let osg1 = container::signature(&[element("SV_Position", 3, 0, 4)], false);
        emitted(&native, &[(FourCC::ISG1, isg1), (FourCC::OSG1, osg1)]).dxil
    };
    let off = one();
    let on = marked(Some(MARKS), one);
    assert_ne!(off, on);
    assert_eq!(off, one());
}

/// The merge: a sample-masked program discards, so with the marks it keeps
/// the late test, whatever pipeline it is for; its late form is itself.
#[test]
fn a_masked_program_is_never_given_the_early_test() {
    let body = load(0);
    assert!(early(&body), "the plain one is");
    marked(Some(MARKS), || {
        let masked = with_pixel_mask(|| pixel(&body));
        assert_eq!(masked, late(|| with_pixel_mask(|| pixel(&body))));
        assert_eq!(masked, with_pixel_mask(|| late(|| pixel(&body))));
        assert_ne!(masked, pixel(&body));
        assert_ne!(masked, late(|| pixel(&body)));
    });
    // Without the marks `late` is nothing, masked or not.
    let plain = pixel(&body);
    assert_eq!(plain, late(|| pixel(&body)));
    assert_eq!(with_pixel_mask(|| pixel(&body)), late(|| with_pixel_mask(|| pixel(&body))));
    assert_eq!(plain, pixel(&body));
}

/// What else keeps the late test, and several textures do not.
#[test]
fn the_early_test_is_asked_for_exactly_where_nothing_else_is_written() {
    let body = load(0);
    assert!(early(&[load(0), load(2)].concat()));
    assert!(!early(&[&body[..], &[KILL]].concat()));
    assert!(!early(&[&body[..], &STORE[..]].concat()));
    // Nothing read through the heap: nothing marked, as without the switch.
    let none: [u32; 3] = [0x7E04_02F2, 0x7E06_02F2, 0x7E08_02F2];
    let white = pixel(&none);
    assert!(!early(&none));
    let on = marked(Some(MARKS), || pixel(&none));
    assert_eq!(white, on, "a program that reads no texture is the same with the switch");
}

/// The late form ends with a panic of the translation, and nests.
#[test]
fn the_late_form_ends_with_a_panic_and_is_the_threads_own() {
    std::thread::spawn(|| {
        let r = std::panic::catch_unwind(|| late(|| panic!("on purpose")));
        assert!(r.is_err() && !is_late_depth());
        let _outer = late_depth();
        drop(late_depth());
        assert!(is_late_depth(), "the inner one ended, the outer one has not");
        assert!(!std::thread::spawn(is_late_depth).join().unwrap());
    })
    .join()
    .unwrap();
}

/// On the cards (hardware and WARP): what the marks say is exactly what was
/// read, with a mark at every bit of a dword, taken one after the other by
/// one lane, so that the dword passes through the bit patterns of NaNs (the
/// marks are loaded as a float before they are tested), and by all lanes of
/// many groups at once.
#[cfg(windows)]
#[test]
fn the_card_marks_every_slot_it_reads_and_no_other() {
    use super::super::host::{Dispatch, Host, Root, View};
    const FEEDBACK: u32 = 70;
    // Exponent bits first, then a low mantissa bit, then the quiet bit.
    let order: Vec<u32> = (23..31).chain([0, 22, 31, 5, 40, 63, 32]).collect();
    let mut words = [&TABLE[..], &ZERO[..]].concat();
    for &entry in &order {
        words.extend(load(entry));
    }
    // (The last read goes into the unordered view at entry 66.)
    words.extend([0xF40C_0401, 0xFA00_0000 | (66 * 32), 0xF020_0F08, 0x0004_0200, 0xBF81_0000]);
    let native = NativeProgram {
        stage: HwStage::Cs,
        wave64: false,
        vgprs: 8,
        layout: table(),
        used: vec![used(ResourceType::Srv, 0), used(ResourceType::Uav, 66 * 8)],
        io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1, threads: [1, 1, 1] }),
        code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
    };
    let shader = marked(Some(FEEDBACK), || emitted(&native, &[]));
    let texel = [[4.0, 3.0, 2.0, 1.0]];
    let mut views: Vec<View> = (0..66).map(|_| View::Texture(1, 1, &texel)).collect();
    views.push(View::TextureUav(1, 1));
    views.extend((67..70).map(|_| View::RawUav(4)));
    views.push(View::RawUav(1 << 17));
    let _one = super::super::valu_tests::ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let mut want = vec![0u32; 1 << 17];
    for &entry in &order {
        want[entry as usize / 32] |= 1 << (entry % 32);
    }
    let mut ran = 0;
    for (label, warp) in [("hardware", false), ("warp", true)] {
        let Ok(host) = Host::new(warp) else { continue };
        let (root, pso) = host.compute_pipeline(&shader).unwrap_or_else(|e| panic!("{label}: {e}"));
        for groups in [1, 512] {
            let uavs = host
                .dispatch(&root, &pso, &Dispatch { roots: vec![(0, Root::Constants(vec![0; shader.user_data_dwords() as usize]))], views: &views, samplers: &[], groups: [groups, 1, 1] })
                .unwrap_or_else(|e| panic!("{label}: {e}"));
            let marks = uavs.last().unwrap();
            let got = set_bits(marks);
            assert_eq!(got, set_bits(&want), "{label}, {groups} groups");
        }
        ran += 1;
    }
    eprintln!("REVIEW: marks read back on {ran} cards");
}

#[cfg(windows)]
fn set_bits(words: &[u32]) -> Vec<u32> {
    (0..words.len() as u32 * 32).filter(|b| words[*b as usize / 32] >> (b % 32) & 1 == 1).collect()
}

/// A texture's descriptor load is marked beside the read itself (the sizes it
/// could tell are made for every load, and cleaned up, but not the mark): two
/// marks for one read, one of them whether or not the read runs, and the block
/// the first one ends makes the read's handle anew.
#[test]
#[ignore = "finding (cost): Lower::descriptor_data marks a load whose dwords nothing reads"]
fn a_read_is_marked_once() {
    use crate::resource::tests::WATERFALL_INDEXED_WAVE32;
    let handles = |marks| {
        let param = |user_data: u8| RootParam { user_data, slot: user_data, ..table()[0] };
        let range = |kind, at, dwords, stride, user_data| UsedResource { dwords, stride, user_data, slot: user_data, ..used(kind, at) };
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 32,
            layout: vec![param(0), param(1)],
            used: vec![
                range(ResourceType::Srv, 0, 8, 0, 0),
                range(ResourceType::Uav, 16, 4, 0, 0),
                range(ResourceType::Sampler, 0, 4, 0, 1),
            ],
            io: StageIo::Cs(ComputeIo { rsrc2: 2 << 1, threads: [32, 1, 1] }),
            code: WATERFALL_INDEXED_WAVE32.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, false, 32).unwrap();
        let st = structure::structure(&p).unwrap();
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).unwrap();
        let io = io::raise(&p, &native).unwrap();
        let parts = super::super::lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: vec![],
            outputs: vec![],
            prims: vec![],
            mesh_stride: 0,
        };
        marked(marks, || super::super::lower::lower(&parts).unwrap().nonuniform_handles)
    };
    assert_eq!(handles(Some(MARKS)), handles(None));
}
