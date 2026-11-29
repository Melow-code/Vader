//! Folded programs whose values had no form: carry-ins joined by paths, constant masks, SCC of
//! mask operations, what a write under EXEC keeps. Translated on any host; on Windows run on the
//! card too, against the console's results lane by lane.

use super::{HostShader, lower};
use crate::fold::{Asm, Src, int, sgpr, vgpr};
use crate::gfx10::{self, Encoding};
use crate::native::{
    ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource,
};
use crate::{io, resource, structure};

const VCC: u8 = 106;
const EXEC: u8 = 126;
const OUT: usize = 4;

fn op(e: Encoding, name: &str) -> u32 {
    u32::from(gfx10::opcode(e, name).unwrap_or_else(|| panic!("no opcode {name}")))
}

/// Console code: `a`'s words, with numbered labels for branches.
#[derive(Default)]
struct Code {
    a: Asm,
    labels: std::collections::HashMap<u32, usize>,
    jumps: Vec<(usize, u32)>,
}

impl Code {
    fn vop2(&mut self, name: &str, d: u8, s: Src, b: u8) {
        let Src::Code(c) = s else { panic!("a literal") };
        self.a.words.push(op(Encoding::Vop2, name) << 25 | u32::from(d) << 17 | u32::from(b) << 9 | u32::from(c));
    }
    fn label(&mut self, l: u32) {
        self.labels.insert(l, self.a.words.len());
    }
    fn branch(&mut self, name: &str, to: u32) {
        self.jumps.push((self.a.words.len(), to));
        self.a.sopp(name, 0);
    }
    fn vmov(&mut self, d: u8, s: Src) {
        self.a.vop1("v_mov_b32", d, s);
    }
    /// `v[d] = v[d] + 1 + VCC`, the carry out in VCC.
    fn carry(&mut self, d: u8) {
        self.vop2("v_add_co_ci_u32", d, int(-1), d);
    }
    /// The program: v1..v4 stored by each thread (`4 * OUT` bytes).
    fn native(mut self, threads: u32, lds: u32) -> NativeProgram {
        self.vop2("v_lshlrev_b32", 10, int(4), 0);
        for v in 1..=OUT as u8 {
            let at = 4 * u32::from(v - 1);
            self.a.words.push(0x38 << 26 | op(Encoding::Mubuf, "buffer_store_dword") << 18 | 1 << 12 | at);
            self.a.words.push(0x80 << 24 | 2 << 16 | u32::from(v) << 8 | 10);
        }
        for (at, l) in &self.jumps {
            let d = self.labels[l] as i64 - *at as i64 - 1;
            self.a.words[*at] |= u32::from(d as i16 as u16);
        }
        // s_mov_b32 s5, 0 ; s_load_dwordx4 s[8:11], s[4:5], 0
        let mut words = vec![0xBE85_0380, 0x3D << 26 | 0x02 << 18 | 8 << 6 | 2, 125 << 25];
        words.extend(self.a.words);
        words.push(0xBF81_0000);
        let param = |root, sgprs, user_data, slot| RootParam {
            root,
            table_offset_dwords: 0,
            sgprs,
            base_register: 0,
            user_data,
            slot,
        };
        NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 16,
            layout: vec![param(RootType::Constants, 4, 0, 0), param(RootType::Table, 1, 4, 1)],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1 | lds.div_ceil(512) << 15, threads: [threads, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        }
    }
}

/// Registers v1..v4 set from the thread number, the whole EXEC kept in s[36:37].
fn start() -> Code {
    let mut c = Code::default();
    c.a.sop1("s_mov_b64", 36, sgpr(EXEC));
    for d in 1..=4u8 {
        c.vop2("v_add_nc_u32", d, int(i32::from(d)), 0);
    }
    c
}

fn container() -> crate::dxbc::Container<'static> {
    crate::dxbc::Container { digest: [0; 16], version: (0, 0), parts: Vec::new() }
}

/// `n` on a host of 32-lane waves: as a title's program, or the fold alone.
fn whole(n: &NativeProgram) -> Result<HostShader, String> {
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let p = crate::spill::build(n).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &n.layout, n.stage, Some(&st)).expect("resource::track");
    let io = io::raise(&p, n).expect("io::raise");
    let r = super::emit(&container(), n, &p, &st, &io, &res);
    lower::TEST_HOST_WAVE.set(was);
    r.map_err(|e| e.to_string())
}
fn alone(n: &NativeProgram) -> Result<HostShader, String> {
    let was = lower::TEST_HOST_WAVE.replace(Some(32));
    let r = super::folded(&container(), n, false);
    lower::TEST_HOST_WAVE.set(was);
    r.map_err(|e| e.to_string())
}

/// On Windows with a card of 32-lane waves: every thread's v1..v4 for each set of constants.
fn check(s: &HostShader, threads: u32, sets: &[[u32; 4]], want: impl Fn(&[u32; 4], u32) -> [u32; OUT]) {
    #[cfg(windows)]
    {
        use super::host::{Dispatch, Host, Root, View};
        if let Ok(v) = super::validator::Validator::load(super::validator::Validator::default_path().as_deref()) {
            let mut v = v;
            v.validate(&mut s.dxil.clone()).expect("valid DXIL");
        }
        let Ok(host) = Host::new(false) else { return };
        let (root, pso) = host.compute_pipeline(s).expect("a pipeline");
        for k in sets {
            let mut ud = vec![0u32; s.user_data_dwords().max(1) as usize];
            for u in s.user_data.iter().filter(|u| u.root == RootType::Constants) {
                ud[u.index as usize] = k[u.dword as usize];
            }
            let views = [View::RawUav(threads * OUT as u32)];
            let out = host
                .dispatch(&root, &pso, &Dispatch { roots: vec![(0, Root::Constants(ud))], views: &views, samplers: &[], groups: [1, 1, 1] })
                .expect("runs");
            for t in 0..threads {
                let at = t as usize * OUT;
                assert_eq!(out[0][at..at + OUT], want(k, t), "{k:?} thread {t}");
            }
        }
    }
    let _ = (s, threads, sets, want);
}

const KS: [[u32; 4]; 4] = [[20, 40, 3, 0], [0, 63, 1, 1], [50, 5, 2, 0], [64, 33, 4, 7]];

/// `v_add_co_ci_u32` in a loop: the carry comes from the entry or from the pass before.
fn joined_carry() -> NativeProgram {
    let mut c = start();
    c.a.vop3("v_cmp_gt_u32", VCC, 0, &[sgpr(0), vgpr(0)]);
    c.a.sop1("s_mov_b32", 12, int(0));
    c.label(1);
    c.carry(2);
    c.a.sop2("s_add_u32", 12, sgpr(12), int(1));
    c.a.sopc("s_cmp_lt_u32", sgpr(12), sgpr(2));
    c.branch("s_cbranch_scc1", 1);
    c.native(64, 0)
}
fn joined_carry_want(k: &[u32; 4], t: u32) -> [u32; OUT] {
    let (mut v, mut carry) = (t + 2, k[0] > t);
    for _ in 0..k[2].max(1) {
        let sum = u64::from(v) + u64::from(u32::MAX) + u64::from(carry);
        (v, carry) = (sum as u32, sum >> 32 != 0);
    }
    [t + 1, v, t + 3, t + 4]
}

#[test]
fn a_carry_in_joined_by_a_loop_is_each_lanes_own() {
    let s = alone(&joined_carry()).expect("folds");
    check(&s, 64, &KS, joined_carry_want);
}

/// No other form takes a joined carry-in, and it is no matter of lanes that run: the fold is
/// tried for it nevertheless.
#[test]
fn a_program_nothing_else_translates_is_folded() {
    let s = whole(&joined_carry()).expect("translates");
    check(&s, 64, &KS, joined_carry_want);
}

#[test]
fn a_select_and_a_carry_in_on_a_constant_mask_take_the_console_lanes_bit() {
    for k in [5i32, 38, 64, -2, -16, 0, -1] {
        let mut c = start();
        c.a.vop3("v_cndmask_b32", 1, 0, &[int(7), vgpr(1), int(k)]);
        c.a.vop3("v_mbcnt_lo_u32_b32", 4, 0, &[int(-1), int(0)]);
        let n = c.native(128, 0);
        let s = alone(&n).unwrap_or_else(|e| panic!("{k}: {e}"));
        check(&s, 128, &KS[..1], |_, t| {
            let bit = i64::from(k) as u64 >> (t % 64) & 1 == 1;
            [if bit { t + 1 } else { 7 }, t + 2, t + 3, (t % 64).min(32)]
        });
    }
}

/// `s_and_b32` of a number and a mask's dword, its SCC choosing what a later use reads.
#[test]
fn a_select_on_scc_of_a_mask_operation_asks_the_wave() {
    let mut c = start();
    c.a.vop3("v_cmp_gt_u32", VCC, 0, &[sgpr(0), vgpr(0)]);
    c.a.sop1("s_mov_b32", 13, sgpr(VCC));
    c.a.sop2("s_and_b32", 15, sgpr(3), sgpr(13));
    c.a.sop2("s_cselect_b32", 15, int(6), sgpr(15));
    c.vmov(3, sgpr(15));
    let s = alone(&c.native(64, 0)).expect("folds");
    check(&s, 64, &KS, |k, t| {
        let low = (0..32).filter(|&l| k[0] > l).fold(0u32, |m, l| m | 1 << l);
        [t + 1, t + 2, if k[3] & low != 0 { 6 } else { 0 }, t + 4]
    });
}

/// A value the lowering has no form for (`v_trig_preop_f64`), then written under EXEC: what is
/// kept is no silent zero, and the program is still translated, counted.
#[test]
fn a_write_under_exec_over_a_value_without_a_form_is_no_silent_zero() {
    let program = |read: bool| {
        let mut c = start();
        c.a.vop3("v_trig_preop_f64", 6, 0, &[vgpr(1), int(1)]);
        c.a.vop3("v_cmp_gt_u32", VCC, 0, &[sgpr(0), vgpr(0)]);
        c.a.sop1("s_and_saveexec_b64", 30, sgpr(VCC));
        c.vmov(6, int(9));
        c.a.sop1("s_mov_b64", EXEC, sgpr(36));
        c.vmov(2, if read { vgpr(6) } else { vgpr(1) });
        c.native(64, 0)
    };
    let counted = |n: &NativeProgram| {
        // (other tests of this process count nothing else: they translate without zeros)
        let before = super::folded_with_zeros();
        let r = alone(n);
        (r.is_ok(), super::folded_with_zeros() - before)
    };
    assert_eq!(counted(&program(true)), (true, 1), "read");
    assert_eq!(counted(&program(false)), (true, 0), "not read");
}
